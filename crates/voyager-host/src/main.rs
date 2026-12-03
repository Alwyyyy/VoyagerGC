#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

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
use clap::Parser;
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch, Mutex};
use tracing::{info, warn};
use uuid::Uuid;
use voyager_protocol::abr::{AbrConfig, AbrController};
use voyager_protocol::library::{GameEntry, GameProfile, GameSource, LaunchMode};
use voyager_protocol::media::{VideoCodecFormat, VideoFrameMeta, VideoPacketizer};
use voyager_protocol::packet::{Packet, SessionState};
use voyager_protocol::DEFAULT_UDP_PORT;
use voyager_transport::crypto::{PeerRole, SessionCipher};
use voyager_transport::lan_beacon::{run_lan_beacon, LanBeaconPayload};
use voyager_transport::relay::{spawn_host_relay_loop, HostRelayEvent, RelaySendHandle};
use voyager_transport::session::{detect_local_ipv4, detect_tailscale_ipv4, EncryptedUdpEndpoint};

#[derive(Parser)]
#[command(
    name = "voyager-gc-host",
    version,
    about = "Voyager GC: Personal Game Cloud Host (Web Dashboard + System Tray)"
)]
struct HostArgs {
    #[arg(long, default_value_t = DEFAULT_UDP_PORT)]
    port: u16,
    #[arg(long, default_value_t = DEFAULT_UDP_PORT)]
    web_port: u16,
    #[arg(long)]
    name: Option<String>,
    /// Disable automatic browser opening on startup
    #[arg(long)]
    no_browser: bool,
    /// Disable WAN STUN P2P discovery (LAN only)
    #[arg(long)]
    lan_only: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    std::panic::set_hook(Box::new(|info| {
        let log_path = config::config_dir().join("crash.log");
        let _ = std::fs::create_dir_all(config::config_dir());
        let _ = std::fs::write(&log_path, format!("Voyager GC Host panic: {info}\n"));
    }));

    let args = HostArgs::parse();
    run_host(
        args.port,
        args.web_port,
        args.name,
        !args.lan_only,
        args.no_browser,
    )
    .await
}

fn build_combined_library(custom_games: &[GameEntry]) -> Vec<GameEntry> {
    let mut games = scanner::scan_all_libraries();
    games.extend(custom_games.iter().cloned());
    games
}

async fn run_host(
    port: u16,
    web_port: u16,
    custom_name: Option<String>,
    enable_wan: bool,
    no_browser: bool,
) -> Result<()> {
    let dashboard_url = format!("http://127.0.0.1:{web_port}");

    // Single-instance check: if the Web Dashboard port is already active, just open it and exit.
    let web_listener =
        match TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), web_port)).await {
            Ok(l) => l,
            Err(_) => {
                if !no_browser {
                    tray::open_dashboard_url(&dashboard_url);
                }
                return Ok(());
            }
        };

    let lan_ip = detect_local_ipv4();
    let tailscale_ip = detect_tailscale_ipv4();
    let mut cfg = config::load_or_create_config(custom_name, port, &lan_ip)?;
    cfg.pairing_ticket.tailscale_ip = tailscale_ip.clone();
    let _ = config::save_config(&cfg);
    let shared_key = cfg.pairing_ticket.session_key_bytes()?;
    let encoder = capture::detect_hardware_encoder();
    let drivers = capture::detect_installed_drivers();

    let upnp_gateway = if enable_wan {
        voyager_transport::wan::try_upnp_map_udp_port(&lan_ip, port).await
    } else {
        None
    };

    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let endpoint =
        Arc::new(EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Host).await?);

    let wan_summary = if enable_wan {
        if let Some(wan) = endpoint
            .discover_wan_endpoint(Duration::from_millis(1500))
            .await
        {
            // If UPnP mapped our exact external UDP port, advertise that predictable port;
            // otherwise advertise the STUN-mapped external IP:port.
            let mapped = if upnp_gateway.is_some() {
                format!("{}:{}", wan.mapped_addr.ip(), port)
            } else {
                wan.mapped_addr.to_string()
            };
            cfg.pairing_ticket.wan_endpoint = Some(mapped.clone());
            let _ = config::save_config(&cfg);
            let upnp_tag = if let Some(ref gw) = upnp_gateway {
                format!(", UPnP OK via {gw}")
            } else {
                ", STUN keepalive active".into()
            };
            let ts_tag = match tailscale_ip {
                Some(ref ip) => format!(", Tailscale {ip}"),
                None => String::new(),
            };
            format!(
                "{mapped} (via {}, {:.1} ms{upnp_tag}{ts_tag})",
                wan.stun_server, wan.rtt_ms
            )
        } else {
            cfg.pairing_ticket.wan_endpoint = None;
            match tailscale_ip {
                Some(ref ip) => format!("Tailscale {ip} (WAN STUN unavailable)"),
                None => "unavailable (LAN only)".into(),
            }
        }
    } else {
        cfg.pairing_ticket.wan_endpoint = None;
        match tailscale_ip {
            Some(ref ip) => format!("Tailscale {ip} (WAN STUN disabled)"),
            None => "disabled (LAN only)".into(),
        }
    };

    // Keep router NAT pinhole & UPnP lease alive continuously so mobile data can connect anytime.
    if enable_wan {
        let ep_keepalive = Arc::clone(&endpoint);
        let lan_ip_bg = lan_ip.clone();
        tokio::spawn(async move {
            let mut stun_tick = tokio::time::interval(Duration::from_secs(20));
            let mut upnp_counter = 0u32;
            loop {
                stun_tick.tick().await;
                ep_keepalive.send_wan_keepalive().await;
                upnp_counter = upnp_counter.wrapping_add(1);
                if upnp_counter.is_multiple_of(30) {
                    let _ = voyager_transport::wan::try_upnp_map_udp_port(&lan_ip_bg, port).await;
                }
            }
        });
    }

    let beacon_payload = LanBeaconPayload {
        host_name: cfg.host_name.clone(),
        host_public_key_b64: cfg.pairing_ticket.host_public_key_b64.clone(),
        udp_port: port,
    };
    tokio::spawn(run_lan_beacon(beacon_payload));

    let initial_games = build_combined_library(&cfg.custom_games);
    let actual_web_port = web_listener.local_addr()?.port();
    let dashboard_url = format!("http://127.0.0.1:{actual_web_port}");

    let initial_relay_url = cfg.pairing_ticket.relay_url.clone();
    let host_key_for_relay = cfg.pairing_ticket.host_public_key_b64.clone();
    let wan_hint_for_relay = cfg.pairing_ticket.wan_endpoint.clone();
    let (relay_tx, mut relay_cfg_rx) = watch::channel(initial_relay_url);

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let (stream_stop_tx, mut stream_stop_rx) = watch::channel(());
    let state = Arc::new(state::HostRuntimeState {
        cfg: Mutex::new(cfg),
        games: Mutex::new(initial_games),
        encoder,
        drivers,
        lan_ip: lan_ip.clone(),
        udp_port: port,
        web_port: actual_web_port,
        wan_summary: Mutex::new(wan_summary),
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
        stream_stop_tx,
        shutdown_tx,
        relay_tx,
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

    let ep_loop = Arc::clone(&endpoint);
    let state_loop = Arc::clone(&state);

    let current_relay_handle: Arc<Mutex<Option<RelaySendHandle>>> = Arc::new(Mutex::new(None));
    let (relay_event_tx, mut relay_event_rx) = mpsc::unbounded_channel::<HostRelayEvent>();
    {
        let relay_handle_slot = Arc::clone(&current_relay_handle);
        let relay_cipher = Arc::new(SessionCipher::new(shared_key, PeerRole::Host));
        tokio::spawn(async move {
            let mut forward_task: Option<tokio::task::JoinHandle<()>> = None;
            loop {
                let maybe_url = relay_cfg_rx.borrow_and_update().clone();
                if let Some(prev) = forward_task.take() {
                    prev.abort();
                }
                *relay_handle_slot.lock().await = None;

                if let Some(url) = maybe_url {
                    let (handle, mut rx) = spawn_host_relay_loop(
                        url,
                        host_key_for_relay.clone(),
                        wan_hint_for_relay.clone(),
                        Arc::clone(&relay_cipher),
                    );
                    *relay_handle_slot.lock().await = Some(handle);
                    let tx_fwd = relay_event_tx.clone();
                    forward_task = Some(tokio::spawn(async move {
                        while let Some(ev) = rx.recv().await {
                            if tx_fwd.send(ev).is_err() {
                                break;
                            }
                        }
                    }));
                }

                if relay_cfg_rx.changed().await.is_err() {
                    break;
                }
            }
        });
    }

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
            let mut launch_task: Option<tokio::task::JoinHandle<(GameEntry, LaunchMode, ReplyTarget, bool)>> = None;
            let mut recv_buffer = Box::new([0; voyager_transport::session::MAX_UDP_DATAGRAM]);
            let mut owned: Option<launcher::SessionGame> = None;
            let mut phone_display = None;
            let mut manual_stream_bitrate = None;
            let mut owner = String::new();
            let mut mouse = input::MouseBridge::default();
            let mut keyboard = input::KeyboardBridge::default();
            let mut last_cursor_ibeam = false;
            let mut mouse_peer = None;
            let mut stream_target: Option<ReplyTarget> = None;
            let mut last_seen = std::time::Instant::now();
            let mut controller_released = false;
            let mut watchdog = tokio::time::interval(Duration::from_millis(400));
            loop {
                let (packet, target) = tokio::select! {
                    _ = stream_stop_rx.changed() => {
                        if let Some(task) = launch_task.take() { task.abort(); }
                        state_loop.clear_stream().await;
                        mouse.reset();
                        keyboard.reset();
                        last_cursor_ibeam = false;
                        if let Some(target) = stream_target.take() {
                            let _ = target.send_packet(&ep_loop,
                                &Packet::SessionStateUpdate(SessionState::Stopped)).await;
                        }
                        mouse_peer = None;
                        owner.clear();
                        if let Some(g) = owned.take() {
                            tokio::task::spawn_blocking(move || drop(g));
                        }
                        phone_display.take();
                        continue;
                    }
                    result = async {
                        match launch_task.as_mut() {
                            Some(task) => task.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        launch_task.take();
                        if let Ok((game, mode, target, ready)) = result {
                            let update = if ready {
                                SessionState::InGame { game_id: game.id, game_title: game.title, mode }
                            } else {
                                warn!("Game window not ready for '{}'", game.title);
                                SessionState::WaitingForWindow { game_id: game.id, game_title: game.title }
                            };
                            let _ = target.send_packet(&ep_loop, &Packet::SessionStateUpdate(update)).await;
                        }
                        continue;
                    }
                    _ = watchdog.tick() => {
                        let stream_on = state_loop.stream_active.load(Ordering::SeqCst);
                        if stream_on {
                            let ibeam = input::is_cursor_ibeam();
                            if ibeam != last_cursor_ibeam {
                                last_cursor_ibeam = ibeam;
                                if let Some(ref st) = stream_target {
                                    let _ = st.send_packet(&ep_loop, &Packet::CursorHint { is_text_input: ibeam }).await;
                                }
                            }
                        }
                        if mouse_peer.is_some() && (!stream_on
                            || last_seen.elapsed() >= Duration::from_secs(4)) {
                            mouse.reset();
                        }
                        let disconnect_grace = if stream_on { Duration::from_secs(15) } else { Duration::from_secs(4) };
                        if !owner.is_empty() && !controller_released && last_seen.elapsed() >= disconnect_grace {
                            state_loop.gamepad.lock().await.disconnect();
                            controller_released = true;
                        }
                        if !owner.is_empty() && last_seen.elapsed() >= Duration::from_secs(180) {
                            if let Some(task) = launch_task.take() { task.abort(); }
                            state_loop.clear_stream().await;
                            if let Some(g) = owned.take() {
                                tokio::task::spawn_blocking(move || drop(g));
                            }
                            phone_display.take();
                            mouse_peer = None;
                            stream_target = None;
                            keyboard.reset();
                            last_cursor_ibeam = false;
                            owner.clear();
                        }
                        continue;
                    }
                    recv = ep_loop.recv_packet_with_buffer(&mut recv_buffer) => {
                        match recv {
                            Ok((pkt, peer)) => (pkt, ReplyTarget::Udp(peer)),
                            Err(err) => {
                                warn!("UDP recv error (continuing): {}", err);
                                continue;
                            }
                        }
                    }
                    Some(ev) = relay_event_rx.recv() => {
                        match ev {
                            HostRelayEvent::Packet { client_id, packet } => {
                                let Some(handle) = current_relay_handle.lock().await.clone() else {
                                    continue;
                                };
                                (packet, ReplyTarget::Relay(client_id, handle))
                            }
                            HostRelayEvent::ClientWanHint(addr_str) => {
                                if let Ok(addr) = addr_str.parse::<SocketAddr>() {
                                    info!("Relay signaled client WAN hint {}, firing UDP NAT punch burst", addr);
                                    let ep_punch = Arc::clone(&ep_loop);
                                    tokio::spawn(async move {
                                        for i in 0..4u64 {
                                            let _ = ep_punch.send_nat_punch(addr, 0x564F_5947 + i).await;
                                            tokio::time::sleep(Duration::from_millis(120)).await;
                                        }
                                    });
                                }
                                continue;
                            }
                            HostRelayEvent::Status(msg) => {
                                info!("Cloud Relay: {}", msg);
                                state_loop.push_event("INFO", format!("Cloud Relay: {msg}")).await;
                                continue;
                            }
                        }
                    }
                };
                let peer_label = target.label();
                if peer_label == owner { last_seen = std::time::Instant::now(); }
                let reserved = !owner.is_empty() && peer_label != owner
                    && last_seen.elapsed() < Duration::from_secs(4);
                if reserved && !matches!(&packet, Packet::HandshakeHello { .. } | Packet::LibraryRequest
                    | Packet::RequestArtwork | Packet::Ping { .. } | Packet::NatPunch { .. }) {
                    continue;
                }
                let mut launch_display=None;
                let packet = match packet {
                    Packet::LaunchOnDisplay{game_id,mode,width,height}=>{
                        launch_display=Some((width.clamp(320,3840)&!1,height.clamp(180,2160)&!1));
                        Packet::LaunchGame{game_id,mode}
                    }
                    Packet::PhoneStream {stream_id,width,height,fps,codec,manual_bitrate_kbps,full_range,hdr,audio_channels} => {
                        owner = peer_label.clone();
                        last_seen = std::time::Instant::now();
                        let (width,height) = phone_display.get_or_insert_with(display::PhoneDisplay::default)
                            .apply(width.clamp(320,3840)&!1,height.clamp(180,2160)&!1);
                        Packet::StartStream {stream_id,width,height,fps,codec,max_frames:0,manual_bitrate_kbps,full_range,hdr,audio_channels}
                    }
                    packet @ Packet::StartStream {..} => {phone_display.take(); packet}
                    packet => packet,
                };
                match packet {
                    Packet::NatPunch { nonce } => {
                        if let ReplyTarget::Udp(peer) = target {
                            info!("UDP NAT hole-punch received from {} (nonce={})", peer, nonce);
                            let _ = ep_loop.send_nat_punch(peer, nonce).await;
                        }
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
                            peer_label,
                            negotiated.width,
                            negotiated.height,
                            negotiated.fps,
                            negotiated.codec,
                            negotiated.initial_bitrate_kbps,
                            negotiated.bt_coexistence_guard
                        );
                        if !reserved && !state_loop.stream_active.load(Ordering::SeqCst) {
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
                            sess.peer_addr = Some(peer_label.clone());
                            sess.codec = Some(format!("{:?}", negotiated.codec));
                            sess.width = negotiated.width;
                            sess.height = negotiated.height;
                            sess.target_fps = negotiated.fps;
                            sess.bitrate_kbps = negotiated.initial_bitrate_kbps;
                        }
                        state_loop
                            .push_event(
                                "INFO",
                                format!("Client '{}' ({}) paired from {}", client_name, device.model_name, peer_label),
                            )
                            .await;
                        }
                        let host_name = state_loop.cfg.lock().await.host_name.clone();
                        if let Err(err) = target
                            .send_packet(
                                &ep_loop,
                                &Packet::HandshakeAck {
                                    host_name,
                                    negotiated,
                                    encoder_backend: encoder.as_label().into(),
                                },
                            )
                            .await
                        {
                            warn!("Failed to send HandshakeAck: {}", err);
                        }
                    }
                    Packet::LibraryRequest => {
                        let list = state_loop.games.lock().await.clone();
                        spawn_library_transfer(Arc::clone(&ep_loop), target, list);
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
                        let list = {
                            let mut list = state_loop.games.lock().await;
                            list.push(entry);
                            list.clone()
                        };
                        state_loop.push_event("INFO", format!("Added manual game '{title}' from mobile client")).await;
                        spawn_library_transfer(Arc::clone(&ep_loop), target, list);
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
                            if owned.as_ref().is_some_and(|active| active.id==game.id) && owner!=peer_label && launch_task.is_none() {
                                owner=peer_label.clone();
                                last_seen=std::time::Instant::now();
                                let _=target.send_packet(&ep_loop,&Packet::SessionStateUpdate(SessionState::InGame{game_id:game.id,game_title:game.title,mode})).await;
                                continue;
                            }
                            if let Some(task) = launch_task.take() { task.abort(); }
                            state_loop.clear_stream().await;
                            if let Some(g) = owned.take() {
                                tokio::task::spawn_blocking(move || drop(g));
                            }
                            phone_display.take();
                            if let Some((width,height))=launch_display{
                                phone_display.get_or_insert_with(display::PhoneDisplay::default).apply(width,height);
                            }
                            let mode = LaunchMode::Desktop;
                            let started = std::time::SystemTime::now();
                            owner = peer_label.clone();
                            stream_target = Some(target.clone());
                            last_seen = std::time::Instant::now();
                            // Plug virtual Xbox 360 controller BEFORE spawning the game so non-Steam
                            // games that only scan XInput/DirectInput on startup see it immediately.
                            state_loop.gamepad.lock().await.pre_connect();
                            controller_released = false;
                            let audio_cfg = audio::AudioCaptureConfig::low_latency_stereo(mode);
                            info!(
                                "Launching '{}' (desktop capture, audio={:?}, {}Hz)",
                                game.title, audio_cfg.isolation, audio_cfg.sample_rate_hz
                            );
                            *state_loop.active_guard.lock().await =
                                Some(display::DisplayWatchdogGuard::enter(mode));
                            state_loop.session.lock().await.active_game_title =
                                Some(game.title.clone());
                            state_loop
                                .push_event(
                                    "INFO",
                                    format!("Launching '{}' for {}", game.title, peer_label),
                                )
                                .await;

                            let _ = target.send_packet(&ep_loop, &Packet::SessionStateUpdate(
                                SessionState::LaunchingSplash {
                                    game_id: game.id, game_title: game.title.clone(),
                                    status_text: format!("Starting {}...", game.title),
                                }
                            )).await;
                            match launcher::spawn_launch_target(&game) {
                                Ok(child) => {
                                    let child_pid = child.as_ref().map(std::process::Child::id);
                                    owned = Some(launcher::SessionGame::new(child, &game, started));
                                    launch_task = Some(tokio::spawn(async move {
                                        let ready = launcher::wait_for_game_window(&game, child_pid).await;
                                        (game, mode, target, ready)
                                    }));
                                }
                                Err(err) => {
                                    phone_display.take();
                                    state_loop.clear_stream().await;
                                    owner.clear();
                                    stream_target = None;
                                    warn!("Failed to launch '{}': {}", game.title, err);
                                    let _ = target.send_packet(&ep_loop,
                                        &Packet::SessionStateUpdate(SessionState::Stopped)).await;
                                }
                            }
                        } else {
                            warn!("Requested unknown game_id {}", game_id);
                            let _ = target
                                .send_packet(&ep_loop, &Packet::SessionStateUpdate(SessionState::Library))
                                .await;
                        }
                    }
                    Packet::StartStream {
                        stream_id,
                        width,
                        height,
                        fps,
                        max_frames,
                        codec,
                        manual_bitrate_kbps,
                        full_range,
                        hdr,
                        audio_channels,
                    } => {
                        if mouse_peer.as_ref() != Some(&peer_label) || !state_loop.stream_active.load(Ordering::SeqCst) {
                            mouse.reset();
                        }
                        if owner != peer_label {
                            state_loop.gamepad.lock().await.disconnect();
                        }
                        state_loop.gamepad.lock().await.pre_connect();
                        controller_released = false;
                        mouse_peer = Some(peer_label.clone());
                        stream_target = Some(target.clone());
                        owner = peer_label.clone();
                        last_seen = std::time::Instant::now();
                        let width = width.clamp(320, 3840) & !1;
                        let height = height.clamp(180, 2160) & !1;
                        let effective_fps = fps.clamp(15, 240);
                        manual_stream_bitrate = manual_bitrate_kbps.map(|kbps| kbps.clamp(500, 100_000));
                        let manual_bitrate = manual_stream_bitrate;
                        let remote_ceiling = (target.is_remote_video() && manual_bitrate.is_none())
                            .then(|| remote_video_ceiling(width, height, effective_fps));
                        let initial_abr = {
                            let mut abr = state_loop.abr.lock().await;
                            abr.set_stream_ceiling(remote_ceiling);
                            (abr.current_bitrate_kbps(), abr.current_fec_percentage())
                        };
                        if hdr {
                            info!("HDR requested; streaming in SDR because capture supplies 8-bit SDR frames");
                        }
                        let gen = state_loop
                            .stream_generation
                            .fetch_add(1, Ordering::SeqCst)
                            .wrapping_add(1);
                        info!(
                            "Starting live stream #{} to {} ({}x{} @ {}fps, codec={:?}, max_frames={})",
                            gen, peer_label, width, height, effective_fps, codec, max_frames
                        );
                        state_loop.stream_active.store(true, Ordering::SeqCst);
                        {
                            let mut sess = state_loop.session.lock().await;
                            sess.width = u32::from(width);
                            sess.height = u32::from(height);
                            sess.target_fps = u32::from(effective_fps);
                            sess.codec = Some(format!("{:?}", codec));
                            sess.frames_sent = 0;
                            sess.video_capture_fps = 0.0;
                            sess.video_input_fps = 0.0;
                            sess.video_encoded_fps = 0.0;
                            sess.video_send_fps = 0.0;
                            sess.video_wire_kbps = 0;
                            sess.video_peak_frame_bytes = 0;
                            sess.bitrate_kbps = manual_bitrate.unwrap_or(initial_abr.0);
                        }
                        state_loop
                            .push_event(
                                "INFO",
                                format!(
                                    "Started live video/audio stream to {} ({}x{}@{}fps)",
                                    peer_label, width, height, effective_fps
                                ),
                            )
                            .await;
                        let (video_tx, video_rx) = mpsc::channel(1);
                        let (audio_tx, audio_rx) = mpsc::channel(2);
                        tokio::spawn(send_stream_media(
                            Arc::clone(&ep_loop), Arc::clone(&state_loop), gen,
                            target.clone(), video_rx,
                        ));
                        tokio::spawn(send_stream_audio(
                            Arc::clone(&ep_loop), Arc::clone(&state_loop), gen,
                            target.clone(), audio_rx,
                        ));
                        let st_stream = Arc::clone(&state_loop);
                        let audio_state = Arc::clone(&state_loop);
                        let desired_channels = audio_channels.unwrap_or(
                            state_loop.cfg.lock().await.stream_settings.audio_channels);
                        std::thread::spawn(move || run_stream_audio(audio_tx, audio_state, gen, stream_id, desired_channels));

                        std::thread::spawn(move || {
                            run_live_capture_stream_thread(
                                initial_abr, video_tx,
                                st_stream,
                                gen,
                                stream_id,
                                target,
                                width,
                                height,
                                effective_fps,
                                max_frames,
                                codec,
                                manual_bitrate,
                                full_range,
                            );
                        });
                    }
                    Packet::StopStream | Packet::StopSession => {
                        if owner != peer_label { continue; }
                        if let Some(task) = launch_task.take() { task.abort(); }
                        state_loop.clear_stream().await;
                        mouse.reset();
                        keyboard.reset();
                        last_cursor_ibeam = false;
                        mouse_peer = None;
                        stream_target = None;
                        owner.clear();
                        if let Some(g) = owned.take() {
                            tokio::task::spawn_blocking(move || drop(g));
                        }
                        phone_display.take();
                        let _ = target.send_packet(&ep_loop,
                            &Packet::SessionStateUpdate(SessionState::Library)).await;
                        state_loop.push_event("INFO", format!("Stream stopped by client {peer_label}")).await;
                    }
                    Packet::MouseInput { seq, state } => {
                        if mouse_peer.as_ref() == Some(&peer_label) && state_loop.stream_active.load(Ordering::SeqCst) {
                            mouse.apply(seq, state);
                            let ibeam = input::is_cursor_ibeam();
                            if ibeam != last_cursor_ibeam {
                                last_cursor_ibeam = ibeam;
                                let _ = target.send_packet(&ep_loop, &Packet::CursorHint { is_text_input: ibeam }).await;
                            }
                        }
                    }
                    Packet::KeyboardInput { seq, event } => {
                        if owner == peer_label && state_loop.stream_active.load(Ordering::SeqCst) {
                            keyboard.apply(seq, &event);
                        }
                    }
                    Packet::GamepadInput { seq, state: gp_state } => {
                        if owner == peer_label && state_loop.stream_active.load(Ordering::SeqCst) {
                            state_loop.gamepad.lock().await.apply_input(seq, gp_state);
                            controller_released = false;
                        }
                    }
                    Packet::RequestArtwork => {
                        let games=state_loop.games.lock().await.clone();
                        let ep=Arc::clone(&ep_loop);
                        tokio::spawn(async move {
                            for game in games {
                                let id=game.id;
                                if let Ok(Some(jpeg))=tokio::task::spawn_blocking(move || scanner::library_artwork(&game)).await {
                                    if target.send_packet(&ep,&Packet::Artwork{id,jpeg}).await.is_err(){break}
                                }
                            }
                        });
                    }
                    Packet::RequestKeyframe => {
                        if owner == peer_label { state_loop.idr_requested.store(true, Ordering::SeqCst); }
                    }
                    Packet::InstallSteamGame { app_id } => {
                        let ok = scanner::trigger_steam_install(&app_id);
                        info!("Steam install requested from {peer_label} for app_id={app_id} (ok={ok})");
                        state_loop
                            .push_event("INFO", format!("Triggered Steam install for App {app_id}"))
                            .await;
                    }
                    Packet::TelemetryFeedback(sample) => {
                        if owner != peer_label || !state_loop.stream_active.load(Ordering::SeqCst) { continue; }
                        let rtt = sample.rtt_ms;
                        let mut decision = state_loop.abr.lock().await.update(sample);
                        if state_loop.stream_active.load(Ordering::SeqCst) {
                            if let Some(kbps) = manual_stream_bitrate {
                                decision.target_bitrate_kbps = kbps;
                            }
                        }
                        if decision.request_idr_keyframe {
                            state_loop.idr_requested.store(true, Ordering::SeqCst);
                        }
                        {
                            let mut sess = state_loop.session.lock().await;
                            sess.bitrate_kbps = decision.target_bitrate_kbps;
                            sess.fec_percentage = decision.fec_percentage;
                            sess.rtt_ms = rtt;
                        }
                        if let Err(err) = target
                            .send_packet(&ep_loop, &Packet::AbrUpdate(decision))
                            .await
                        {
                            warn!("Failed to send AbrUpdate: {}", err);
                        }
                    }
                    Packet::Ping { client_time_us } => {
                        let host_time_us = now_micros();
                        if let Err(err) = target
                            .send_packet(
                                &ep_loop,
                                &Packet::Pong {
                                    client_time_us,
                                    host_time_us,
                                },
                            )
                            .await
                        {
                            warn!("Failed to send Pong: {}", err);
                        }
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

#[derive(Clone)]
enum ReplyTarget {
    Udp(SocketAddr),
    Relay(u32, RelaySendHandle),
}

impl ReplyTarget {
    fn label(&self) -> String {
        match self {
            Self::Udp(addr) => addr.to_string(),
            Self::Relay(cid, _) => format!("relay:{cid}"),
        }
    }

    fn is_remote_video(&self) -> bool {
        match self {
            Self::Udp(peer) => match peer.ip() {
                IpAddr::V4(ip) => !ip.is_private() && !ip.is_loopback() && !ip.is_link_local(),
                IpAddr::V6(ip) => {
                    !ip.is_unique_local() && !ip.is_loopback() && !ip.is_unicast_link_local()
                }
            },
            Self::Relay(..) => true,
        }
    }

    async fn send_packet(&self, ep: &EncryptedUdpEndpoint, pkt: &Packet) -> anyhow::Result<()> {
        match self {
            Self::Udp(addr) => ep
                .send_packet(pkt, *addr)
                .await
                .map(|_| ())
                .map_err(Into::into),
            Self::Relay(cid, handle) => handle.send_packet(*cid, pkt).await,
        }
    }
}

fn remote_video_ceiling(width: u16, height: u16, fps: u16) -> u32 {
    let pixels_per_second = u64::from(width) * u64::from(height) * u64::from(fps);
    // Reserve room for packet headers, FEC, audio, and a mobile link's variable throughput.
    ((pixels_per_second * 65 / 1_000_000) as u32).clamp(750, 6_000)
}

fn spawn_library_transfer(
    endpoint: Arc<EncryptedUdpEndpoint>,
    target: ReplyTarget,
    games: Vec<GameEntry>,
) {
    tokio::spawn(async move {
        match voyager_protocol::library::LibraryPage::paginate(&games) {
            Ok(pages) => {
                for page in pages {
                    if let Err(error) = target
                        .send_packet(&endpoint, &Packet::LibraryPage(page))
                        .await
                    {
                        warn!("Library transfer failed: {error}");
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            }
            Err(error) => warn!("Library transfer failed: {error}"),
        }
    });
}

// Keep mobile frame bursts bounded without adding a full frame of delay to ordinary scenes.
struct RemoteFramePacing {
    shards_per_batch: usize,
    interval: Duration,
}

impl RemoteFramePacing {
    fn new(shards: usize, wire_bytes: usize, kbps: u32) -> Self {
        const BATCH_SHARDS: usize = 8;
        let intervals = shards.saturating_sub(1) / BATCH_SHARDS;
        let interval = if intervals == 0 {
            Duration::ZERO
        } else {
            // Two times the encoded bitrate leaves room for FEC and occasional keyframes.
            let spread_us = (wire_bytes as u64 * 4_000 / u64::from(kbps.max(500))).min(24_000);
            Duration::from_micros(spread_us / intervals as u64)
        };
        Self {
            shards_per_batch: BATCH_SHARDS,
            interval,
        }
    }

    fn deadline(&self, start: tokio::time::Instant, sent: usize) -> Option<tokio::time::Instant> {
        if sent == 0 || self.interval.is_zero() || !sent.is_multiple_of(self.shards_per_batch) {
            return None;
        }
        Some(start + self.interval * (sent / self.shards_per_batch) as u32)
    }
}

struct OutgoingVideo {
    meta: VideoFrameMeta,
    bytes: Vec<u8>,
    kbps: u32,
    fec_pct: u8,
}

async fn send_stream_media(
    endpoint: Arc<EncryptedUdpEndpoint>,
    state: Arc<state::HostRuntimeState>,
    generation: u64,
    target: ReplyTarget,
    mut video_rx: mpsc::Receiver<OutgoingVideo>,
) {
    let is_active = || {
        state.stream_active.load(Ordering::SeqCst)
            && state.stream_generation.load(Ordering::SeqCst) == generation
    };
    let mut sent = 0u64;
    let mut stats_at = std::time::Instant::now();
    let mut stats_frames = 0u32;
    let mut stats_bytes = 0usize;
    let mut stats_peak_frame_bytes = 0usize;
    let mut send_failed = false;
    let mut udp_scratch = Vec::with_capacity(1280);
    let mut packet = Packet::VideoShard(Default::default());
    let pace_remote_udp = target.is_remote_video() && matches!(&target, ReplyTarget::Udp(_));
    'frames: while let Some(frame) = video_rx.recv().await {
        if !is_active() {
            return;
        }
        let fec_pct = if frame.meta.is_keyframe {
            frame.fec_pct.max(20)
        } else {
            frame.fec_pct
        };
        let mut shards = VideoPacketizer::new(frame.meta, &frame.bytes, fec_pct);
        let frame_start = tokio::time::Instant::now();
        let mut pacer = None;
        let mut sent_shards = 0;
        let bytes_before_frame = stats_bytes;
        loop {
            let Packet::VideoShard(shard) = &mut packet else {
                unreachable!()
            };
            if !shards.write_next(shard) {
                break;
            }
            if !is_active() {
                return;
            }
            if pace_remote_udp && sent_shards == 0 {
                let shard_count = usize::from(shard.data_shards) + usize::from(shard.parity_shards);
                // Reserve packet envelope + UDP/IP overhead in addition to the shard payload.
                pacer = Some(RemoteFramePacing::new(
                    shard_count,
                    shard_count * (shard.payload.len() + 128),
                    frame.kbps,
                ));
            }
            if let Some(deadline) = pacer
                .as_ref()
                .and_then(|p| p.deadline(frame_start, sent_shards))
            {
                tokio::time::sleep_until(deadline).await;
                if !is_active() {
                    return;
                }
            }
            let result = match &target {
                ReplyTarget::Udp(peer) => endpoint
                    .send_packet_buffered(&packet, *peer, &mut udp_scratch)
                    .await
                    .map_err(anyhow::Error::from),
                _ => target.send_packet(&endpoint, &packet).await.map(|()| 0),
            };
            match result {
                Ok(bytes) => {
                    sent_shards += 1;
                    stats_bytes += bytes;
                }
                Err(error) => {
                    if !send_failed {
                        warn!("Video packet send failed: {error}");
                    }
                    send_failed = true;
                    state.idr_requested.store(true, Ordering::SeqCst);
                    continue 'frames;
                }
            }
        }
        send_failed = false;
        stats_peak_frame_bytes = stats_peak_frame_bytes.max(stats_bytes - bytes_before_frame);
        sent += 1;
        stats_frames += 1;
        let elapsed = stats_at.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let seconds = elapsed.as_secs_f32();
            let mut session = state.session.lock().await;
            if is_active() {
                session.frames_sent = sent;
                session.bitrate_kbps = frame.kbps;
                session.fec_percentage = fec_pct;
                session.codec = Some(format!("{:?}", frame.meta.codec));
                session.video_send_fps = stats_frames as f32 / seconds;
                session.video_wire_kbps = (stats_bytes as f32 * 8.0 / (seconds * 1000.0)) as u32;
                session.video_peak_frame_bytes = stats_peak_frame_bytes;
            }
            stats_frames = 0;
            stats_bytes = 0;
            stats_peak_frame_bytes = 0;
            stats_at = std::time::Instant::now();
        }
    }
}

async fn send_stream_audio(
    endpoint: Arc<EncryptedUdpEndpoint>,
    state: Arc<state::HostRuntimeState>,
    generation: u64,
    target: ReplyTarget,
    mut audio_rx: mpsc::Receiver<Packet>,
) {
    let mut send_failed = false;
    while let Some(audio) = audio_rx.recv().await {
        if !state.stream_active.load(Ordering::SeqCst)
            || state.stream_generation.load(Ordering::SeqCst) != generation
        {
            return;
        }
        match target.send_packet(&endpoint, &audio).await {
            Ok(()) => send_failed = false,
            Err(error) if !send_failed => {
                warn!("Audio packet send failed: {error}");
                send_failed = true;
            }
            Err(_) => {}
        }
    }
}

#[cfg(windows)]
struct HighResTimerGuard;

#[cfg(windows)]
impl HighResTimerGuard {
    fn new() -> Self {
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(u_period: u32) -> u32;
        }
        unsafe {
            let _ = timeBeginPeriod(1);
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        #[link(name = "winmm")]
        extern "system" {
            fn timeEndPeriod(u_period: u32) -> u32;
        }
        unsafe {
            let _ = timeEndPeriod(1);
        }
    }
}

fn run_stream_audio(
    tx: mpsc::Sender<Packet>,
    state: Arc<state::HostRuntimeState>,
    generation: u64,
    stream_id: u64,
    desired_channels: u8,
) {
    #[cfg(windows)]
    let _timer_guard = HighResTimerGuard::new();
    let Some(mut wasapi) = audio::WasapiLoopbackCapturer::start() else {
        return;
    };
    let mut config = audio::AudioCaptureConfig::low_latency_stereo(LaunchMode::PrivateMonitorOff);
    config.channels = wasapi.output_channels(desired_channels);
    if config.channels > 2 {
        config.frame_duration_ms = 5;
    }
    let mut framer = audio::AudioFramer::new(config);
    let samples = config.samples_per_frame();
    let interval = Duration::from_millis(u64::from(config.frame_duration_ms));
    let mut deadline = std::time::Instant::now() + interval;
    while !tx.is_closed()
        && state.stream_active.load(Ordering::SeqCst)
        && state.stream_generation.load(Ordering::SeqCst) == generation
    {
        std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
        if state.stream_generation.load(Ordering::SeqCst) != generation
            || !state.stream_active.load(Ordering::SeqCst)
        {
            break;
        }
        let mut packet = wasapi.poll_encoded_packet(&mut framer, now_micros(), samples);
        packet.stream_id = stream_id;
        let _ = tx.try_send(Packet::AudioFrame(packet));
        deadline = (deadline + interval).max(std::time::Instant::now());
    }
}

#[allow(clippy::too_many_arguments)]
fn run_live_capture_stream_thread(
    mut abr_settings: (u32, u8),
    video_tx: mpsc::Sender<OutgoingVideo>,
    state: Arc<state::HostRuntimeState>,
    stream_gen: u64,
    stream_id: u64,
    target: ReplyTarget,
    width: u16,
    height: u16,
    fps: u16,
    max_frames: u32,
    requested_codec: VideoCodecFormat,
    manual_bitrate_kbps: Option<u32>,
    #[cfg_attr(not(windows), allow(unused_variables))] full_range: bool,
) {
    #[cfg(windows)]
    let _timer_guard = HighResTimerGuard::new();
    let running = Arc::clone(&state.stream_active);
    let generation = Arc::clone(&state.stream_generation);
    #[cfg_attr(not(windows), allow(unused_variables))]
    let idr_req = Arc::clone(&state.idr_requested);

    let target_fps = fps.clamp(15, 240);
    let interval = Duration::from_nanos(1_000_000_000 / u64::from(target_fps));
    let mut next_frame_deadline = std::time::Instant::now();
    #[cfg(windows)]
    let constrain_bursts = target.is_remote_video() && manual_bitrate_kbps.is_none();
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
            let kbps = manual_bitrate_kbps.unwrap_or(abr_settings.0);
            match h264_encoder::MfH264Encoder::new(
                u32::from(width),
                u32::from(height),
                u32::from(target_fps),
                kbps * 1000,
                requested_codec,
                full_range,
                constrain_bursts,
            ) {
                Ok(e) => {
                    info!(
                        "{:?} Media Foundation active: {} (hardware={})",
                        e.codec(),
                        e.encoder_name(),
                        e.is_hardware()
                    );
                    Some(e)
                }
                Err(err) => {
                    warn!(
                        "Video MFT unavailable ({}), falling back to JPEG baseline",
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
    let mut last_kbps = manual_bitrate_kbps.unwrap_or(abr_settings.0);
    #[cfg(windows)]
    let mut applied_kbps = last_kbps;
    #[cfg(windows)]
    let mut last_forced_idr: Option<std::time::Instant> = None;
    #[cfg(windows)]
    let mut encoder_started = false;
    #[cfg(windows)]
    let mut dxgi_seeded = false;

    let mut queued_frames = 0u32;
    let mut stats_capture_frames = 0u32;
    let mut stats_input_frames = 0u32;
    let mut stats_encoded_frames = 0u32;
    let mut stats_at = std::time::Instant::now();
    let mut frame_id = 0u32;
    let mut capture_index = 0u32;
    let mut awaiting_idr = true;
    #[cfg(windows)]
    let time_origin = now_micros();
    #[cfg(windows)]
    let stream_start = std::time::Instant::now();
    #[cfg(windows)]
    let mut encoded = Vec::new();

    #[cfg(not(windows))]
    let _ = requested_codec;

    while running.load(Ordering::SeqCst)
        && generation.load(Ordering::SeqCst) == stream_gen
        && !video_tx.is_closed()
    {
        if max_frames > 0 && queued_frames >= max_frames {
            break;
        }
        next_frame_deadline += interval;
        let now_tick = std::time::Instant::now();
        if next_frame_deadline + interval < now_tick {
            next_frame_deadline = now_tick;
        }
        if let Ok(abr) = state.abr.try_lock() {
            abr_settings = (abr.current_bitrate_kbps(), abr.current_fec_percentage());
        }
        let (auto_kbps, fec_pct) = abr_settings;
        let kbps = manual_bitrate_kbps.unwrap_or(auto_kbps);
        #[cfg(windows)]
        let encoder_time_us = stream_start.elapsed().as_micros() as u64;
        capture_index = capture_index.wrapping_add(1);

        let mut queue_frame = |(w, h), codec, is_keyframe: bool, capture_time_us, bytes| {
            stats_encoded_frames += 1;
            frame_id = frame_id.wrapping_add(1);
            let inter_frame = codec != VideoCodecFormat::JpegBaseline;
            if inter_frame && awaiting_idr && !is_keyframe {
                return;
            }
            if max_frames > 0 && queued_frames >= max_frames {
                return;
            }
            let frame = OutgoingVideo {
                meta: VideoFrameMeta {
                    stream_id,
                    frame_id,
                    width: w,
                    height: h,
                    codec,
                    is_keyframe,
                    capture_time_us,
                },
                bytes,
                kbps,
                fec_pct,
            };
            if video_tx.try_send(frame).is_ok() {
                queued_frames += 1;
                if inter_frame && is_keyframe {
                    awaiting_idr = false;
                }
            } else if inter_frame {
                awaiting_idr = true;
                idr_req.store(true, Ordering::SeqCst);
            }
        };

        #[cfg(windows)]
        if let Some(enc) = h264_enc.as_mut() {
            let result = (|| -> anyhow::Result<()> {
                if manual_bitrate_kbps.is_none() && kbps != last_kbps {
                    if enc.update_bitrate(kbps * 1000) {
                        applied_kbps = kbps;
                    } else if kbps * 4 <= applied_kbps * 3 {
                        let (width, height) = enc.dimensions();
                        match h264_encoder::MfH264Encoder::new(
                            width,
                            height,
                            u32::from(target_fps),
                            kbps * 1000,
                            enc.codec(),
                            full_range,
                            constrain_bursts,
                        ) {
                            Ok(reconfigured) => {
                                *enc = reconfigured;
                                applied_kbps = kbps;
                                encoder_started = false;
                            }
                            Err(error) => {
                                warn!("Encoder rejected bitrate reduction to {kbps} kbps: {error}")
                            }
                        }
                    }
                    last_kbps = kbps;
                }
                let (ew, eh) = enc.dimensions();
                let mut drain = |enc: &mut h264_encoder::MfH264Encoder| -> anyhow::Result<()> {
                    enc.poll_output(&mut encoded)?;
                    for frame in encoded.drain(..) {
                        queue_frame(
                            (ew as u16, eh as u16),
                            enc.codec(),
                            frame.keyframe,
                            time_origin + frame.timestamp_us,
                            frame.bytes,
                        );
                    }
                    Ok(())
                };
                if enc.is_async() {
                    drain(enc)?;
                }
                // Skip capture before encoding when the transport is still holding the previous frame.
                // This keeps the encoder reference chain intact across short send stalls.
                if enc.can_submit() && video_tx.capacity() > 0 {
                    let dxgi_frame = if let Some(dx) = dxgi_cap.as_mut() {
                        match dx.capture_nv12(ew as usize, eh as usize, &mut nv12_buf) {
                            Ok(status) => {
                                let available = status != dxgi::CaptureFrame::Unavailable;
                                dxgi_seeded |= available;
                                stats_capture_frames +=
                                    u32::from(status == dxgi::CaptureFrame::Fresh);
                                available
                            }
                            Err(err) => {
                                warn!("DXGI capture error ({err}), recreating capturer");
                                dxgi_cap = dxgi::DxgiDesktopCapturer::new().ok();
                                dxgi_seeded = false;
                                false
                            }
                        }
                    } else {
                        false
                    };
                    let needs_seed = !dxgi_frame
                        && !dxgi_seeded
                        && stream_start.elapsed() >= Duration::from_millis(200);
                    if !dxgi_frame && (dxgi_cap.is_none() || needs_seed) {
                        let bgra =
                            capture::capture_bgra_pixels(capture_index, ew as u16, eh as u16);
                        stats_capture_frames += 1;
                        dxgi::bgra_to_scaled_nv12(
                            &bgra,
                            ew as usize,
                            eh as usize,
                            ew as usize,
                            eh as usize,
                            &mut nv12_buf,
                        );
                    }
                    if dxgi_frame || dxgi_cap.is_none() || needs_seed {
                        let interval_elapsed = last_forced_idr
                            .is_none_or(|last| last.elapsed() >= Duration::from_millis(500));
                        let force_idr = !encoder_started
                            || (interval_elapsed && idr_req.swap(false, Ordering::SeqCst));
                        if force_idr {
                            if !encoder_started {
                                idr_req.store(false, Ordering::SeqCst);
                            }
                            last_forced_idr = Some(std::time::Instant::now());
                        }
                        enc.submit_nv12(&nv12_buf, encoder_time_us, force_idr)?;
                        stats_input_frames += 1;
                        encoder_started = true;
                    }
                }
                drain(enc)?;
                while enc.has_pending_output()
                    && running.load(Ordering::SeqCst)
                    && generation.load(Ordering::SeqCst) == stream_gen
                {
                    let remaining =
                        next_frame_deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    std::thread::sleep(remaining.min(Duration::from_micros(750)));
                    drain(enc)?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                warn!("Video encoding failed ({error:#}), switching to JPEG");
                h264_enc = None;
            }
        }

        #[cfg(windows)]
        let use_jpeg = h264_enc.is_none();
        #[cfg(not(windows))]
        let use_jpeg = true;

        if use_jpeg && video_tx.capacity() > 0 {
            let quality = if kbps >= 8_000 {
                72
            } else if kbps >= 5_000 {
                60
            } else {
                48
            };
            if let Ok(frame) =
                capture::capture_and_encode_frame(capture_index, width, height, quality)
            {
                stats_capture_frames += 1;
                stats_input_frames += 1;
                queue_frame(
                    (frame.width, frame.height),
                    frame.codec,
                    frame.is_keyframe,
                    frame.capture_time_us,
                    frame.bytes,
                );
            }
        }

        let now = std::time::Instant::now();
        let stats_duration = now.duration_since(stats_at);
        if stats_duration >= Duration::from_secs(1) {
            if let Ok(mut session) = state.session.try_lock() {
                if generation.load(Ordering::SeqCst) == stream_gen {
                    session.video_capture_fps =
                        stats_capture_frames as f32 / stats_duration.as_secs_f32();
                    session.video_input_fps =
                        stats_input_frames as f32 / stats_duration.as_secs_f32();
                    session.video_encoded_fps =
                        stats_encoded_frames as f32 / stats_duration.as_secs_f32();
                }
            }
            stats_capture_frames = 0;
            stats_input_frames = 0;
            stats_encoded_frames = 0;
            stats_at = now;
        }
        if let Some(remaining) = next_frame_deadline.checked_duration_since(now) {
            if remaining > Duration::from_millis(2) {
                std::thread::sleep(remaining - Duration::from_millis(1));
            }
            while std::time::Instant::now() < next_frame_deadline {
                std::hint::spin_loop();
            }
        }
    }

    info!(
        "Video/audio capture stopped ({} video frames queued for {})",
        queued_frames,
        target.label()
    );
}

#[cfg(test)]
mod bitrate_tests {
    use super::*;

    #[test]
    fn paces_large_mobile_frames_and_leaves_small_frames_immediate() {
        let start = tokio::time::Instant::now();
        let small = RemoteFramePacing::new(6, 7_000, 3_500);
        assert!(small.deadline(start, 6).is_none());

        let big = RemoteFramePacing::new(96, 105_000, 3_500);
        assert!(big.deadline(start, 7).is_none());
        let first = big.deadline(start, 8).unwrap();
        let last = big.deadline(start, 88).unwrap();
        assert!(first > start && last > first);
        assert!(last.duration_since(start) <= Duration::from_millis(24));
    }

    #[test]
    fn mobile_video_ceiling_drops_as_resolution_drops_at_same_fps() {
        assert!(remote_video_ceiling(1280, 720, 60) < 4_000);
        assert!(remote_video_ceiling(818, 460, 60) < 1_600);
        assert!(remote_video_ceiling(818, 460, 60) < remote_video_ceiling(1280, 720, 60));
        assert!(ReplyTarget::Udp("100.64.0.42:5000".parse().unwrap()).is_remote_video());
        assert!(!ReplyTarget::Udp("192.168.0.42:5000".parse().unwrap()).is_remote_video());
    }
}
