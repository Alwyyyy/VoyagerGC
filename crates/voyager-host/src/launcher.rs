use crate::display::{
    focus_and_fullscreen_game_window, is_game_window_ready, rescue_offscreen_windows,
};
use anyhow::Result;
#[cfg(windows)]
use std::process::Command;
use std::time::Duration;
use tracing::info;
#[cfg(windows)]
use tracing::warn;
use voyager_protocol::library::{GameEntry, LaunchMode};
use voyager_protocol::packet::SessionState;

fn resolve_game_dir(game: &GameEntry) -> Option<String> {
    if let Some(dir) = game.working_dir.as_deref().map(str::trim) {
        if !dir.is_empty() {
            return Some(dir.to_string());
        }
    }
    let target = game.launch_target.trim();
    if !target.is_empty() && !target.contains("://") {
        if let Some(parent) = std::path::Path::new(target).parent() {
            let s = parent.to_string_lossy().trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn resolve_exe_stem(game: &GameEntry) -> Option<String> {
    let target = game.launch_target.trim();
    if !target.is_empty() && !target.contains("://") {
        if let Some(stem) = std::path::Path::new(target)
            .file_stem()
            .and_then(|s| s.to_str())
        {
            let clean = stem.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    if let Some(hint) = game.executable_hint.as_deref() {
        if let Some(stem) = std::path::Path::new(hint.trim())
            .file_stem()
            .and_then(|s| s.to_str())
        {
            let clean = stem.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

/// Orchestrates Zero-Desktop launching: holds mobile client on Splash Screen until game window renders.
pub async fn launch_game_with_splash<F, Fut>(
    game: &GameEntry,
    mode: LaunchMode,
    mut on_state: F,
) -> Result<Option<std::process::Child>>
where
    F: FnMut(SessionState) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    on_state(SessionState::LaunchingSplash {
        game_id: game.id,
        game_title: game.title.clone(),
        status_text: format!("Starting {}...", game.title),
    })
    .await;

    let child = spawn_launch_target(game)?;
    let child_pid = child.as_ref().map(std::process::Child::id);

    on_state(SessionState::WaitingForWindow {
        game_id: game.id,
        game_title: game.title.clone(),
    })
    .await;

    wait_for_game_window(game, child_pid).await;

    on_state(SessionState::InGame {
        game_id: game.id,
        game_title: game.title.clone(),
        mode,
    })
    .await;

    Ok(child)
}

pub(crate) async fn wait_for_game_window(game: &GameEntry, child_pid: Option<u32>) -> bool {
    let hint = resolve_exe_stem(game).unwrap_or_else(|| game.title.clone());
    let game_dir = resolve_game_dir(game);
    for attempt in 0..30 {
        let focused =
            focus_and_fullscreen_game_window(&game.title, &hint, child_pid, game_dir.as_deref());
        if focused || is_game_window_ready(&game.title) || is_game_window_ready(&hint) {
            info!(
                "Game window detected for '{}' after {}ms (focused={})",
                game.title,
                attempt * 500,
                focused
            );
            let moved = rescue_offscreen_windows();
            if moved > 0 {
                info!(
                    "Rescued {} off-screen window(s) into active stream viewport",
                    moved
                );
            }
            // Re-enforce focus & borderless fullscreen briefly after startup in case the game
            // transitions from a splash/launcher window to its final render window.
            let title_clone = game.title.clone();
            let hint_clone = hint.clone();
            let dir_clone = game_dir.clone();
            tokio::spawn(async move {
                for delay_ms in [1500u64, 3000u64] {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let _ = focus_and_fullscreen_game_window(
                        &title_clone,
                        &hint_clone,
                        child_pid,
                        dir_clone.as_deref(),
                    );
                }
            });
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // Even if window title didn't match, attempt one final rescue + focus pass.
    let _ = rescue_offscreen_windows();
    focus_and_fullscreen_game_window(&game.title, &hint, child_pid, game_dir.as_deref())
}

pub(crate) fn spawn_launch_target(game: &GameEntry) -> Result<Option<std::process::Child>> {
    let target = game.launch_target.trim();
    if target.is_empty() {
        info!("No launch executable configured; opening direct session");
        return Ok(None);
    }

    #[cfg(windows)]
    {
        if target.contains("://") {
            Command::new("cmd")
                .args(["/C", "start", "", target])
                .spawn()?;
        } else {
            let mut cmd = Command::new(target);
            if let Some(dir) = resolve_game_dir(game) {
                cmd.current_dir(dir);
            }
            return match cmd.spawn() {
                Ok(child) => Ok(Some(child)),
                Err(err) => {
                    warn!("Direct spawn failed for '{}': {}", target, err);
                    Err(err.into())
                }
            };
        }
    }

    #[cfg(not(windows))]
    {
        info!("Simulated launch for '{}' ({})", game.title, target);
    }

    Ok(None)
}

pub struct SessionGame {
    pub id: uuid::Uuid,
    child: Option<std::process::Child>,
    #[cfg_attr(not(windows), allow(dead_code))]
    child_pid: Option<u32>,
    #[cfg_attr(not(windows), allow(dead_code))]
    game_dir: Option<String>,
    #[cfg_attr(not(windows), allow(dead_code))]
    exe_stem: Option<String>,
    #[cfg_attr(not(windows), allow(dead_code))]
    started: std::time::SystemTime,
}

impl SessionGame {
    pub fn new(
        child: Option<std::process::Child>,
        game: &GameEntry,
        started: std::time::SystemTime,
    ) -> Self {
        let child_pid = child.as_ref().map(std::process::Child::id);
        Self {
            id: game.id,
            child,
            child_pid,
            game_dir: resolve_game_dir(game),
            exe_stem: resolve_exe_stem(game),
            started,
        }
    }
}

impl Drop for SessionGame {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let millis = self
                .started
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let pid_str = self.child_pid.map(|p| p.to_string()).unwrap_or_default();
            let dir_str = self.game_dir.clone().unwrap_or_default();
            let stem_str = self.exe_stem.clone().unwrap_or_default();

            if !pid_str.is_empty() || !dir_str.is_empty() || !stem_str.is_empty() {
                // Step 1: Collect direct child PID + recursive descendant tree + processes in
                // the game install folder or matching executable stem started for this session.
                // Step 2: Send graceful WM_CLOSE (CloseMainWindow) first so save data flushes.
                // Step 3: Force-kill any survivors after 2.5 seconds.
                let script = r#"$ErrorActionPreference = 'SilentlyContinue'
$since = [DateTimeOffset]::FromUnixTimeMilliseconds([long]$env:VOYAGER_STARTED).LocalDateTime.AddSeconds(-3)
$rootPid = 0
[void][int]::TryParse($env:VOYAGER_PID, [ref]$rootPid)
$dir = ''
if ($env:VOYAGER_GAME_DIR) { $dir = [IO.Path]::GetFullPath($env:VOYAGER_GAME_DIR).TrimEnd('\') + '\' }
$stem = if ($env:VOYAGER_EXE_STEM) { $env:VOYAGER_EXE_STEM.Trim().ToLowerInvariant() } else { '' }
$ignored = @('cmd','conhost','explorer','steam','steamwebhelper','epicgameslauncher','eadesktop','voyager-gc-host')

$targetPids = New-Object 'System.Collections.Generic.HashSet[int]'
if ($rootPid -gt 0) {
    [void]$targetPids.Add($rootPid)
    $allCim = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($row in $allCim) {
            $p = [int]$row.ProcessId
            $pp = [int]$row.ParentProcessId
            if ($targetPids.Contains($pp) -and -not $targetPids.Contains($p)) {
                [void]$targetPids.Add($p)
                $changed = $true
            }
        }
    }
}

foreach ($proc in (Get-Process)) {
    try {
        $pname = $proc.ProcessName.ToLowerInvariant()
        if ($ignored -contains $pname) { continue }
        $matched = $targetPids.Contains($proc.Id)
        if (-not $matched -and $dir -and $proc.Path -and $proc.Path.StartsWith($dir, [StringComparison]::OrdinalIgnoreCase)) {
            if ($proc.StartTime -ge $since) { $matched = $true }
        }
        if (-not $matched -and $stem -and $pname -eq $stem) {
            if ($proc.StartTime -ge $since) { $matched = $true }
        }
        if ($matched) { [void]$targetPids.Add($proc.Id) }
    } catch {}
}

$procs = @()
foreach ($id in $targetPids) {
    try {
        $p = Get-Process -Id $id
        if ($p -and -not $p.HasExited) {
            $procs += $p
            [void]$p.CloseMainWindow()
        }
    } catch {}
}

if ($procs.Count -gt 0) {
    $deadline = (Get-Date).AddMilliseconds(2500)
    while ((Get-Date) -lt $deadline) {
        $alive = $procs | Where-Object { try { -not $_.HasExited } catch { $false } }
        if (-not $alive) { break }
        Start-Sleep -Milliseconds 150
    }
    foreach ($p in $procs) {
        try {
            if (-not $p.HasExited) {
                $p.Kill()
                [void]$p.WaitForExit(1500)
            }
        } catch {}
    }
}
"#;
                let _ = Command::new("powershell.exe")
                    .creation_flags(0x08000000)
                    .args(["-NoProfile", "-NonInteractive", "-Command", script])
                    .env("VOYAGER_PID", pid_str)
                    .env("VOYAGER_GAME_DIR", dir_str)
                    .env("VOYAGER_EXE_STEM", stem_str)
                    .env("VOYAGER_STARTED", millis.to_string())
                    .status();
            }
        }

        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}
