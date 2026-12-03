#![cfg(target_os = "android")]

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use uuid::Uuid;
use voyager_protocol::abr::NetworkTelemetry;
use voyager_protocol::audio_codec::decode_ima_adpcm;
use voyager_protocol::device::DeviceProfile;
use voyager_protocol::library::LaunchMode;
use voyager_protocol::media::{FrameReassembler, VideoCodecFormat};
use voyager_protocol::packet::{GamepadState, KeyboardEvent, MouseState, Packet};
use voyager_protocol::pairing::PairingTicket;
use voyager_transport::crypto::{PeerRole, SessionCipher};
use voyager_transport::lan_beacon::discover_lan_host;
use voyager_transport::relay::ClientRelayConn;
use voyager_transport::session::{EncryptedUdpEndpoint, MAX_UDP_DATAGRAM};
use voyager_transport::wan::ConnectionPath;

enum ClientCommand {
    LaunchGame {
        display: Option<(u16, u16)>,
        game_id: Uuid,
        mode: LaunchMode,
    },
    AddManualGame {
        title: String,
        exe_path: String,
    },
    InstallSteamGame {
        app_id: String,
    },
    StartStream(StreamRequest),
    StopStream,
    Gamepad(GamepadState),
    Mouse(MouseState),
    Keyboard(KeyboardEvent),
    Stop,
}

struct SessionHandle {
    tx: mpsc::UnboundedSender<ClientCommand>,
    running: Arc<AtomicBool>,
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeNegotiateProfile<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    profile_json: JString<'a>,
    requested_height: jint,
    requested_fps: jint,
) -> jstring {
    let Ok(input) = env.get_string(&profile_json) else {
        return std::ptr::null_mut();
    };
    let Ok(profile) = serde_json::from_str::<DeviceProfile>(&input.to_string_lossy()) else {
        return std::ptr::null_mut();
    };
    let target = profile.negotiate_stream_target(
        requested_height.max(360) as u32,
        requested_fps.clamp(15, 240) as u32,
    );
    let Ok(out) = serde_json::to_string(&target) else {
        return std::ptr::null_mut();
    };
    env.new_string(out)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeStartSession<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    ticket_uri: JString<'a>,
    client_name: JString<'a>,
    profile_json: JString<'a>,
    requested_height: jint,
    requested_fps: jint,
    callback: JObject<'a>,
) -> jlong {
    let Ok(uri_str) = env
        .get_string(&ticket_uri)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(name_str) = env
        .get_string(&client_name)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(prof_str) = env
        .get_string(&profile_json)
        .map(|s| s.to_string_lossy().into_owned())
    else {
        return 0;
    };
    let Ok(ticket) = PairingTicket::decode_uri(&uri_str) else {
        return 0;
    };
    let Ok(shared_key) = ticket.session_key_bytes() else {
        return 0;
    };
    let Ok(profile) = serde_json::from_str::<DeviceProfile>(&prof_str) else {
        return 0;
    };
    let Ok(jvm) = env.get_java_vm() else {
        return 0;
    };
    let Ok(cb_ref) = env.new_global_ref(callback) else {
        return 0;
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<ClientCommand>();
    let running = Arc::new(AtomicBool::new(true));
    let run_bg = Arc::clone(&running);

    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };

        rt.block_on(async move {
            let bind_addr: std::net::SocketAddr = "0.0.0.0:0".parse().unwrap();
            let Ok(endpoint) = EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Client).await else {
                notify_error(&jvm, &cb_ref, "Failed to bind Android UDP socket");
                return;
            };
            let endpoint = Arc::new(endpoint);

            let lan_hint = format!("{}:{}", ticket.lan_hint, ticket.udp_port).parse().ok();
            let (lan_tx, lan_rx) = tokio::sync::watch::channel(lan_hint);
            let discovery_key = ticket.host_public_key_b64.clone();
            tokio::spawn(async move {
                while !lan_tx.is_closed() {
                    // The host advertises every two seconds. A full interval avoids
                    // repeatedly missing the beacon after a DHCP address change.
                    if let Some(addr) = discover_lan_host(&discovery_key, Duration::from_millis(2300)).await {
                        lan_tx.send_if_modified(|known| {
                            if *known == Some(addr) {
                                false
                            } else {
                                *known = Some(addr);
                                true
                            }
                        });
                    }
                    // Also backs off when another session briefly owns the discovery socket.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
            let mut saved_lan = lan_hint;
            let remember_lan = |addr: std::net::SocketAddr| {
                let mut refreshed = ticket.clone();
                refreshed.lan_hint = addr.ip().to_string();
                refreshed.udp_port = addr.port();
                if let Ok(uri) = refreshed.encode_uri() {
                    notify_string(&jvm, &cb_ref, "onPairingTicketRefreshed", &uri);
                }
            };
            let wan_addr: Option<std::net::SocketAddr> = ticket
                .wan_endpoint
                .as_deref()
                .and_then(|s| s.parse().ok());
            let tailscale_addr: Option<std::net::SocketAddr> = ticket
                .tailscale_ip
                .as_deref()
                .and_then(|ip| format!("{ip}:{}", ticket.udp_port).parse().ok());

            let hello = Packet::HandshakeHello {
                client_name: name_str,
                device: profile,
                requested_max_height: requested_height.max(360) as u32,
                requested_fps: requested_fps.clamp(15, 240) as u32,
            };

            async fn send_race_hello(
                endpoint: &EncryptedUdpEndpoint,
                hello: &Packet,
                lan_addr: Option<std::net::SocketAddr>,
                tailscale_addr: Option<std::net::SocketAddr>,
                wan_addr: Option<std::net::SocketAddr>,
            ) {
                if let Some(a) = lan_addr {
                    let _ = endpoint.send_packet(hello, a).await;
                }
                if let Some(a) = tailscale_addr {
                    let _ = endpoint.send_packet(hello, a).await;
                }
                if let Some(a) = wan_addr {
                    let _ = endpoint.send_nat_punch(a, 0x5647_4333).await;
                    let _ = endpoint.send_packet(hello, a).await;
                }
            }

            async fn send_active_packet(
                endpoint: &EncryptedUdpEndpoint,
                udp_peer: Option<std::net::SocketAddr>,
                relay_conn: Option<&ClientRelayConn>,
                pkt: &Packet,
            ) {
                if let Some(peer) = udp_peer {
                    let _ = endpoint.send_packet(pkt, peer).await;
                } else if let Some(relay) = relay_conn {
                    let _ = relay.send_packet(pkt).await;
                }
            }

            let mut host_addr = None;
            let mut relay_conn: Option<ClientRelayConn> = None;

            // Persistent auto-connect loop: races LAN beacon + LAN hint + WAN STUN first,
            // then falls back to Cloud Relay (WSS) when configured in the PairingTicket.
            while run_bg.load(Ordering::SeqCst) && host_addr.is_none() && relay_conn.is_none() {
                let fresh_lan = *lan_rx.borrow();

                send_race_hello(&endpoint, &hello, fresh_lan, tailscale_addr, wan_addr).await;

                let attempt_deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
                while run_bg.load(Ordering::SeqCst) {
                    let Some(rem) = attempt_deadline.checked_duration_since(tokio::time::Instant::now()) else {
                        break;
                    };
                    tokio::select! {
                        cmd = rx.recv() => {
                            if matches!(cmd, Some(ClientCommand::Stop) | None) {
                                return;
                            }
                        }
                        res = tokio::time::timeout(rem, endpoint.recv_packet()) => {
                            match res {
                                Ok(Ok((Packet::HandshakeAck { host_name, negotiated, encoder_backend }, peer))) => {
                                    host_addr = Some(peer);
                                    if Some(peer) == *lan_rx.borrow() && Some(peer) != saved_lan {
                                        saved_lan = Some(peer);
                                        remember_lan(peer);
                                    }
                                    let path_label = if Some(peer) == tailscale_addr {
                                        "Tailscale VPN"
                                    } else if Some(peer) == wan_addr && Some(peer) != fresh_lan {
                                        let _ = ConnectionPath::WanP2p;
                                        "WAN P2P"
                                    } else {
                                        let _ = ConnectionPath::LanDirect;
                                        "LAN Direct"
                                    };
                                    notify_connected(
                                        &jvm,
                                        &cb_ref,
                                        &host_name,
                                        &encoder_backend,
                                        path_label,
                                        negotiated.width as i32,
                                        negotiated.height as i32,
                                        negotiated.fps as i32,
                                    );
                                    let _ = endpoint.send_packet(&Packet::LibraryRequest, peer).await;
                                    break;
                                }
                                Ok(Ok((Packet::NatPunch { .. }, _))) => continue,
                                _ => break,
                            }
                        }
                    }
                }

                if host_addr.is_none() && run_bg.load(Ordering::SeqCst) {
                    if let Some(ref relay_url) = ticket.relay_url {
                        notify_string(&jvm, &cb_ref, "onStatusNote", "Connecting via Cloud Relay + P2P punch...");
                        let client_wan_hint = endpoint
                            .discover_wan_endpoint(Duration::from_millis(900))
                            .await
                            .map(|w| w.mapped_addr.to_string());
                        let relay_cipher = Arc::new(SessionCipher::new(shared_key, PeerRole::Client));
                        if let Ok(mut conn) = ClientRelayConn::connect(
                            relay_url,
                            &ticket.host_public_key_b64,
                            client_wan_hint,
                            relay_cipher,
                        )
                        .await
                        {
                            // Fire simultaneous UDP NAT punch + HandshakeHello toward PC WAN
                            // so if hole-punching succeeds, the session upgrades to Direct UDP.
                            if let Some(w) = wan_addr {
                                let ep_p = Arc::clone(&endpoint);
                                let hello_p = hello.clone();
                                tokio::spawn(async move {
                                    for i in 0..4u64 {
                                        let _ = ep_p.send_nat_punch(w, 0x564F_5947 + i).await;
                                        let _ = ep_p.send_packet(&hello_p, w).await;
                                        tokio::time::sleep(Duration::from_millis(120)).await;
                                    }
                                });
                            }
                            if conn.send_packet(&hello).await.is_ok() {
                                let relay_deadline =
                                    tokio::time::Instant::now() + Duration::from_secs(5);
                                while run_bg.load(Ordering::SeqCst) {
                                    let Some(rem) =
                                        relay_deadline.checked_duration_since(tokio::time::Instant::now())
                                    else {
                                        break;
                                    };
                                    tokio::select! {
                                        cmd = rx.recv() => {
                                            if matches!(cmd, Some(ClientCommand::Stop) | None) {
                                                return;
                                            }
                                        }
                                        pkt_opt = tokio::time::timeout(rem, conn.rx.recv()) => {
                                            if let Ok(Some(Packet::HandshakeAck {
                                                host_name,
                                                negotiated,
                                                encoder_backend,
                                            })) = pkt_opt
                                            {
                                                notify_connected(
                                                    &jvm,
                                                    &cb_ref,
                                                    &host_name,
                                                    &encoder_backend,
                                                    "Cloud Relay",
                                                    negotiated.width as i32,
                                                    negotiated.height as i32,
                                                    negotiated.fps as i32,
                                                );
                                                let _ = conn.send_packet(&Packet::LibraryRequest).await;
                                                relay_conn = Some(conn);
                                                break;
                                            } else {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if host_addr.is_none() && relay_conn.is_none() && run_bg.load(Ordering::SeqCst) {
                    notify_string(&jvm, &cb_ref, "onStatusNote", "Searching for PC (LAN + WAN + Relay)...");
                }
            }

            if host_addr.is_none() && relay_conn.is_none() {
                return;
            }
            let mut udp_peer = host_addr;

            let mut library = voyager_protocol::library::LibraryAssembler::default();
            let mut library_retry = Some((tokio::time::Instant::now(), 0u8));
            let mut reassembler = FrameReassembler::new();
            let mut recv_buffer = Box::new([0u8; MAX_UDP_DATAGRAM]);
            let mut last_frame = None::<u32>;
            let mut awaiting_keyframe = true;
            let mut last_keyframe_request = None::<tokio::time::Instant>;
            let mut assembled_frames = 0u32;
            let mut missing_frames = 0u32;
            let mut fec_recoveries = 0u64;
            let mut shard_stats = VideoShardStats::default();
            let mut last_stats_tick = tokio::time::Instant::now();
            let mut previous_rtt_sample_ms: Option<f32> = None;
            let mut pad_seq = 0u32;
            let mut mouse_seq = 0u32;
            let mut key_seq = 0u32;
            let mut telemetry_tick = tokio::time::interval(Duration::from_secs(1));
            telemetry_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut fps_counter = 0i32;
            let mut measured_rtt_ms = 4.0f32;
            let mut rtt_jitter_ms = 1.0f32;
            let mut last_rx = tokio::time::Instant::now();
            let mut last_video = tokio::time::Instant::now();
            let mut recovery_attempts = 0u32;
            let mut last_rendered = 0i64;
            let mut stats_rendered = 0i64;
            let mut slow_ticks = 0u8;
            let mut stream_changed = tokio::time::Instant::now();
            let mut video_tick = tokio::time::interval(Duration::from_millis(250));
            video_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut reconnecting = false;
            let mut pending_stop=false;
            let mut active_stream: Option<StreamRequest> = None;

            loop {
                if !run_bg.load(Ordering::SeqCst) {
                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::StopSession).await;
                    break;
                }
                let incoming: Option<(Packet, Option<std::net::SocketAddr>)> = tokio::select! {
                    _ = telemetry_tick.tick() => {
                        let elapsed = last_stats_tick.elapsed().as_secs_f64().max(0.001);
                        last_stats_tick = tokio::time::Instant::now();
                        let frame_loss_pct = 100.0 * missing_frames as f32 /
                            missing_frames.saturating_add(assembled_frames).max(1) as f32;
                        let packet_loss_pct = shard_stats.sample_loss();
                        if let Some(request) = active_stream {
                            let rendered_fps = (last_rendered - stats_rendered).max(0) as f64 / elapsed;
                            stats_rendered = last_rendered;
                            if request.manual_bitrate_kbps.is_none() && !request.phone
                                && request.codec != VideoCodecFormat::JpegBaseline
                                && request.width >= 960 && request.height >= 540
                                && stream_changed.elapsed() >= Duration::from_secs(3)
                                && rendered_fps > 0.0 && rendered_fps < f64::from(request.fps) * 0.75
                            {
                                slow_ticks = slow_ticks.saturating_add(1);
                            } else {
                                slow_ticks = 0;
                            }
                            let json = serde_json::json!({
                                "rtt_ms": measured_rtt_ms,
                                "rtt_jitter_ms": rtt_jitter_ms,
                                "packet_loss_pct": packet_loss_pct,
                                "frame_loss_pct": frame_loss_pct,
                                "fec_recoveries_per_second": fec_recoveries as f64 / elapsed,
                                "accepted_fps": f64::from(fps_counter) / elapsed,
                            });
                            notify_string(&jvm, &cb_ref, "onStreamStatsJson", &json.to_string());
                        }
                        if pending_stop {
                            send_active_packet(&endpoint,udp_peer,relay_conn.as_ref(),&Packet::StopStream).await;
                        }
                        if let Some((since, attempts)) = library_retry {
                            if since.elapsed() >= Duration::from_secs(2) {
                                library_retry = (attempts < 2).then(|| (tokio::time::Instant::now(), attempts + 1));
                                if attempts < 2 {
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::LibraryRequest).await;
                                }
                            }
                        }
                        let idle = last_rx.elapsed();
                        if idle >= Duration::from_secs(4) {
                            if !reconnecting {
                                reconnecting = true;
                                notify_string(&jvm, &cb_ref, "onStatusNote", "Reconnecting (LAN + WAN + Relay)...");
                            }
                            let refreshed_lan = *lan_rx.borrow();
                            if let Some(peer) = udp_peer {
                                if ![refreshed_lan, tailscale_addr, wan_addr].contains(&Some(peer)) {
                                    let _ = endpoint.send_packet(&hello, peer).await;
                                }
                            }
                            send_race_hello(&endpoint, &hello, refreshed_lan, tailscale_addr, wan_addr).await;
                            if let Some(ref conn) = relay_conn {
                                let _ = conn.send_packet(&hello).await;
                            }
                        } else {
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::Ping {
                                client_time_us: now_micros(),
                            }).await;
                            let (decode_ms, client_queue_frames) = decoder_telemetry(&jvm, &cb_ref);
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::TelemetryFeedback(NetworkTelemetry {
                                rtt_ms: measured_rtt_ms,
                                jitter_ms: rtt_jitter_ms,
                                packet_loss_pct: frame_loss_pct.max(packet_loss_pct),
                                decode_ms,
                                client_queue_frames,
                            })).await;
                        }
                        notify_fps(&jvm, &cb_ref, fps_counter);
                        notify_rtt(&jvm, &cb_ref, measured_rtt_ms.round() as i32);
                        fps_counter = 0;
                        assembled_frames = 0;
                        missing_frames = 0;
                        fec_recoveries = 0;
                        None
                    }
                    _ = video_tick.tick() => {
                        if let Some(mut request) = active_stream {
                            if !reconnecting {
                                let rendered = decoder_rendered_frames(&jvm, &cb_ref);
                                if rendered != last_rendered {
                                    if rendered > last_rendered {
                                        last_video = tokio::time::Instant::now();
                                        if recovery_attempts > 0 {
                                            recovery_attempts = 0;
                                            notify_string(&jvm, &cb_ref, "onStatusNote", "");
                                        }
                                    }
                                    last_rendered = rendered;
                                }
                                let stalled = last_video.elapsed();
                                if stalled >= Duration::from_millis(900)
                                    && request.codec != VideoCodecFormat::JpegBaseline
                                    && last_keyframe_request.is_none_or(|last| last.elapsed() >= Duration::from_millis(500))
                                {
                                    last_keyframe_request = Some(tokio::time::Instant::now());
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestKeyframe).await;
                                }
                                let step_down = slow_ticks >= 3 && stalled < Duration::from_millis(900);
                                if step_down || stalled >= Duration::from_millis(2500) {
                                    if step_down {
                                        request.width = (request.width * 4 / 5) & !1;
                                        request.height = (request.height * 4 / 5) & !1;
                                    } else {
                                        recovery_attempts += 1;
                                    }
                                    slow_ticks = 0;
                                    stream_changed = tokio::time::Instant::now();
                                    if recovery_attempts == 1 && request.codec == VideoCodecFormat::HevcAnnexB {
                                        request.codec = VideoCodecFormat::H264AnnexB;
                                    }
                                    if recovery_attempts >= 2 || request.codec == VideoCodecFormat::JpegBaseline {
                                        let scale = (854.0 / f64::from(request.width))
                                            .min(480.0 / f64::from(request.height)).min(1.0);
                                        request.width = ((f64::from(request.width) * scale) as u16).max(320) & !1;
                                        request.height = ((f64::from(request.height) * scale) as u16).max(180) & !1;
                                        request.phone = false;
                                    }
                                    if recovery_attempts >= 3 {
                                        request.codec = VideoCodecFormat::JpegBaseline;
                                        request.fps = request.fps.min(60);
                                    }
                                    request.stream_id = now_micros();
                                    active_stream = Some(request);
                                    reassembler = FrameReassembler::for_stream(request.stream_id);
                                    last_frame = None;
                                    shard_stats = VideoShardStats::default();
                                    awaiting_keyframe = true;
                                    last_video = tokio::time::Instant::now();
                                    notify_video_reset(&jvm, &cb_ref);
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &request.packet()).await;
                                    if !step_down {
                                        notify_string(&jvm, &cb_ref, "onStatusNote", "Recovering video stream…");
                                    }
                                }
                            }
                        }
                        None
                    }
                    cmd = rx.recv() => {
                        match cmd {
                            Some(ClientCommand::LaunchGame { game_id, mode, display }) => {
                                pending_stop=false;
                                let packet=match display {
                                    Some((width,height))=>Packet::LaunchOnDisplay{game_id,mode,width,height},
                                    None=>Packet::LaunchGame{game_id,mode}
                                };
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &packet).await;
                            }
                            Some(ClientCommand::AddManualGame { title, exe_path }) => {
                                library_retry = Some((tokio::time::Instant::now(), 0));
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::AddManualGame {
                                    title,
                                    executable_path: exe_path,
                                    cover_path: None,
                                }).await;
                            }
                            Some(ClientCommand::InstallSteamGame { app_id }) => {
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::InstallSteamGame { app_id }).await;
                            }
                            Some(ClientCommand::StartStream(mut request)) => {
                                request.stream_id = now_micros();
                                last_rendered = decoder_rendered_frames(&jvm, &cb_ref);
                                stats_rendered = last_rendered;
                                slow_ticks = 0;
                                stream_changed = tokio::time::Instant::now();
                                pending_stop=false;
                                active_stream = Some(request);
                                recovery_attempts = 0;
                                assembled_frames = 0;
                                missing_frames = 0;
                                fec_recoveries = 0;
                                fps_counter = 0;
                                last_video = tokio::time::Instant::now();
                                reassembler = FrameReassembler::for_stream(request.stream_id);
                                last_frame = None;
                                    shard_stats = VideoShardStats::default();
                                awaiting_keyframe = true;
                                last_keyframe_request = None;
                                notify_video_reset(&jvm, &cb_ref);
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &request.packet()).await;
                            }
                            Some(ClientCommand::StopStream) => {
                                pending_stop=true;
                                active_stream = None;
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::StopStream).await;
                            }
                            Some(ClientCommand::Mouse(state)) => {
                                if active_stream.is_some() {
                                    mouse_seq = mouse_seq.wrapping_add(1);
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::MouseInput { seq: mouse_seq, state }).await;
                                }
                            }
                            Some(ClientCommand::Keyboard(event)) => {
                                if active_stream.is_some() {
                                    key_seq = key_seq.wrapping_add(1);
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::KeyboardInput { seq: key_seq, event }).await;
                                }
                            }
                            Some(ClientCommand::Gamepad(state)) => {
                                pad_seq = pad_seq.wrapping_add(1);
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::GamepadInput { seq: pad_seq, state }).await;
                            }
                            Some(ClientCommand::Stop) | None => {
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::StopSession).await;
                                break;
                            }
                        }
                        None
                    }
                    recv = endpoint.recv_packet_with_buffer(&mut recv_buffer) => {
                        if let Ok((packet, from)) = recv {
                            Some((packet, Some(from)))
                        } else {
                            None
                        }
                    }
                    relay_pkt = async {
                        match relay_conn.as_mut() {
                            Some(c) => c.rx.recv().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        relay_pkt.map(|p| (p, None))
                    }
                };

                if let Some((packet, from_udp)) = incoming {
                    if from_udp != udp_peer && !(reconnecting && matches!(packet, Packet::HandshakeAck { .. })) {
                        continue;
                    }
                    last_rx = tokio::time::Instant::now();
                    match packet {
                        Packet::HandshakeAck { host_name, negotiated, encoder_backend } => {
                            udp_peer = from_udp;
                            if let Some(peer) = from_udp.filter(|peer| Some(*peer) == *lan_rx.borrow()) {
                                if Some(peer) != saved_lan {
                                    saved_lan = Some(peer);
                                    remember_lan(peer);
                                }
                            }
                            let path_str = if let Some(from) = from_udp {
                                if Some(from) == tailscale_addr {
                                    "Tailscale VPN"
                                } else if Some(from) == wan_addr && Some(from) != *lan_rx.borrow() {
                                    "WAN P2P"
                                } else {
                                    "LAN Direct"
                                }
                            } else {
                                "Cloud Relay"
                            };
                            notify_connected(
                                &jvm,
                                &cb_ref,
                                &host_name,
                                &encoder_backend,
                                path_str,
                                negotiated.width as i32,
                                negotiated.height as i32,
                                negotiated.fps as i32,
                            );
                            if reconnecting {
                                reconnecting = false;
                                notify_string(&jvm, &cb_ref, "onStatusNote", "Reconnected");
                                library_retry = Some((tokio::time::Instant::now(), 0));
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::LibraryRequest).await;
                                if let Some(mut request) = active_stream {
                                    request.stream_id = now_micros();
                                    active_stream = Some(request);
                                    slow_ticks = 0;
                                    stream_changed = tokio::time::Instant::now();
                                    last_video = tokio::time::Instant::now();
                                    reassembler = FrameReassembler::for_stream(request.stream_id);
                                last_frame = None;
                                    shard_stats = VideoShardStats::default();
                                awaiting_keyframe = true;
                                last_keyframe_request = None;
                                    notify_video_reset(&jvm, &cb_ref);
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &request.packet()).await;
                                }
                            }
                        }
                        Packet::Pong { client_time_us, .. } => {
                            let now = now_micros();
                            if now >= client_time_us {
                                let sample_ms = ((now - client_time_us) as f32 / 1000.0).clamp(0.2, 500.0);
                                if let Some(previous) = previous_rtt_sample_ms.replace(sample_ms) {
                                    rtt_jitter_ms = rtt_jitter_ms * 0.75 + (sample_ms - previous).abs() * 0.25;
                                }
                                measured_rtt_ms = measured_rtt_ms * 0.7 + sample_ms * 0.3;
                            }
                        }
                        Packet::Artwork {id,jpeg} => {
                            notify_string(&jvm,&cb_ref,"onArtworkJson",&serde_json::json!({"id":id,"jpeg":jpeg}).to_string());
                        }
                        Packet::LibraryPage(page) => {
                            if let Some(games) = library.push(page) {
                                library_retry = None;
                                if let Ok(json) = serde_json::to_string(&games) {
                                    notify_string(&jvm, &cb_ref, "onLibraryJson", &json);
                                }
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestArtwork).await;
                            }
                        }
                        Packet::LibraryResponse { games } => {
                            library_retry = None;
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestArtwork).await;
                            if let Ok(json) = serde_json::to_string(&games) {
                                notify_string(&jvm, &cb_ref, "onLibraryJson", &json);
                            }
                        }
                        Packet::SessionStateUpdate(state) => {
                            if matches!(state, voyager_protocol::packet::SessionState::Stopped) {
                                active_stream = None;
                                pending_stop = false;
                            } else if matches!(state, voyager_protocol::packet::SessionState::Library) {
                                pending_stop = false;
                            }
                            if let Ok(json) = serde_json::to_string(&state) {
                                notify_string(&jvm, &cb_ref, "onSessionStateJson", &json);
                            }
                        }
                        Packet::VideoShard(shard) if active_stream.is_some_and(|request|
                            shard.stream_id == request.stream_id
                        ) => {
                            shard_stats.observe(shard.frame_id, shard.shard_index, shard.data_shards);
                            let mut ready = reassembler.push_shard(shard);
                            while let Some(frame) = ready {
                                fec_recoveries += frame.recovered_via_fec as u64;
                                let skipped = last_frame.map_or(0, |last| frame.frame_id.saturating_sub(last).saturating_sub(1));
                                last_frame = Some(frame.frame_id);
                                assembled_frames += 1;
                                missing_frames = missing_frames.saturating_add(skipped);

                                let codec_id = match frame.codec {
                                    VideoCodecFormat::H264AnnexB => 1,
                                    VideoCodecFormat::HevcAnnexB => 2,
                                    VideoCodecFormat::JpegBaseline => 0,
                                };
                                if codec_id != 0 && skipped != 0 {
                                    awaiting_keyframe = true;
                                }
                                if codec_id == 0 || frame.is_keyframe || !awaiting_keyframe {
                                    let accepted = notify_video_frame(
                                        &jvm, &cb_ref, &frame.data,
                                        i32::from(frame.width), i32::from(frame.height),
                                        codec_id, frame.is_keyframe,
                                    );
                                    if accepted {
                                        fps_counter += 1;
                                    }
                                    awaiting_keyframe = codec_id == 0 || !accepted;
                                }
                                if codec_id != 0 && awaiting_keyframe
                                    && last_keyframe_request.is_none_or(|last| last.elapsed() >= Duration::from_millis(450))
                                {
                                    last_keyframe_request = Some(tokio::time::Instant::now());
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestKeyframe).await;
                                }
                                ready = reassembler.pop_ready();
                            }
                        }
                        Packet::AudioFrame(audio) if active_stream.is_some_and(|request| audio.stream_id == request.stream_id) => {
                            let pcm = decode_ima_adpcm(&audio.payload, audio.channels);
                            if active_stream.is_some() && !pcm.is_empty() {
                                notify_audio_pcm(&jvm, &cb_ref, &pcm, audio.sample_rate_hz as i32, audio.channels);
                            }
                        }
                        Packet::GamepadRumble { low_freq, high_freq } if active_stream.is_some() => {
                            if let Ok(mut env) = jvm.attach_current_thread() {
                                let _ = env.call_method(
                                    cb_ref.as_obj(),
                                    "onGamepadRumble",
                                    "(II)V",
                                    &[JValue::Int(i32::from(low_freq)), JValue::Int(i32::from(high_freq))],
                                );
                            }
                        }
                        Packet::CursorHint { is_text_input } if active_stream.is_some() => {
                            if let Ok(mut env) = jvm.attach_current_thread() {
                                let _ = env.call_method(
                                    cb_ref.as_obj(),
                                    "onCursorTextHint",
                                    "(Z)V",
                                    &[JValue::Bool(if is_text_input { 1 } else { 0 })],
                                );
                            }
                        }
                        Packet::AbrUpdate(dec) => {
                            notify_abr(&jvm, &cb_ref, dec.target_bitrate_kbps as i32, i32::from(dec.fec_percentage));
                        }
                        _ => {}
                    }
                }
            }
        });
    });

    let handle = Box::new(SessionHandle { tx, running });
    Box::into_raw(handle) as jlong
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeLaunchGame<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    handle_ptr: jlong,
    game_id_str: JString<'a>,
    mode_code: jint,
    width: jint,
    height: jint,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    if let Ok(s) = env.get_string(&game_id_str) {
        if let Ok(game_id) = Uuid::parse_str(&s.to_string_lossy()) {
            let mode = match mode_code {
                1 => LaunchMode::GhostBackground,
                2 => LaunchMode::Desktop,
                _ => LaunchMode::PrivateMonitorOff,
            };
            let display = (width > 0 && height > 0).then(|| {
                (
                    width.clamp(320, 3840) as u16,
                    height.clamp(180, 2160) as u16,
                )
            });
            let _ = handle.tx.send(ClientCommand::LaunchGame {
                game_id,
                mode,
                display,
            });
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeAddManualGame<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    handle_ptr: jlong,
    title: JString<'a>,
    exe_path: JString<'a>,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    if let (Ok(t), Ok(p)) = (env.get_string(&title), env.get_string(&exe_path)) {
        let _ = handle.tx.send(ClientCommand::AddManualGame {
            title: t.to_string_lossy().into_owned(),
            exe_path: p.to_string_lossy().into_owned(),
        });
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeInstallSteamGame<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    handle_ptr: jlong,
    app_id: JString<'a>,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    if let Ok(id) = env.get_string(&app_id) {
        let _ = handle.tx.send(ClientCommand::InstallSteamGame {
            app_id: id.to_string_lossy().into_owned(),
        });
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeStartStream(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
    width: jint,
    height: jint,
    fps: jint,
    codec: jint,
    phone: jboolean,
    manual_bitrate_kbps: jint,
    full_range: jboolean,
    hdr: jboolean,
    audio_channels: jint,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let codec = match codec {
        0 => VideoCodecFormat::JpegBaseline,
        2 => VideoCodecFormat::HevcAnnexB,
        _ => VideoCodecFormat::H264AnnexB,
    };
    let _ = handle.tx.send(ClientCommand::StartStream(StreamRequest {
        stream_id: 0,
        phone: phone != 0,
        width: width.clamp(320, 3840) as u16,
        height: height.clamp(180, 2160) as u16,
        fps: fps.clamp(15, 240) as u16,
        codec,
        manual_bitrate_kbps: (manual_bitrate_kbps != 0)
            .then(|| manual_bitrate_kbps.clamp(500, 100_000) as u32),
        full_range: full_range != 0,
        hdr: hdr != 0,
        audio_channels: match audio_channels {
            6 => 6,
            8 => 8,
            _ => 2,
        },
    }));
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeStopStream(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let _ = handle.tx.send(ClientCommand::StopStream);
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeSendGamepad(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
    buttons_mask: jint,
    lt: jint,
    rt: jint,
    lx: jint,
    ly: jint,
    rx: jint,
    ry: jint,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let _ = handle.tx.send(ClientCommand::Gamepad(GamepadState {
        buttons_mask: buttons_mask as u32,
        left_trigger: lt.clamp(0, 255) as u8,
        right_trigger: rt.clamp(0, 255) as u8,
        left_stick_x: lx.clamp(-32768, 32767) as i16,
        left_stick_y: ly.clamp(-32768, 32767) as i16,
        right_stick_x: rx.clamp(-32768, 32767) as i16,
        right_stick_y: ry.clamp(-32768, 32767) as i16,
    }));
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeSendMouse(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
    dx: jint,
    dy: jint,
    abs_x: jint,
    abs_y: jint,
    is_absolute: jboolean,
    buttons: jint,
    wheel_y: jint,
    wheel_x: jint,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let signed = |value: jint| value.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    let normalized = |value: jint| value.clamp(0, u16::MAX.into()) as u16;
    let _ = handle.tx.send(ClientCommand::Mouse(MouseState {
        dx: signed(dx),
        dy: signed(dy),
        abs_x: normalized(abs_x),
        abs_y: normalized(abs_y),
        is_absolute: is_absolute != 0,
        buttons: (buttons & 0x1f) as u8,
        wheel_y: signed(wheel_y),
        wheel_x: signed(wheel_x),
    }));
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeSendKeyboard<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    handle_ptr: jlong,
    text: JString<'a>,
    vk_code: jint,
    modifiers: jint,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let text_str = env
        .get_string(&text)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _ = handle.tx.send(ClientCommand::Keyboard(KeyboardEvent {
        text: text_str,
        vk_code: vk_code.clamp(0, u16::MAX.into()) as u16,
        modifiers: (modifiers & 0x07) as u8,
    }));
}

#[no_mangle]
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeStopSession(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { Box::from_raw(handle_ptr as *mut SessionHandle) };
    handle.running.store(false, Ordering::SeqCst);
    let _ = handle.tx.send(ClientCommand::Stop);
}

#[allow(clippy::too_many_arguments)]
fn notify_connected(
    jvm: &jni::JavaVM,
    cb: &GlobalRef,
    host: &str,
    encoder: &str,
    path: &str,
    w: i32,
    h: i32,
    fps: i32,
) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        if let (Ok(jh), Ok(je), Ok(jp)) = (
            env.new_string(host),
            env.new_string(encoder),
            env.new_string(path),
        ) {
            let _ = env.call_method(
                cb.as_obj(),
                "onConnected",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;III)V",
                &[
                    JValue::Object(&jh),
                    JValue::Object(&je),
                    JValue::Object(&jp),
                    JValue::Int(w),
                    JValue::Int(h),
                    JValue::Int(fps),
                ],
            );
        }
    }
}

fn notify_error(jvm: &jni::JavaVM, cb: &GlobalRef, msg: &str) {
    notify_string(jvm, cb, "onError", msg);
}

fn notify_string(jvm: &jni::JavaVM, cb: &GlobalRef, method: &str, payload: &str) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        if let Ok(js) = env.new_string(payload) {
            let _ = env.call_method(
                cb.as_obj(),
                method,
                "(Ljava/lang/String;)V",
                &[JValue::Object(&js)],
            );
        }
    }
}

fn notify_video_reset(jvm: &jni::JavaVM, cb: &GlobalRef) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        let _ = env.call_method(cb.as_obj(), "onVideoStreamReset", "()V", &[]);
    }
}

fn decoder_rendered_frames(jvm: &jni::JavaVM, cb: &GlobalRef) -> i64 {
    jvm.attach_current_thread()
        .ok()
        .and_then(|mut env| {
            env.call_method(cb.as_obj(), "decoderRenderedFrames", "()J", &[])
                .ok()
        })
        .and_then(|value| value.j().ok())
        .unwrap_or_default()
}

fn decoder_telemetry(jvm: &jni::JavaVM, cb: &GlobalRef) -> (f32, u8) {
    let packed = jvm
        .attach_current_thread()
        .ok()
        .and_then(|mut env| {
            env.call_method(cb.as_obj(), "decoderTelemetry", "()J", &[])
                .ok()
        })
        .and_then(|value| value.j().ok())
        .unwrap_or_default() as u64;
    (
        (packed >> 32) as f32 / 1000.0,
        (packed as u32).min(u8::MAX as u32) as u8,
    )
}

fn notify_video_frame(
    jvm: &jni::JavaVM,
    cb: &GlobalRef,
    bytes: &[u8],
    width: i32,
    height: i32,
    codec_id: i32,
    is_keyframe: bool,
) -> bool {
    if let Ok(mut env) = jvm.attach_current_thread() {
        if let Ok(arr) = env.byte_array_from_slice(bytes) {
            return env
                .call_method(
                    cb.as_obj(),
                    "onVideoFrame",
                    "([BIIIZ)Z",
                    &[
                        JValue::Object(&arr),
                        JValue::Int(width),
                        JValue::Int(height),
                        JValue::Int(codec_id),
                        JValue::Bool(u8::from(is_keyframe)),
                    ],
                )
                .and_then(|value| value.z())
                .unwrap_or(false);
        }
    }
    false
}

/// Estimates data-shard loss in frames with at least one observed data shard.
/// Entirely missing frames are reported separately by the frame sequence gaps.
#[derive(Default)]
struct VideoShardStats {
    pending: std::collections::BTreeMap<u32, ShardSample>,
    retired: Option<u32>,
    received: u64,
    expected: u64,
}

struct ShardSample {
    first_seen: tokio::time::Instant,
    seen: Vec<bool>,
    received: u16,
}

impl VideoShardStats {
    fn observe(&mut self, frame: u32, index: u16, count: u16) {
        if index >= count || self.retired.is_some_and(|last| frame <= last) {
            return;
        }
        let sample = self.pending.entry(frame).or_insert_with(|| ShardSample {
            first_seen: tokio::time::Instant::now(),
            seen: vec![false; usize::from(count)],
            received: 0,
        });
        if sample.seen.len() == usize::from(count) && !sample.seen[usize::from(index)] {
            sample.seen[usize::from(index)] = true;
            sample.received += 1;
        }
        if self.pending.len() > 64 {
            self.retire_oldest();
        }
    }

    fn retire_oldest(&mut self) {
        if let Some((frame, sample)) = self.pending.pop_first() {
            self.retired = Some(frame);
            self.received += u64::from(sample.received);
            self.expected += sample.seen.len() as u64;
        }
    }

    fn sample_loss(&mut self) -> f32 {
        while self.pending.first_key_value().is_some_and(|(_, sample)| {
            usize::from(sample.received) == sample.seen.len()
                || sample.first_seen.elapsed() >= Duration::from_millis(200)
        }) {
            self.retire_oldest();
        }
        let received = std::mem::take(&mut self.received);
        let expected = std::mem::take(&mut self.expected);
        100.0 * (expected - received) as f32 / expected.max(1) as f32
    }
}

fn notify_audio_pcm(
    jvm: &jni::JavaVM,
    cb: &GlobalRef,
    pcm: &[i16],
    sample_rate: i32,
    channels: u8,
) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        if let Ok(arr) = env.new_short_array(pcm.len() as i32) {
            if env.set_short_array_region(&arr, 0, pcm).is_ok() {
                let _ = env.call_method(
                    cb.as_obj(),
                    "onAudioPcmChannels",
                    "([SII)V",
                    &[
                        JValue::Object(&arr),
                        JValue::Int(sample_rate),
                        JValue::Int(i32::from(channels)),
                    ],
                );
            }
        }
    }
}

fn notify_abr(jvm: &jni::JavaVM, cb: &GlobalRef, bitrate_kbps: i32, fec_pct: i32) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        let _ = env.call_method(
            cb.as_obj(),
            "onAbrUpdate",
            "(II)V",
            &[JValue::Int(bitrate_kbps), JValue::Int(fec_pct)],
        );
    }
}

fn notify_fps(jvm: &jni::JavaVM, cb: &GlobalRef, fps: i32) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        let _ = env.call_method(cb.as_obj(), "onFpsTick", "(I)V", &[JValue::Int(fps)]);
    }
}

fn notify_rtt(jvm: &jni::JavaVM, cb: &GlobalRef, rtt_ms: i32) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        let _ = env.call_method(cb.as_obj(), "onRttMs", "(I)V", &[JValue::Int(rtt_ms)]);
    }
}

#[derive(Clone, Copy)]
struct StreamRequest {
    stream_id: u64,
    width: u16,
    height: u16,
    fps: u16,
    codec: VideoCodecFormat,
    phone: bool,
    manual_bitrate_kbps: Option<u32>,
    full_range: bool,
    hdr: bool,
    audio_channels: u8,
}

impl StreamRequest {
    fn packet(self) -> Packet {
        let Self {
            stream_id,
            width,
            height,
            fps,
            codec,
            phone,
            manual_bitrate_kbps,
            full_range,
            hdr,
            audio_channels,
        } = self;
        if phone {
            Packet::PhoneStream {
                stream_id,
                width,
                height,
                fps,
                codec,
                manual_bitrate_kbps,
                full_range,
                hdr,
                audio_channels: Some(audio_channels),
            }
        } else {
            Packet::StartStream {
                stream_id,
                width,
                height,
                fps,
                codec,
                max_frames: 0,
                manual_bitrate_kbps,
                full_range,
                hdr,
                audio_channels: Some(audio_channels),
            }
        }
    }
}
