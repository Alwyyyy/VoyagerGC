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
use voyager_protocol::audio_codec::decode_stereo_ima_adpcm;
use voyager_protocol::device::DeviceProfile;
use voyager_protocol::library::LaunchMode;
use voyager_protocol::media::{FrameReassembler, VideoCodecFormat};
use voyager_protocol::packet::{GamepadState, Packet};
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
    StartStream {
        phone: bool,
        width: u16,
        height: u16,
        fps: u8,
        codec: VideoCodecFormat,
    },
    StopStream,
    Gamepad(GamepadState),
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
        requested_fps.clamp(30, 120) as u32,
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
            let Ok(shared_key) = ticket.session_key_bytes() else {
                notify_error(&jvm, &cb_ref, "Invalid session key in pairing ticket");
                return;
            };
            let bind_addr: std::net::SocketAddr = "0.0.0.0:0".parse().unwrap();
            let Ok(endpoint) = EncryptedUdpEndpoint::bind(bind_addr, shared_key, PeerRole::Client).await else {
                notify_error(&jvm, &cb_ref, "Failed to bind Android UDP socket");
                return;
            };
            let endpoint = Arc::new(endpoint);

            let lan_addr = match discover_lan_host(
                &ticket.host_public_key_b64,
                Duration::from_millis(450),
            )
            .await
            {
                Some(a) => Some(a),
                None => format!("{}:{}", ticket.lan_hint, ticket.udp_port).parse().ok(),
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
                requested_fps: requested_fps.clamp(30, 120) as u32,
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
                let fresh_lan = discover_lan_host(
                    &ticket.host_public_key_b64,
                    Duration::from_millis(350),
                )
                .await
                .or(lan_addr);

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

            let mut reassembler = FrameReassembler::new();
            let mut recv_buffer = Box::new([0u8; MAX_UDP_DATAGRAM]);
            let mut last_frame = None::<u32>;
            let mut awaiting_keyframe = true;
            let mut last_keyframe_request = None::<tokio::time::Instant>;
            let mut assembled_frames = 0u32;
            let mut missing_frames = 0u32;
            let mut pad_seq = 0u32;
            let mut telemetry_tick = tokio::time::interval(Duration::from_secs(1));
            let mut fps_counter = 0i32;
            let mut measured_rtt_ms = 4.0f32;
            let mut rtt_jitter_ms = 1.0f32;
            let mut last_rx = tokio::time::Instant::now();
            let mut reconnecting = false;
            let mut pending_stop=false;
            let mut active_stream: Option<(u16, u16, u8, VideoCodecFormat,bool)> = None;

            while run_bg.load(Ordering::SeqCst) {
                let incoming: Option<(Packet, Option<std::net::SocketAddr>)> = tokio::select! {
                    _ = telemetry_tick.tick() => {
                        if pending_stop {
                            send_active_packet(&endpoint,udp_peer,relay_conn.as_ref(),&Packet::StopStream).await;
                        }
                        let idle = last_rx.elapsed();
                        if idle >= Duration::from_secs(4) {
                            if !reconnecting {
                                reconnecting = true;
                                notify_string(&jvm, &cb_ref, "onStatusNote", "Reconnecting (LAN + WAN + Relay)...");
                            }
                            let refreshed_lan = discover_lan_host(
                                &ticket.host_public_key_b64,
                                Duration::from_millis(250),
                            )
                            .await
                            .or(lan_addr);
                            send_race_hello(&endpoint, &hello, refreshed_lan, tailscale_addr, wan_addr).await;
                            if let Some(ref conn) = relay_conn {
                                let _ = conn.send_packet(&hello).await;
                            }
                        } else {
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::Ping {
                                client_time_us: now_micros(),
                            }).await;
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::TelemetryFeedback(NetworkTelemetry {
                                rtt_ms: measured_rtt_ms,
                                jitter_ms: rtt_jitter_ms,
                                packet_loss_pct: 100.0 * missing_frames as f32 / (missing_frames.saturating_add(assembled_frames)).max(1) as f32,
                                decode_ms: 0.0,
                                client_queue_frames: 0,
                            })).await;
                        }
                        notify_fps(&jvm, &cb_ref, fps_counter);
                        notify_rtt(&jvm, &cb_ref, measured_rtt_ms.round() as i32);
                        fps_counter = 0;
                        assembled_frames = 0;
                        missing_frames = 0;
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
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::AddManualGame {
                                    title,
                                    executable_path: exe_path,
                                    cover_path: None,
                                }).await;
                            }
                            Some(ClientCommand::StartStream { phone, width, height, fps, codec }) => {
                                pending_stop=false;
                                active_stream = Some((width, height, fps, codec, phone));
                                reassembler = FrameReassembler::new();
                                last_frame = None;
                                awaiting_keyframe = true;
                                last_keyframe_request = None;
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &stream_request(width,height,fps,codec,phone)).await;
                            }
                            Some(ClientCommand::StopStream) => {
                                pending_stop=true;
                                active_stream = None;
                                send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::StopStream).await;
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
                            let path_str = if let Some(from) = from_udp {
                                if Some(from) == tailscale_addr {
                                    "Tailscale VPN"
                                } else if Some(from) == wan_addr && Some(from) != lan_addr {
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
                                if let Some((width, height, fps, codec,phone)) = active_stream {
                                    reassembler = FrameReassembler::new();
                                last_frame = None;
                                awaiting_keyframe = true;
                                last_keyframe_request = None;
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &stream_request(width,height,fps,codec,phone)).await;
                                }
                            }
                        }
                        Packet::Pong { client_time_us, .. } => {
                            let now = now_micros();
                            if now >= client_time_us {
                                let sample_ms = ((now - client_time_us) as f32 / 1000.0).clamp(0.2, 500.0);
                                let diff = (sample_ms - measured_rtt_ms).abs();
                                rtt_jitter_ms = rtt_jitter_ms * 0.75 + diff * 0.25;
                                measured_rtt_ms = measured_rtt_ms * 0.7 + sample_ms * 0.3;
                            }
                        }
                        Packet::Artwork {id,jpeg} => {
                            notify_string(&jvm,&cb_ref,"onArtworkJson",&serde_json::json!({"id":id,"jpeg":jpeg}).to_string());
                        }
                        Packet::LibraryResponse { games } => {
                            send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestArtwork).await;
                            if let Ok(json) = serde_json::to_string(&games) {
                                notify_string(&jvm, &cb_ref, "onLibraryJson", &json);
                            }
                        }
                        Packet::SessionStateUpdate(state) => {
                            if matches!(state,voyager_protocol::packet::SessionState::Library|voyager_protocol::packet::SessionState::Stopped){pending_stop=false;}
                            if let Ok(json) = serde_json::to_string(&state) {
                                notify_string(&jvm, &cb_ref, "onSessionStateJson", &json);
                            }
                        }
                        Packet::VideoShard(shard) if active_stream.is_some() => {
                            if let Some(frame) = reassembler.push_shard(shard) {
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
                                    && last_keyframe_request.is_none_or(|last| last.elapsed() >= Duration::from_millis(100))
                                {
                                    last_keyframe_request = Some(tokio::time::Instant::now());
                                    send_active_packet(&endpoint, udp_peer, relay_conn.as_ref(), &Packet::RequestKeyframe).await;
                                }
                            }
                        }
                        Packet::AudioFrame(audio) => {
                            let pcm = decode_stereo_ima_adpcm(&audio.payload);
                            if !pcm.is_empty() {
                                notify_audio_pcm(&jvm, &cb_ref, &pcm, audio.sample_rate_hz as i32);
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
pub extern "system" fn Java_dev_alwyyyy_voyagergc_VoyagerBridge_nativeStartStream(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle_ptr: jlong,
    width: jint,
    height: jint,
    fps: jint,
    prefer_h264: jboolean,
    phone: jboolean,
) {
    if handle_ptr == 0 {
        return;
    }
    let handle = unsafe { &*(handle_ptr as *const SessionHandle) };
    let codec = if prefer_h264 != 0 {
        VideoCodecFormat::H264AnnexB
    } else {
        VideoCodecFormat::JpegBaseline
    };
    let _ = handle.tx.send(ClientCommand::StartStream {
        phone: phone != 0,
        width: width.clamp(320, 3840) as u16,
        height: height.clamp(180, 2160) as u16,
        fps: fps.clamp(15, 120) as u8,
        codec,
    });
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

fn notify_audio_pcm(jvm: &jni::JavaVM, cb: &GlobalRef, pcm: &[i16], sample_rate: i32) {
    if let Ok(mut env) = jvm.attach_current_thread() {
        if let Ok(arr) = env.new_short_array(pcm.len() as i32) {
            if env.set_short_array_region(&arr, 0, pcm).is_ok() {
                let _ = env.call_method(
                    cb.as_obj(),
                    "onAudioPcm",
                    "([SI)V",
                    &[JValue::Object(&arr), JValue::Int(sample_rate)],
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

fn stream_request(
    width: u16,
    height: u16,
    fps: u8,
    codec: VideoCodecFormat,
    phone: bool,
) -> Packet {
    if phone {
        Packet::PhoneStream {
            width,
            height,
            fps,
            codec,
        }
    } else {
        Packet::StartStream {
            width,
            height,
            fps,
            codec,
            max_frames: 0,
        }
    }
}
