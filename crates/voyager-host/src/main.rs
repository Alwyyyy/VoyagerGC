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
use voyager_protocol::media::{packetize_video_frame, VideoCodecFormat, VideoFrameMeta};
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
            let mut owned: Option<launcher::SessionGame> = None;
            let mut phone_display = None;
            let mut manual_stream_bitrate = None;
            let mut owner = String::new();
            let mut mouse = input::MouseBridge::default();
            let mut mouse_peer = None;
            let mut last_seen = std::time::Instant::now();
            let mut watchdog = tokio::time::interval(Duration::from_secs(1));
            loop {
                let (packet, target) = tokio::select! {
                    _ = watchdog.tick() => {
                        if mouse_peer.is_some() && (!state_loop.stream_active.load(Ordering::SeqCst)
                            || last_seen.elapsed() >= Duration::from_secs(4)) {
                            mouse.reset();
                        }
                        if (owned.is_some() || phone_display.is_some()) && last_seen.elapsed() >= Duration::from_secs(180) {
                            drop(owned.take());
                            phone_display.take();
                            state_loop.stream_active.store(false, Ordering::SeqCst);
                            state_loop.active_guard.lock().await.take();
                            state_loop.gamepad.lock().await.disconnect();
                            state_loop.session.lock().await.active_game_title = None;
                        }
                        continue;
                    }
                    recv = ep_loop.recv_packet() => {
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
                let mut launch_display=None;
                let packet = match packet {
                    Packet::LaunchOnDisplay{game_id,mode,width,height}=>{
                        launch_display=Some((width.clamp(320,3840)&!1,height.clamp(180,2160)&!1));
                        Packet::LaunchGame{game_id,mode}
                    }
                    Packet::PhoneStream {width,height,fps,codec,manual_bitrate_kbps,full_range,hdr} => {
                        owner = peer_label.clone();
                        last_seen = std::time::Instant::now();
                        let (width,height) = phone_display.get_or_insert_with(display::PhoneDisplay::default)
                            .apply(width.clamp(320,3840)&!1,height.clamp(180,2160)&!1);
                        Packet::StartStream {width,height,fps,codec,max_frames:0,manual_bitrate_kbps,full_range,hdr}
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
                        if let Err(err) = target
                            .send_packet(&ep_loop, &Packet::LibraryResponse { games: list })
                            .await
                        {
                            warn!("Failed to send LibraryResponse: {}", err);
                        }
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
                        if let Err(err) = target
                            .send_packet(&ep_loop, &Packet::LibraryResponse { games: list.clone() })
                            .await
                        {
                            warn!("Failed to send LibraryResponse after AddManualGame: {}", err);
                        }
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
                            if owned.as_ref().is_some_and(|active| active.id==game.id) && owner!=peer_label && last_seen.elapsed()<Duration::from_secs(180) {
                                owner=peer_label.clone();
                                last_seen=std::time::Instant::now();
                                let _=target.send_packet(&ep_loop,&Packet::SessionStateUpdate(SessionState::InGame{game_id:game.id,game_title:game.title,mode})).await;
                                continue;
                            }
                            drop(owned.take());
                            phone_display.take();
                            state_loop.stream_active.store(false, Ordering::SeqCst);
                            state_loop.active_guard.lock().await.take();
                            if let Some((width,height))=launch_display{
                                phone_display.get_or_insert_with(display::PhoneDisplay::default).apply(width,height);
                            }
                            let started = std::time::SystemTime::now();
                            owner = peer_label.clone();
                            last_seen = std::time::Instant::now();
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
                                    format!("Launching '{}' ({:?}) for {}", game.title, mode, peer_label),
                                )
                                .await;

                            let ep_cb = Arc::clone(&ep_loop);
                            let target_cb = target.clone();
                            match launcher::launch_game_with_splash(&game, mode, move |st| {
                                let ep_inner = Arc::clone(&ep_cb);
                                let t_inner = target_cb.clone();
                                async move {
                                    let _ = t_inner
                                        .send_packet(&ep_inner, &Packet::SessionStateUpdate(st))
                                        .await;
                                }
                            })
                            .await
                            {
                                Ok(child) => owned = Some(launcher::SessionGame::new(child, &game, started)),
                                Err(err) => {
                                phone_display.take();
                                state_loop.active_guard.lock().await.take();
                                warn!("Failed to launch '{}': {}", game.title, err);
                                let _ = target
                                    .send_packet(&ep_loop, &Packet::SessionStateUpdate(SessionState::Stopped))
                                    .await;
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
                        width,
                        height,
                        fps,
                        max_frames,
                        codec,
                        manual_bitrate_kbps,
                        full_range,
                        hdr,
                    } => {
                        if mouse_peer.as_ref() != Some(&peer_label) || !state_loop.stream_active.load(Ordering::SeqCst) {
                            mouse.reset();
                        }
                        mouse_peer = Some(peer_label.clone());
                        owner = peer_label.clone();
                        last_seen = std::time::Instant::now();
                        let effective_fps = fps.clamp(15, 240);
                        manual_stream_bitrate = manual_bitrate_kbps.map(|kbps| kbps.clamp(500, 100_000));
                        let manual_bitrate = manual_stream_bitrate;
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
                            target.clone(), video_rx, audio_rx,
                        ));
                        let initial_abr = {
                            let abr = state_loop.abr.lock().await;
                            (abr.current_bitrate_kbps(), abr.current_fec_percentage())
                        };
                        let st_stream = Arc::clone(&state_loop);
                        let audio_state = Arc::clone(&state_loop);
                        std::thread::spawn(move || run_stream_audio(audio_tx, audio_state, gen));

                        std::thread::spawn(move || {
                            run_live_capture_stream_thread(
                                initial_abr, video_tx,
                                st_stream,
                                gen,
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
                    Packet::StopStream => {
                        if owned.is_some() && owner != peer_label { continue; }
                        if mouse_peer.as_ref() == Some(&peer_label) {
                            mouse.reset();
                            mouse_peer = None;
                        }
                        drop(owned.take());
                            phone_display.take();
                        state_loop.active_guard.lock().await.take();
                        state_loop.session.lock().await.active_game_title = None;
                        let _=target.send_packet(&ep_loop,&Packet::SessionStateUpdate(SessionState::Library)).await;
                        info!("StopStream received from {}", peer_label);
                        state_loop.stream_active.store(false, Ordering::SeqCst);
                        state_loop
                            .push_event("INFO", format!("Stream stopped by client {peer_label}"))
                            .await;
                    }
                    Packet::StopSession => {
                        if owned.is_some() && owner != peer_label { continue; }
                        if mouse_peer.as_ref() == Some(&peer_label) {
                            mouse.reset();
                            mouse_peer = None;
                        }
                        phone_display.take();
                        info!("StopSession received from {}", peer_label);
                        state_loop.stream_active.store(false, Ordering::SeqCst);
                        state_loop.gamepad.lock().await.disconnect();
                        if let Some(mut g) = state_loop.active_guard.lock().await.take() {
                            g.restore_now();
                        }
                        *state_loop.session.lock().await = state::LiveSessionSnapshot::default();
                        state_loop
                            .push_event("INFO", format!("Session ended by client {peer_label}"))
                            .await;
                        let _ = target
                            .send_packet(&ep_loop, &Packet::SessionStateUpdate(SessionState::Stopped))
                            .await;
                    }
                    Packet::MouseInput { seq, state } => {
                        if mouse_peer.as_ref() == Some(&peer_label) && state_loop.stream_active.load(Ordering::SeqCst) {
                            mouse.apply(seq, state);
                        }
                    }
                    Packet::GamepadInput { seq, state: gp_state } => {
                        state_loop.gamepad.lock().await.apply_input(seq, gp_state);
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
                        state_loop.idr_requested.store(true, Ordering::SeqCst);
                    }
                    Packet::InstallSteamGame { app_id } => {
                        let ok = scanner::trigger_steam_install(&app_id);
                        info!("Steam install requested from {peer_label} for app_id={app_id} (ok={ok})");
                        state_loop
                            .push_event("INFO", format!("Triggered Steam install for App {app_id}"))
                            .await;
                    }
                    Packet::TelemetryFeedback(sample) => {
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
    mut audio_rx: mpsc::Receiver<Packet>,
) {
    let is_active = || {
        state.stream_active.load(Ordering::SeqCst)
            && state.stream_generation.load(Ordering::SeqCst) == generation
    };
    let mut sent = 0u64;
    loop {
        tokio::select! {
            Some(audio) = audio_rx.recv() => {
                if !is_active() || target.send_packet(&endpoint, &audio).await.is_err() {
                    return;
                }
            }
            frame = video_rx.recv() => {
                let Some(frame) = frame else { return };
                if !is_active() {
                    return;
                }
                let shards = packetize_video_frame(frame.meta, &frame.bytes, frame.fec_pct);
                for shard in shards {
                    if !is_active() || target.send_packet(&endpoint, &Packet::VideoShard(shard)).await.is_err() {
                        return;
                    }
                }
                sent += 1;
                if sent.is_multiple_of(15) {
                    let mut session = state.session.lock().await;
                    if is_active() {
                        session.frames_sent = sent;
                        session.bitrate_kbps = frame.kbps;
                        session.fec_percentage = frame.fec_pct;
                    }
                }
            }
            else => return,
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
) {
    #[cfg(windows)]
    let _timer_guard = HighResTimerGuard::new();
    let Some(mut wasapi) = audio::WasapiLoopbackCapturer::start() else {
        return;
    };
    let mut config = audio::AudioCaptureConfig::low_latency_stereo(LaunchMode::PrivateMonitorOff);
    let desired_channels = state
        .cfg
        .try_lock()
        .map(|c| c.stream_settings.audio_channels)
        .unwrap_or(2);
    config.channels = match desired_channels {
        6 => 6,
        8 => 8,
        _ => 2,
    };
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
        let packet = wasapi.poll_encoded_packet(&mut framer, now_micros(), samples);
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
    let mut last_kbps = 0u32;

    let mut queued_frames = 0u32;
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
                    enc.update_bitrate(kbps * 1000);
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
                if enc.can_submit() {
                    let got_nv12 = if let Some(dx) = dxgi_cap.as_mut() {
                        match dx.capture_nv12(ew as usize, eh as usize, &mut nv12_buf) {
                            Ok(captured) => captured,
                            Err(err) => {
                                warn!("DXGI capture error ({err}), recreating capturer");
                                dxgi_cap = dxgi::DxgiDesktopCapturer::new().ok();
                                false
                            }
                        }
                    } else {
                        let bgra =
                            capture::capture_bgra_pixels(capture_index, ew as u16, eh as u16);
                        dxgi::bgra_to_scaled_nv12(
                            &bgra,
                            ew as usize,
                            eh as usize,
                            ew as usize,
                            eh as usize,
                            &mut nv12_buf,
                        );
                        true
                    };
                    if got_nv12 {
                        let force_idr = idr_req.swap(false, Ordering::SeqCst);
                        enc.submit_nv12(&nv12_buf, encoder_time_us, force_idr)?;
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

        if use_jpeg {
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
