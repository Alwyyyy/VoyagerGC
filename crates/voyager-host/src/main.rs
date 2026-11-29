mod audio;
mod capture;
mod config;
mod display;
mod dxgi;
mod h264_encoder;
mod input;
mod launcher;
mod scanner;
mod state;
mod tray;
mod web;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex};
use tracing::{info, warn};
use uuid::Uuid;
use voyager_protocol::abr::{AbrConfig, AbrController};
use voyager_protocol::library::{GameEntry, GameProfile, GameSource, LaunchMode};
use voyager_protocol::media::{packetize_video_frame, VideoCodecFormat, VideoFrameMeta};
use voyager_protocol::packet::{Packet, SessionState};
use voyager_protocol::DEFAULT_UDP_PORT;
use voyager_transport::crypto::PeerRole;
use voyager_transport::lan_beacon::{run_lan_beacon, LanBeaconPayload};
use voyager_transport::session::{detect_local_ipv4, EncryptedUdpEndpoint};

#[derive(Parser)]
#[command(
    name = "voyager-gc-host",
    version,
    about = "Voyager GC: Deep-Space Personal Game Cloud Host (Rust)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan installed Steam games, GPU encoder, display topology, and optional WAN STUN mapping
    Scan {
        /// Probe public RFC 5389 STUN servers to verify WAN P2P reachability
        #[arg(long)]
        wan: bool,
    },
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
    /// Start the Voyager GC Cloud Host server, Web Dashboard, and System Tray
    Serve {
        #[arg(long, default_value_t = DEFAULT_UDP_PORT)]
        port: u16,
        /// Localhost TCP port for the Web Dashboard (defaults to 48900)
        #[arg(long, default_value_t = DEFAULT_UDP_PORT)]
        web_port: u16,
        #[arg(long)]
        name: Option<String>,
        /// Discover external WAN IP:port via RFC 5389 STUN and embed it into the pairing ticket
        #[arg(long)]
        wan: bool,
        /// Do not open the localhost dashboard automatically in the browser
        #[arg(long)]
        no_browser: bool,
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
    let command = cli.command.unwrap_or(Commands::Serve {
        port: DEFAULT_UDP_PORT,
        web_port: DEFAULT_UDP_PORT,
        name: None,
        wan: true,
        no_browser: false,
    });

    match command {
        Commands::Scan { wan } => cmd_scan(wan).await?,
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
        Commands::Serve {
            port,
            web_port,
            name,
            wan,
            no_browser,
        } => cmd_serve(port, web_port, name, wan, no_browser).await?,
    }
    Ok(())
}

fn build_combined_library(custom_games: &[GameEntry]) -> Vec<GameEntry> {
    let mut games = scanner::scan_steam_library();
    games.extend(custom_games.iter().cloned());
    games
}

async fn cmd_scan(probe_wan: bool) -> Result<()> {
    let lan_ip = detect_local_ipv4();
    let cfg = config::load_or_create_config(None, DEFAULT_UDP_PORT, &lan_ip)?;
    let games = build_combined_library(&cfg.custom_games);
    let encoder = capture::detect_hardware_encoder();
    let drivers = capture::detect_installed_drivers();
    let disp = display::capture_display_snapshot();

    println!("=== Voyager GC Host Audit ===");
    println!("Host Name      : {}", cfg.host_name);
    println!("Encoder        : {}", encoder.as_label());
    println!(
        "Drivers        : ViGEmBus={}, SudoVDA={}",
        if drivers.vigem_bus_installed {
            "READY"
        } else {
            "not installed"
        },
        if drivers.sudo_vda_installed {
            "READY"
        } else {
            "not installed"
        }
    );
    println!(
        "Displays       : {} monitor(s) ({}x{})",
        disp.monitor_count, disp.virtual_width, disp.virtual_height
    );

    if probe_wan {
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        if let Ok(ep) = EncryptedUdpEndpoint::bind(bind_addr, [0u8; 32], PeerRole::Host).await {
            if let Some(wan) = ep.discover_wan_endpoint(Duration::from_millis(1500)).await {
                println!(
                    "WAN P2P STUN   : {} (via {}, {:.1} ms)",
                    wan.mapped_addr, wan.stun_server, wan.rtt_ms
                );
            } else {
                println!("WAN P2P STUN   : unreachable (offline or UDP blocked)");
            }
        }
    }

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

async fn cmd_serve(
    port: u16,
    web_port: u16,
    custom_name: Option<String>,
    enable_wan: bool,
    no_browser: bool,
) -> Result<()> {
    let lan_ip = detect_local_ipv4();
    let mut cfg = config::load_or_create_config(custom_name, port, &lan_ip)?;
    let shared_key = cfg.pairing_ticket.session_key_bytes()?;
    let encoder = capture::detect_hardware_encoder();
    let drivers = capture::detect_installed_drivers();

    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let endpoint =
        Arc::new(EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Host).await?);

    let wan_summary = if enable_wan {
        if let Some(wan) = endpoint
            .discover_wan_endpoint(Duration::from_millis(1500))
            .await
        {
            let mapped = wan.mapped_addr.to_string();
            cfg.pairing_ticket.wan_endpoint = Some(mapped.clone());
            let _ = config::save_config(&cfg);
            format!("{mapped} (via {}, {:.1} ms)", wan.stun_server, wan.rtt_ms)
        } else {
            cfg.pairing_ticket.wan_endpoint = None;
            "unavailable (LAN only)".into()
        }
    } else {
        cfg.pairing_ticket.wan_endpoint = None;
        "disabled (pass --wan to enable STUN P2P)".into()
    };

    let beacon_payload = LanBeaconPayload {
        host_name: cfg.host_name.clone(),
        host_public_key_b64: cfg.pairing_ticket.host_public_key_b64.clone(),
        udp_port: port,
    };
    tokio::spawn(run_lan_beacon(beacon_payload));

    let ticket_uri = cfg.pairing_ticket.encode_uri()?;
    let qr_art = cfg.pairing_ticket.render_terminal_qr()?;
    let initial_games = build_combined_library(&cfg.custom_games);
    let initial_games_count = initial_games.len();
    let host_name_banner = cfg.host_name.clone();

    let web_listener =
        match TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), web_port)).await {
            Ok(l) => l,
            Err(err) => {
                warn!(
                    "Port {} busy for Web Dashboard ({}), binding ephemeral localhost port",
                    web_port, err
                );
                TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await?
            }
        };
    let actual_web_port = web_listener.local_addr()?.port();
    let dashboard_url = format!("http://127.0.0.1:{actual_web_port}");

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let state = Arc::new(state::HostRuntimeState {
        cfg: Mutex::new(cfg),
        games: Mutex::new(initial_games),
        encoder,
        drivers,
        lan_ip: lan_ip.clone(),
        udp_port: port,
        web_port: actual_web_port,
        wan_summary: Mutex::new(wan_summary.clone()),
        stream_active: Arc::new(AtomicBool::new(false)),
        stream_generation: Arc::new(AtomicU64::new(0)),
        idr_requested: Arc::new(AtomicBool::new(false)),
        active_guard: Arc::new(Mutex::new(None)),
        gamepad: Arc::new(Mutex::new(input::VirtualGamepadBridge::new(
            drivers.vigem_bus_installed,
        ))),
        abr: Arc::new(Mutex::new(AbrController::new(AbrConfig::default()))),
        session: Mutex::new(state::LiveSessionSnapshot::default()),
        events: Mutex::new(VecDeque::new()),
        shutdown_tx,
        persist_config: true,
    });

    state
        .push_event(
            "INFO",
            format!(
                "Host started on UDP {}:{} and Web UI {}",
                lan_ip, port, dashboard_url
            ),
        )
        .await;

    let web_state = Arc::clone(&state);
    tokio::spawn(async move {
        if let Err(err) = web::run_web_server(web_listener, web_state).await {
            warn!("Web dashboard server stopped with error: {}", err);
        }
    });

    let _tray_guard = tray::TrayHandle::spawn(dashboard_url.clone(), Arc::clone(&state));
    if !no_browser {
        tray::open_dashboard_url(&dashboard_url);
    }

    println!("============================================================");
    println!("  Voyager GC Host: Personal Game Cloud Engine");
    println!("============================================================");
    println!("Host      : {}", host_name_banner);
    println!("Dashboard : {} (Localhost Web UI)", dashboard_url);
    println!("LAN UDP   : {}:{} (1-Port Encrypted UDP)", lan_ip, port);
    println!("WAN P2P   : {}", wan_summary);
    println!("Encoder   : {}", encoder.as_label());
    println!(
        "Drivers   : ViGEmBus={}, SudoVDA={}",
        drivers.vigem_bus_installed, drivers.sudo_vda_installed
    );
    if !drivers.vigem_bus_installed || !drivers.sudo_vda_installed {
        println!();
        println!("[SETUP NOTICE] Recommended Windows drivers missing:");
        if !drivers.vigem_bus_installed {
            println!("  - ViGEmBus (Virtual Xbox Gamepad): https://github.com/nefarius/ViGEmBus/releases");
            println!("    Without ViGEmBus, controller / touch gamepad input from your phone will not work.");
        }
        if !drivers.sudo_vda_installed {
            println!(
                "  - SudoVDA (Virtual Display): https://github.com/ClassicOldSong/Apollo/releases"
            );
            println!("    Optional: needed for Private (Monitor Off) & Ghost modes. Desktop Mirror still works.");
        }
        println!();
    }
    println!("Games     : {} title(s) ready", initial_games_count);
    println!("\nScan QR Code from Voyager GC Mobile App (or open Dashboard):\n{qr_art}");
    println!("Ticket URI:\n{ticket_uri}\n");
    println!("Press Ctrl+C or use the Windows System Tray icon to stop safely.");

    let ep_loop = Arc::clone(&endpoint);
    let state_loop = Arc::clone(&state);

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutting down Voyager GC Host cleanly (Ctrl+C)...");
            state.request_shutdown();
        }
        _ = async {
            while shutdown_rx.changed().await.is_ok() {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        } => {
            info!("Shutting down Voyager GC Host cleanly (Tray request)...");
        }
        res = async move {
            loop {
                let (packet, peer) = ep_loop.recv_packet().await?;
                match packet {
                    Packet::NatPunch { nonce } => {
                        info!("UDP NAT hole-punch received from {} (nonce={})", peer, nonce);
                        let _ = ep_loop.send_nat_punch(peer, nonce).await;
                    }
                    Packet::HandshakeHello {
                        client_name,
                        device,
                        requested_max_height,
                        requested_fps,
                    } => {
                        let negotiated = device.negotiate_stream_target(requested_max_height, requested_fps);
                        let max_bitrate = state_loop.cfg.lock().await.stream_settings.max_bitrate_kbps;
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
                        *state_loop.abr.lock().await = AbrController::new(AbrConfig {
                            min_bitrate_kbps: 2_000,
                            max_bitrate_kbps: max_bitrate.max(4_000),
                            initial_bitrate_kbps: negotiated.initial_bitrate_kbps,
                            bt_coexistence_guard: negotiated.bt_coexistence_guard,
                        });
                        {
                            let mut sess = state_loop.session.lock().await;
                            sess.connected_client = Some(client_name.clone());
                            sess.client_model = Some(device.model_name.clone());
                            sess.peer_addr = Some(peer.to_string());
                            sess.codec = Some(format!("{:?}", negotiated.codec));
                            sess.width = negotiated.width;
                            sess.height = negotiated.height;
                            sess.target_fps = negotiated.fps;
                            sess.bitrate_kbps = negotiated.initial_bitrate_kbps;
                        }
                        state_loop
                            .push_event(
                                "INFO",
                                format!("Client '{}' ({}) paired from {}", client_name, device.model_name, peer),
                            )
                            .await;
                        let host_name = state_loop.cfg.lock().await.host_name.clone();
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
                        let list = state_loop.games.lock().await.clone();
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
                            executable_hint: Some(title.clone()),
                            cover_path,
                            profile: GameProfile::default(),
                        };
                        {
                            let mut c = state_loop.cfg.lock().await;
                            c.custom_games.push(entry.clone());
                            let _ = config::save_config(&c);
                        }
                        let mut list = state_loop.games.lock().await;
                        list.push(entry);
                        state_loop
                            .push_event("INFO", format!("Added manual game '{title}' from mobile client"))
                            .await;
                        ep_loop
                            .send_packet(&Packet::LibraryResponse { games: list.clone() }, peer)
                            .await?;
                    }
                    Packet::LaunchGame { game_id, mode } => {
                        let game_opt = state_loop
                            .games
                            .lock()
                            .await
                            .iter()
                            .find(|g| g.id == game_id)
                            .cloned();

                        if let Some(game) = game_opt {
                            let audio_cfg = audio::AudioCaptureConfig::low_latency_stereo(mode);
                            info!(
                                "Launching '{}' in {:?} (audio={:?}, {}Hz)",
                                game.title, mode, audio_cfg.isolation, audio_cfg.sample_rate_hz
                            );
                            *state_loop.active_guard.lock().await =
                                Some(display::DisplayWatchdogGuard::enter(mode));
                            state_loop.session.lock().await.active_game_title =
                                Some(game.title.clone());
                            state_loop
                                .push_event(
                                    "INFO",
                                    format!("Launching '{}' ({:?}) for {}", game.title, mode, peer),
                                )
                                .await;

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
                    Packet::StartStream {
                        width,
                        height,
                        fps,
                        max_frames,
                        codec,
                    } => {
                        let gen = state_loop
                            .stream_generation
                            .fetch_add(1, Ordering::SeqCst)
                            .wrapping_add(1);
                        info!(
                            "Starting live stream #{} to {} ({}x{} @ {}fps, codec={:?}, max_frames={})",
                            gen, peer, width, height, fps, codec, max_frames
                        );
                        state_loop.stream_active.store(true, Ordering::SeqCst);
                        {
                            let mut sess = state_loop.session.lock().await;
                            sess.width = u32::from(width);
                            sess.height = u32::from(height);
                            sess.target_fps = u32::from(fps);
                            sess.codec = Some(format!("{:?}", codec));
                            sess.frames_sent = 0;
                        }
                        state_loop
                            .push_event(
                                "INFO",
                                format!("Started live video/audio stream to {} ({}x{}@{}fps)", peer, width, height, fps),
                            )
                            .await;
                        let ep_stream = Arc::clone(&ep_loop);
                        let st_stream = Arc::clone(&state_loop);

                        std::thread::spawn(move || {
                            run_live_capture_stream_thread(
                                ep_stream,
                                st_stream,
                                gen,
                                peer,
                                width,
                                height,
                                fps,
                                max_frames,
                                codec,
                            );
                        });
                    }
                    Packet::StopStream => {
                        info!("StopStream received from {}", peer);
                        state_loop.stream_active.store(false, Ordering::SeqCst);
                        state_loop
                            .push_event("INFO", format!("Stream stopped by client {peer}"))
                            .await;
                    }
                    Packet::StopSession => {
                        info!("StopSession received from {}", peer);
                        state_loop.stream_active.store(false, Ordering::SeqCst);
                        state_loop.gamepad.lock().await.disconnect();
                        if let Some(mut g) = state_loop.active_guard.lock().await.take() {
                            g.restore_now();
                        }
                        *state_loop.session.lock().await = state::LiveSessionSnapshot::default();
                        state_loop
                            .push_event("INFO", format!("Session ended by client {peer}"))
                            .await;
                        let _ = ep_loop
                            .send_packet(&Packet::SessionStateUpdate(SessionState::Stopped), peer)
                            .await;
                    }
                    Packet::GamepadInput { seq, state: gp_state } => {
                        state_loop.gamepad.lock().await.apply_input(seq, gp_state);
                    }
                    Packet::TelemetryFeedback(sample) => {
                        let rtt = sample.rtt_ms;
                        let decision = state_loop.abr.lock().await.update(sample);
                        if decision.request_idr_keyframe {
                            state_loop.idr_requested.store(true, Ordering::SeqCst);
                        }
                        {
                            let mut sess = state_loop.session.lock().await;
                            sess.bitrate_kbps = decision.target_bitrate_kbps;
                            sess.fec_percentage = decision.fec_percentage;
                            sess.rtt_ms = rtt;
                        }
                        ep_loop.send_packet(&Packet::AbrUpdate(decision), peer).await?;
                    }
                    Packet::Ping { client_time_us } => {
                        let host_time_us = now_micros();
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

    state.stream_active.store(false, Ordering::SeqCst);
    state.gamepad.lock().await.disconnect();
    if let Some(mut g) = state.active_guard.lock().await.take() {
        g.restore_now();
    }

    Ok(())
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
fn run_live_capture_stream_thread(
    endpoint: Arc<EncryptedUdpEndpoint>,
    state: Arc<state::HostRuntimeState>,
    stream_gen: u64,
    peer: SocketAddr,
    width: u16,
    height: u16,
    fps: u8,
    max_frames: u32,
    requested_codec: VideoCodecFormat,
) {
    let rt_handle = tokio::runtime::Handle::try_current().ok();
    let owned_rt = if rt_handle.is_none() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
    } else {
        None
    };

    let send_pkt = |pkt: &Packet| -> bool {
        if let Some(ref h) = rt_handle {
            h.block_on(endpoint.send_packet(pkt, peer)).is_ok()
        } else if let Some(ref rt) = owned_rt {
            rt.block_on(endpoint.send_packet(pkt, peer)).is_ok()
        } else {
            false
        }
    };

    let read_abr = || -> (u32, u8) {
        let fut = async {
            let guard = state.abr.lock().await;
            (guard.current_bitrate_kbps(), guard.current_fec_percentage())
        };
        if let Some(ref h) = rt_handle {
            h.block_on(fut)
        } else if let Some(ref rt) = owned_rt {
            rt.block_on(fut)
        } else {
            (7_000, 10)
        }
    };

    let update_frame_counter = |frames: u32, kbps: u32, fec_pct: u8| {
        let fut = async {
            let mut sess = state.session.lock().await;
            sess.frames_sent = u64::from(frames);
            sess.bitrate_kbps = kbps;
            sess.fec_percentage = fec_pct;
        };
        if let Some(ref h) = rt_handle {
            h.block_on(fut);
        } else if let Some(ref rt) = owned_rt {
            rt.block_on(fut);
        }
    };

    let running = Arc::clone(&state.stream_active);
    let generation = Arc::clone(&state.stream_generation);
    let idr_req = Arc::clone(&state.idr_requested);

    let target_fps = fps.clamp(15, 120);
    let interval = Duration::from_nanos(1_000_000_000 / u64::from(target_fps));
    let mut next_frame_deadline = std::time::Instant::now();
    let audio_cfg = audio::AudioCaptureConfig::low_latency_stereo(LaunchMode::PrivateMonitorOff);
    let samples_per_frame = audio_cfg.samples_per_frame();
    let mut audio_framer = audio::AudioFramer::new(audio_cfg);
    let mut wasapi = audio::WasapiLoopbackCapturer::start();

    #[cfg(windows)]
    let (mut dxgi_cap, mut h264_enc) = {
        let cap = match dxgi::DxgiDesktopCapturer::new() {
            Ok(c) => {
                let (dw, dh) = c.dimensions();
                info!("DXGI Desktop Duplication active ({}x{})", dw, dh);
                Some(c)
            }
            Err(err) => {
                warn!(
                    "DXGI Desktop Duplication unavailable ({}), using GDI capture fallback",
                    err
                );
                None
            }
        };
        let enc = if requested_codec != VideoCodecFormat::JpegBaseline {
            let (kbps, _) = read_abr();
            match h264_encoder::MfH264Encoder::new(
                u32::from(width),
                u32::from(height),
                u32::from(target_fps),
                kbps * 1000,
            ) {
                Ok(e) => {
                    info!(
                        "H.264 Media Foundation active: {} (hardware={})",
                        e.encoder_name(),
                        e.is_hardware()
                    );
                    Some(e)
                }
                Err(err) => {
                    warn!(
                        "H.264 MFT unavailable ({}), falling back to JPEG baseline",
                        err
                    );
                    None
                }
            }
        } else {
            None
        };
        (cap, enc)
    };

    #[cfg(windows)]
    let mut nv12_buf = Vec::new();
    #[cfg(windows)]
    let mut last_kbps = 0u32;

    let mut sent_video_frames = 0u32;
    let mut input_idx = 0u64;

    while running.load(Ordering::SeqCst) && generation.load(Ordering::SeqCst) == stream_gen {
        if max_frames > 0 && sent_video_frames >= max_frames {
            break;
        }
        next_frame_deadline += interval;
        let now_tick = std::time::Instant::now();
        if next_frame_deadline + interval < now_tick {
            next_frame_deadline = now_tick + interval;
        }
        let (kbps, fec_pct) = read_abr();
        let capture_us = now_micros();

        // 1. Capture and send live WASAPI loopback audio compressed 4:1 via IMA-ADPCM
        if let Some(cap) = wasapi.as_mut() {
            let audio_pkt =
                cap.poll_encoded_packet(&mut audio_framer, capture_us, samples_per_frame);
            if !send_pkt(&Packet::AudioFrame(audio_pkt)) {
                running.store(false, Ordering::SeqCst);
                break;
            }
        }

        // 2. Capture and encode video frame (DXGI + Hardware/MF H.264 first, GDI/JPEG fallback)
        #[cfg(windows)]
        let mut produced_h264 = false;

        #[cfg(windows)]
        if let Some(enc) = h264_enc.as_mut() {
            if kbps != last_kbps {
                enc.update_bitrate(kbps * 1000);
                last_kbps = kbps;
            }
            let (ew, eh) = enc.dimensions();
            let got_nv12 = if let Some(dx) = dxgi_cap.as_mut() {
                if let Ok(Some((sw, sh, bgra))) = dx.capture_bgra(12) {
                    dxgi::bgra_to_scaled_nv12(
                        bgra,
                        sw as usize,
                        sh as usize,
                        ew as usize,
                        eh as usize,
                        &mut nv12_buf,
                    );
                    true
                } else {
                    let gdi_bgra =
                        capture::capture_bgra_pixels(input_idx as u32 + 1, ew as u16, eh as u16);
                    dxgi::bgra_to_scaled_nv12(
                        &gdi_bgra,
                        ew as usize,
                        eh as usize,
                        ew as usize,
                        eh as usize,
                        &mut nv12_buf,
                    );
                    true
                }
            } else {
                let gdi_bgra =
                    capture::capture_bgra_pixels(input_idx as u32 + 1, ew as u16, eh as u16);
                dxgi::bgra_to_scaled_nv12(
                    &gdi_bgra,
                    ew as usize,
                    eh as usize,
                    ew as usize,
                    eh as usize,
                    &mut nv12_buf,
                );
                true
            };

            if got_nv12 {
                let force_idr = sent_video_frames == 0 || idr_req.swap(false, Ordering::SeqCst);
                if let Ok(Some((h264_bytes, is_keyframe))) =
                    enc.encode_nv12(&nv12_buf, input_idx, force_idr)
                {
                    sent_video_frames += 1;
                    let shards = packetize_video_frame(
                        VideoFrameMeta {
                            frame_id: sent_video_frames,
                            width: ew as u16,
                            height: eh as u16,
                            codec: VideoCodecFormat::H264AnnexB,
                            is_keyframe,
                            capture_time_us: capture_us,
                        },
                        &h264_bytes,
                        fec_pct,
                    );
                    for shard in shards {
                        if !send_pkt(&Packet::VideoShard(shard)) {
                            running.store(false, Ordering::SeqCst);
                            break;
                        }
                    }
                    if sent_video_frames.is_multiple_of(15) {
                        update_frame_counter(sent_video_frames, kbps, fec_pct);
                    }
                }
                input_idx += 1;
                produced_h264 = true;
            }
        }

        #[cfg(not(windows))]
        let produced_h264 = {
            let _ = (&idr_req, requested_codec, &mut input_idx);
            false
        };

        if !produced_h264 {
            let quality = if kbps >= 8_000 {
                72
            } else if kbps >= 5_000 {
                60
            } else {
                48
            };
            sent_video_frames += 1;
            if let Ok(frame) =
                capture::capture_and_encode_frame(sent_video_frames, width, height, quality)
            {
                let shards = packetize_video_frame(
                    VideoFrameMeta {
                        frame_id: sent_video_frames,
                        width: frame.width,
                        height: frame.height,
                        codec: frame.codec,
                        is_keyframe: frame.is_keyframe,
                        capture_time_us: frame.capture_time_us,
                    },
                    &frame.bytes,
                    fec_pct,
                );
                for shard in shards {
                    if !send_pkt(&Packet::VideoShard(shard)) {
                        running.store(false, Ordering::SeqCst);
                        break;
                    }
                }
                if sent_video_frames.is_multiple_of(15) {
                    update_frame_counter(sent_video_frames, kbps, fec_pct);
                }
            }
        }

        // Hybrid high-precision host frame pacing (avoids Windows 15.6ms sleep drift at 60/90/120Hz)
        let now = std::time::Instant::now();
        if let Some(remaining) = next_frame_deadline.checked_duration_since(now) {
            if remaining > Duration::from_millis(2) {
                std::thread::sleep(remaining - Duration::from_millis(2));
            }
            while std::time::Instant::now() < next_frame_deadline {
                std::thread::yield_now();
            }
        }
    }

    info!(
        "Video/Audio stream thread stopped ({} video frames sent to {})",
        sent_video_frames, peer
    );
}
