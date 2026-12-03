use crate::display::{is_game_window_ready, rescue_offscreen_windows};
use anyhow::Result;
#[cfg(windows)]
use std::process::Command;
use std::time::Duration;
use tracing::info;
#[cfg(windows)]
use tracing::warn;
use voyager_protocol::library::{GameEntry, LaunchMode};
use voyager_protocol::packet::SessionState;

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

    on_state(SessionState::WaitingForWindow {
        game_id: game.id,
        game_title: game.title.clone(),
    })
    .await;

    wait_for_game_window(game).await;

    on_state(SessionState::InGame {
        game_id: game.id,
        game_title: game.title.clone(),
        mode,
    })
    .await;

    Ok(child)
}

pub(crate) async fn wait_for_game_window(game: &GameEntry) -> bool {
    let hint = game.executable_hint.as_deref().unwrap_or(&game.title);
    for attempt in 0..20 {
        if is_game_window_ready(&game.title) || is_game_window_ready(hint) {
            info!(
                "Game window detected for '{}' after {}ms",
                game.title,
                attempt * 500
            );
            let moved = rescue_offscreen_windows();
            if moved > 0 {
                info!(
                    "Rescued {} off-screen window(s) into active stream viewport",
                    moved
                );
            }
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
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
            if let Some(dir) = &game.working_dir {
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
    steam_dir: Option<String>,
    #[cfg_attr(not(windows), allow(dead_code))]
    started: std::time::SystemTime,
}

impl SessionGame {
    pub fn new(
        child: Option<std::process::Child>,
        game: &GameEntry,
        started: std::time::SystemTime,
    ) -> Self {
        Self {
            id: game.id,
            child,
            steam_dir: matches!(game.source, voyager_protocol::library::GameSource::Steam)
                .then(|| game.working_dir.clone())
                .flatten(),
            started,
        }
    }
}

impl Drop for SessionGame {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        #[cfg(windows)]
        if let Some(dir) = &self.steam_dir {
            use std::os::windows::process::CommandExt;
            let millis = self
                .started
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            // Steam brokers launches. Only close new processes inside this game's install directory.
            let script = r#"$dir = [IO.Path]::GetFullPath($env:VOYAGER_GAME_DIR).TrimEnd('\') + '\'
$since = [DateTimeOffset]::FromUnixTimeMilliseconds([long]$env:VOYAGER_STARTED).LocalDateTime
Get-Process | ForEach-Object { try { if ($_.Path -and $_.Path.StartsWith($dir,[StringComparison]::OrdinalIgnoreCase) -and $_.StartTime -ge $since) { $null=$_.Handle; if (!$_.CloseMainWindow() -or !$_.WaitForExit(1500)) { $_.Kill(); $_.WaitForExit(2000) | Out-Null } } } catch {} }"#;
            let _ = Command::new("powershell.exe")
                .creation_flags(0x08000000)
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("VOYAGER_GAME_DIR", dir)
                .env("VOYAGER_STARTED", millis.to_string())
                .status();
        }
    }
}
