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
) -> Result<()>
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

    spawn_launch_target(game)?;

    on_state(SessionState::WaitingForWindow {
        game_id: game.id,
        game_title: game.title.clone(),
    })
    .await;

    let hint = game.executable_hint.as_deref().unwrap_or(&game.title);

    for attempt in 0..20 {
        if is_game_window_ready(&game.title) || is_game_window_ready(hint) {
            info!(
                "Game window detected for '{}' after {}ms",
                game.title,
                attempt * 500
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let moved = rescue_offscreen_windows();
    if moved > 0 {
        info!(
            "Rescued {} off-screen window(s) into active stream viewport",
            moved
        );
    }

    on_state(SessionState::InGame {
        game_id: game.id,
        game_title: game.title.clone(),
        mode,
    })
    .await;

    Ok(())
}

fn spawn_launch_target(game: &GameEntry) -> Result<()> {
    let target = game.launch_target.trim();
    if target.is_empty() {
        info!("No launch executable configured; opening direct session");
        return Ok(());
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
            if let Err(err) = cmd.spawn() {
                warn!("Direct spawn failed for '{}': {}", target, err);
                return Err(err.into());
            }
        }
    }

    #[cfg(not(windows))]
    {
        info!("Simulated launch for '{}' ({})", game.title, target);
    }

    Ok(())
}
