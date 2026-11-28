mod capture;
mod config;
mod display;
mod input;
mod launcher;
mod scanner;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tracing::{info, warn};
use uuid::Uuid;
use voyager_protocol::abr::{AbrConfig, AbrController};
use voyager_protocol::library::{GameEntry, GameProfile, GameSource, LaunchMode};
use voyager_protocol::packet::{Packet, SessionState};
use voyager_protocol::DEFAULT_UDP_PORT;
use voyager_transport::crypto::PeerRole;
use voyager_transport::lan_beacon::{run_lan_beacon, LanBeaconPayload};
use voyager_transport::session::{detect_local_ipv4, EncryptedUdpEndpoint};

#[derive(Parser)]
#[command(
    name = "voyager-gc-host",
    version,
    about = "Voyager GC — Deep-Space Personal Game Cloud Host (Rust)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan installed Steam and custom games on this PC
    Scan,
    /// Add a custom game executable to the Voyager GC library
    Add {
        #[arg(long)]
        title: String,
        #[arg(long)]
        exe: String,
        #[arg(long)]
        cover: Option<String>,
    },
    /// Emergency utility to re-extend and wake physical monitors
    RestoreDisplays,
    /// Start the Voyager GC Cloud Host server and display a pairing QR code
    Serve {
        #[arg(long, default_value_t = DEFAULT_UDP_PORT)]
        port: u16,
        #[arg(long)]
        name: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Scan => cmd_scan()?,
        Commands::Add { title, exe, cover } => cmd_add(title, exe, cover)?,
        Commands::RestoreDisplays => {
            let snap = display::capture_display_snapshot();
            display::restore_physical_displays(
                display::DisplaySnapshot {
                    monitor_count: snap.monitor_count.max(2),
                    ..snap
                },
                LaunchMode::PrivateMonitorOff,
            );
        }
        Commands::Serve { port, name } => cmd_serve(port, name).await?,
    }
    Ok(())
}

fn build_combined_library(custom_games: &[GameEntry]) -> Vec<GameEntry> {
    let mut games = scanner::scan_steam_library();
    games.extend(custom_games.iter().cloned());
    games
}

fn cmd_scan() -> Result<()> {
    let lan_ip = detect_local_ipv4();
    let cfg = config::load_or_create_config(None, DEFAULT_UDP_PORT, &lan_ip)?;
    let games = build_combined_library(&cfg.custom_games);
    let encoder = capture::detect_hardware_encoder();
    let disp = display::capture_display_snapshot();

    println!("=== Voyager GC Host Audit ===");
    println!("Host Name      : {}", cfg.host_name);
    println!("Encoder        : {}", encoder.as_label());
    println!(
        "Displays       : {} monitor(s) ({}x{})",
        disp.monitor_count, disp.virtual_width, disp.virtual_height
    );
    println!("Games Detected : {}", games.len());
    println!();
    for (idx, g) in games.iter().enumerate() {
        let cover_tag = if g.cover_path.is_some() {
            "cover:OK"
        } else {
            "cover:none"
        };
        println!(
            "  [{:02}] {} ({:?}, {}) -> {}",
            idx + 1,
            g.title,
            g.source,
            cover_tag,
            g.launch_target
        );
    }
    Ok(())
}

fn cmd_add(title: String, exe: String, cover: Option<String>) -> Result<()> {
    let lan_ip = detect_local_ipv4();
    let mut cfg = config::load_or_create_config(None, DEFAULT_UDP_PORT, &lan_ip)?;
    let working_dir = std::path::Path::new(&exe)
        .parent()
        .map(|p| p.to_string_lossy().into_owned());

    let entry = GameEntry {
        id: Uuid::new_v4(),
        title: title.clone(),
        source: GameSource::Manual,
        app_id: None,
        launch_target: exe,
        working_dir,
        executable_hint: Some(title.clone()),
        cover_path: cover,
        profile: GameProfile::default(),
    };
    cfg.custom_games.push(entry);
    config::save_config(&cfg)?;
    println!("Added '{}' to Voyager GC library.", title);
    Ok(())
}

async fn cmd_serve(port: u16, custom_name: Option<String>) -> Result<()> {
    let lan_ip = detect_local_ipv4();
    let cfg = config::load_or_create_config(custom_name, port, &lan_ip)?;
    let shared_key = cfg.pairing_ticket.session_key_bytes()?;
    let encoder = capture::detect_hardware_encoder();

    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let endpoint =
        Arc::new(EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Host).await?);

    let beacon_payload = LanBeaconPayload {
        host_name: cfg.host_name.clone(),
        host_public_key_b64: cfg.pairing_ticket.host_public_key_b64.clone(),
        udp_port: port,
    };
    tokio::spawn(run_lan_beacon(beacon_payload));

    let ticket_uri = cfg.pairing_ticket.encode_uri()?;
    let qr_art = cfg.pairing_ticket.render_terminal_qr()?;
    let games = Arc::new(Mutex::new(build_combined_library(&cfg.custom_games)));

    println!("============================================================");
    println!("  Voyager GC Host — Deep-Space Personal Game Cloud");
    println!("============================================================");
    println!("Host     : {}", cfg.host_name);
    println!("Endpoint : {}:{} (1-Port Encrypted UDP)", lan_ip, port);
    println!("Encoder  : {}", encoder.as_label());
    println!("Games    : {} title(s) ready", games.lock().await.len());
    println!("\nScan QR Code from Voyager GC Mobile App:\n{qr_art}");
    println!("Ticket URI:\n{ticket_uri}\n");
    println!("Press Ctrl+C to stop safely (monitors are protected by RAII Watchdog).");

    let abr = Arc::new(Mutex::new(AbrController::new(AbrConfig::default())));
    let gamepad = Arc::new(Mutex::new(input::VirtualGamepadBridge::new()));
    let active_guard: Arc<Mutex<Option<display::DisplayWatchdogGuard>>> =
        Arc::new(Mutex::new(None));
    let cfg_state = Arc::new(Mutex::new(cfg));

    let ep_loop = Arc::clone(&endpoint);
    let games_loop = Arc::clone(&games);
    let abr_loop = Arc::clone(&abr);
    let gamepad_loop = Arc::clone(&gamepad);
    let guard_loop = Arc::clone(&active_guard);
    let cfg_loop = Arc::clone(&cfg_state);

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutting down Voyager GC Host cleanly...");
            if let Some(mut g) = active_guard.lock().await.take() {
                g.restore_now();
            }
        }
        res = async move {
            loop {
                let (packet, peer) = ep_loop.recv_packet().await?;
                match packet {
                    Packet::HandshakeHello {
                        client_name,
                        device,
                        requested_max_height,
                        requested_fps,
                    } => {
                        let negotiated = device.negotiate_stream_target(requested_max_height, requested_fps);
                        info!(
                            "Client '{}' ({}) connected from {} -> {}x{}@{}fps {:?} ({} kbps, bt_guard={})",
                            client_name,
                            device.model_name,
                            peer,
                            negotiated.width,
                            negotiated.height,
                            negotiated.fps,
                            negotiated.codec,
                            negotiated.initial_bitrate_kbps,
                            negotiated.bt_coexistence_guard
                        );
                        *abr_loop.lock().await = AbrController::new(AbrConfig {
                            min_bitrate_kbps: 2_000,
                            max_bitrate_kbps: 20_000,
                            initial_bitrate_kbps: negotiated.initial_bitrate_kbps,
                            bt_coexistence_guard: negotiated.bt_coexistence_guard,
                        });
                        let host_name = cfg_loop.lock().await.host_name.clone();
                        ep_loop
                            .send_packet(
                                &Packet::HandshakeAck {
                                    host_name,
                                    negotiated,
                                    encoder_backend: encoder.as_label().into(),
                                },
                                peer,
                            )
                            .await?;
                    }
                    Packet::LibraryRequest => {
                        let list = games_loop.lock().await.clone();
                        ep_loop
                            .send_packet(&Packet::LibraryResponse { games: list }, peer)
                            .await?;
                    }
                    Packet::AddManualGame {
                        title,
                        executable_path,
                        cover_path,
                    } => {
                        let working_dir = std::path::Path::new(&executable_path)
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned());
                        let entry = GameEntry {
                            id: Uuid::new_v4(),
                            title: title.clone(),
                            source: GameSource::Manual,
                            app_id: None,
                            launch_target: executable_path,
                            working_dir,
                            executable_hint: Some(title),
                            cover_path,
                            profile: GameProfile::default(),
                        };
                        {
                            let mut c = cfg_loop.lock().await;
                            c.custom_games.push(entry.clone());
                            let _ = config::save_config(&c);
                        }
                        let mut list = games_loop.lock().await;
                        list.push(entry);
                        ep_loop
                            .send_packet(&Packet::LibraryResponse { games: list.clone() }, peer)
                            .await?;
                    }
                    Packet::LaunchGame { game_id, mode } => {
                        let game_opt = games_loop
                            .lock()
                            .await
                            .iter()
                            .find(|g| g.id == game_id)
                            .cloned();

                        if let Some(game) = game_opt {
                            let audio_mode = capture::audio_mode_for_launch(mode);
                            info!(
                                "Launching '{}' in {:?} (audio={:?})",
                                game.title, mode, audio_mode
                            );
                            *guard_loop.lock().await = Some(display::DisplayWatchdogGuard::enter(mode));

                            let ep_cb = Arc::clone(&ep_loop);
                            if let Err(err) = launcher::launch_game_with_splash(&game, mode, move |st| {
                                let ep_inner = Arc::clone(&ep_cb);
                                async move {
                                    let _ = ep_inner
                                        .send_packet(&Packet::SessionStateUpdate(st), peer)
                                        .await;
                                }
                            })
                            .await
                            {
                                warn!("Failed to launch '{}': {}", game.title, err);
                                let _ = ep_loop
                                    .send_packet(&Packet::SessionStateUpdate(SessionState::Stopped), peer)
                                    .await;
                            }
                        } else {
                            warn!("Requested unknown game_id {}", game_id);
                            let _ = ep_loop
                                .send_packet(&Packet::SessionStateUpdate(SessionState::Library), peer)
                                .await;
                        }
                    }
                    Packet::StopSession => {
                        info!("StopSession received from {}", peer);
                        if let Some(mut g) = guard_loop.lock().await.take() {
                            g.restore_now();
                        }
                        let _ = ep_loop
                            .send_packet(&Packet::SessionStateUpdate(SessionState::Stopped), peer)
                            .await;
                    }
                    Packet::GamepadInput { seq, state } => {
                        gamepad_loop.lock().await.apply_input(seq, state);
                    }
                    Packet::TelemetryFeedback(sample) => {
                        let decision = abr_loop.lock().await.update(sample);
                        ep_loop.send_packet(&Packet::AbrUpdate(decision), peer).await?;
                    }
                    Packet::Ping { client_time_us } => {
                        let host_time_us = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_micros() as u64)
                            .unwrap_or(0);
                        ep_loop
                            .send_packet(
                                &Packet::Pong {
                                    client_time_us,
                                    host_time_us,
                                },
                                peer,
                            )
                            .await?;
                    }
                    _ => {}
                }
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        } => {
            res?;
        }
    }

    Ok(())
}
