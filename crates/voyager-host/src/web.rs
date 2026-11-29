use crate::config::{self, HostStreamSettings};
use crate::display;
use crate::launcher;
use crate::scanner;
use crate::state::HostRuntimeState;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};
use uuid::Uuid;
use voyager_protocol::library::{GameEntry, GameProfile, GameSource, LaunchMode};

const INDEX_HTML: &str = include_str!("web_ui.html");
const FAVICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");
const MAX_REQUEST_BYTES: usize = 65_536;

#[derive(Serialize)]
struct StatusResponse {
    host_name: String,
    lan_ip: String,
    udp_port: u16,
    web_port: u16,
    wan_summary: String,
    relay_url: Option<String>,
    ticket_uri: String,
    encoder: String,
    drivers: DriversJson,
    displays: DisplaysJson,
    games_count: usize,
    stream_active: bool,
    session: crate::state::LiveSessionSnapshot,
    stream_settings: HostStreamSettings,
}

#[derive(Serialize)]
struct DriversJson {
    vigem_bus_installed: bool,
    sudo_vda_installed: bool,
}

#[derive(Serialize)]
struct DisplaysJson {
    monitor_count: i32,
    virtual_width: i32,
    virtual_height: i32,
}

#[derive(Serialize)]
struct GameItemJson {
    id: String,
    title: String,
    source: GameSource,
    launch_target: String,
    has_cover: bool,
}

#[derive(Serialize)]
struct GamesListResponse {
    games: Vec<GameItemJson>,
}

#[derive(Deserialize)]
struct AddGameRequest {
    title: String,
    exe: String,
    cover: Option<String>,
}

#[derive(Deserialize)]
struct LaunchGameRequest {
    mode: Option<LaunchMode>,
}

#[derive(Deserialize)]
struct UpdateSettingsRequest {
    host_name: String,
    default_fps: u32,
    max_bitrate_kbps: u32,
    default_mode: LaunchMode,
    #[serde(default)]
    relay_url: Option<String>,
}

struct HttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl HttpResponse {
    fn ok_bytes(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type,
            body,
        }
    }

    fn json<T: Serialize>(value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(bytes) => Self::ok_bytes("application/json; charset=utf-8", bytes),
            Err(err) => Self::error(500, &err.to_string()),
        }
    }

    fn error(status: u16, message: &str) -> Self {
        let reason = match status {
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Payload Too Large",
            _ => "Internal Server Error",
        };
        let body = serde_json::json!({ "error": message })
            .to_string()
            .into_bytes();
        Self {
            status,
            reason,
            content_type: "application/json; charset=utf-8",
            body,
        }
    }
}

pub async fn run_web_server(
    listener: TcpListener,
    state: Arc<HostRuntimeState>,
) -> anyhow::Result<()> {
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    info!(
        "Web dashboard listening on http://{}",
        listener.local_addr()?
    );

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let st = Arc::clone(&state);
                        tokio::spawn(async move {
                            if let Err(err) = handle_connection(stream, st).await {
                                warn!("HTTP client error: {}", err);
                            }
                        });
                    }
                    Err(err) => {
                        warn!("HTTP accept error: {}", err);
                    }
                }
            }
        }
    }
    Ok(())
}

async fn handle_connection(
    mut stream: TcpStream,
    state: Arc<HostRuntimeState>,
) -> anyhow::Result<()> {
    let Some(req) = read_http_request(&mut stream).await? else {
        return Ok(());
    };
    let resp = route_request(req, state).await;
    write_http_response(&mut stream, resp).await?;
    Ok(())
}

async fn read_http_request(stream: &mut TcpStream) -> anyhow::Result<Option<HttpRequest>> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let header_end;

    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() > MAX_REQUEST_BYTES {
            return Ok(None);
        }
    }

    let header_str = std::str::from_utf8(&buf[..header_end])?;
    let mut lines = header_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }
    if content_length > MAX_REQUEST_BYTES {
        return Ok(None);
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(chunk.len());
        let n = stream.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Some(HttpRequest { method, path, body }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_http_response(stream: &mut TcpStream, resp: HttpResponse) -> anyhow::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.reason,
        resp.content_type,
        resp.body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&resp.body).await?;
    stream.flush().await?;
    Ok(())
}

fn map_games_json(games: &[GameEntry]) -> GamesListResponse {
    GamesListResponse {
        games: games
            .iter()
            .map(|g| GameItemJson {
                id: g.id.to_string(),
                title: g.title.clone(),
                source: g.source,
                launch_target: g.launch_target.clone(),
                has_cover: g
                    .cover_path
                    .as_deref()
                    .map(|p| Path::new(p).exists())
                    .unwrap_or(false),
            })
            .collect(),
    }
}

async fn route_request(req: HttpRequest, state: Arc<HostRuntimeState>) -> HttpResponse {
    let method = req.method.as_str();
    let path = req.path.as_str();

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            HttpResponse::ok_bytes("text/html; charset=utf-8", INDEX_HTML.as_bytes().to_vec())
        }
        ("GET", "/favicon.png") | ("GET", "/favicon.ico") => {
            HttpResponse::ok_bytes("image/png", FAVICON_PNG.to_vec())
        }
        ("GET", "/api/status") => handle_get_status(&state).await,
        ("GET", "/api/qr.svg") => handle_get_qr(&state).await,
        ("GET", "/api/games") => {
            let list = state.games.lock().await;
            HttpResponse::json(&map_games_json(&list))
        }
        ("POST", "/api/games") => handle_add_game(&state, &req.body).await,
        ("POST", "/api/games/rescan") => handle_rescan_games(&state).await,
        ("POST", "/api/settings") => handle_update_settings(&state, &req.body).await,
        ("POST", "/api/displays/restore") => handle_restore_displays(&state).await,
        ("POST", "/api/displays/rescue") => handle_rescue_windows(&state).await,
        ("POST", "/api/stream/stop") => handle_stop_stream(&state).await,
        ("GET", "/api/events") => {
            let events = state.events.lock().await;
            let list: Vec<_> = events.iter().cloned().collect();
            HttpResponse::json(&serde_json::json!({ "events": list }))
        }
        ("GET", p) if p.starts_with("/api/cover/") => {
            let id_str = &p["/api/cover/".len()..];
            handle_get_cover(&state, id_str).await
        }
        ("POST", p) if p.starts_with("/api/games/") && p.ends_with("/launch") => {
            let inner = &p["/api/games/".len()..p.len() - "/launch".len()];
            handle_launch_game(&state, inner, &req.body).await
        }
        ("DELETE", p) if p.starts_with("/api/games/") => {
            let id_str = &p["/api/games/".len()..];
            handle_delete_game(&state, id_str).await
        }
        _ => HttpResponse::error(404, "Endpoint not found"),
    }
}

async fn handle_get_status(state: &HostRuntimeState) -> HttpResponse {
    let cfg = state.cfg.lock().await.clone();
    let ticket_uri = cfg.pairing_ticket.encode_uri().unwrap_or_default();
    let wan_summary = state.wan_summary.lock().await.clone();
    let games_count = state.games.lock().await.len();
    let session = state.session.lock().await.clone();
    let disp = display::capture_display_snapshot();
    let drivers = if state.persist_config {
        crate::capture::detect_installed_drivers()
    } else {
        state.drivers
    };

    let payload = StatusResponse {
        host_name: cfg.host_name,
        lan_ip: state.lan_ip.clone(),
        udp_port: state.udp_port,
        web_port: state.web_port,
        wan_summary,
        relay_url: cfg.pairing_ticket.relay_url.clone(),
        ticket_uri,
        encoder: state.encoder.as_label().to_string(),
        drivers: DriversJson {
            vigem_bus_installed: drivers.vigem_bus_installed,
            sudo_vda_installed: drivers.sudo_vda_installed,
        },
        displays: DisplaysJson {
            monitor_count: disp.monitor_count,
            virtual_width: disp.virtual_width,
            virtual_height: disp.virtual_height,
        },
        games_count,
        stream_active: state.stream_active.load(Ordering::SeqCst),
        session,
        stream_settings: cfg.stream_settings,
    };
    HttpResponse::json(&payload)
}

async fn handle_get_qr(state: &HostRuntimeState) -> HttpResponse {
    let ticket = state.cfg.lock().await.pairing_ticket.clone();
    match ticket.render_svg_qr() {
        Ok(svg) => HttpResponse::ok_bytes("image/svg+xml; charset=utf-8", svg.into_bytes()),
        Err(err) => HttpResponse::error(500, &err.to_string()),
    }
}

async fn handle_get_cover(state: &HostRuntimeState, id_str: &str) -> HttpResponse {
    let Ok(id) = Uuid::parse_str(id_str) else {
        return HttpResponse::error(400, "Invalid game ID");
    };
    let cover_path = {
        let games = state.games.lock().await;
        games
            .iter()
            .find(|g| g.id == id)
            .and_then(|g| g.cover_path.clone())
    };
    let Some(path_str) = cover_path else {
        return HttpResponse::error(404, "Cover not found");
    };
    match tokio::fs::read(&path_str).await {
        Ok(bytes) => {
            let ct = if path_str.to_ascii_lowercase().ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            HttpResponse::ok_bytes(ct, bytes)
        }
        Err(_) => HttpResponse::error(404, "Cover image unavailable"),
    }
}

async fn handle_add_game(state: &HostRuntimeState, body: &[u8]) -> HttpResponse {
    let req: AddGameRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => return HttpResponse::error(400, &format!("Invalid JSON: {err}")),
    };
    let title = req.title.trim().to_string();
    let exe = req.exe.trim().to_string();
    if title.is_empty() || exe.is_empty() {
        return HttpResponse::error(400, "Game title and executable path are required");
    }
    let cover = req
        .cover
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let working_dir = Path::new(&exe)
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

    {
        let mut cfg = state.cfg.lock().await;
        cfg.custom_games.push(entry.clone());
        if state.persist_config {
            if let Err(err) = config::save_config(&cfg) {
                return HttpResponse::error(500, &format!("Failed to save config: {err}"));
            }
        }
    }

    let resp = {
        let mut games = state.games.lock().await;
        games.push(entry);
        map_games_json(&games)
    };
    state
        .push_event("INFO", format!("Added manual game '{title}' via dashboard"))
        .await;
    HttpResponse::json(&resp)
}

async fn handle_delete_game(state: &HostRuntimeState, id_str: &str) -> HttpResponse {
    let Ok(id) = Uuid::parse_str(id_str) else {
        return HttpResponse::error(400, "Invalid game ID");
    };

    let removed_title = {
        let mut cfg = state.cfg.lock().await;
        let before = cfg.custom_games.len();
        let mut title = None;
        cfg.custom_games.retain(|g| {
            if g.id == id {
                title = Some(g.title.clone());
                false
            } else {
                true
            }
        });
        if cfg.custom_games.len() == before {
            return HttpResponse::error(404, "Manual game not found");
        }
        if state.persist_config {
            if let Err(err) = config::save_config(&cfg) {
                return HttpResponse::error(500, &format!("Failed to save config: {err}"));
            }
        }
        title.unwrap_or_else(|| id.to_string())
    };

    {
        let mut games = state.games.lock().await;
        games.retain(|g| g.id != id);
    }

    state
        .push_event("INFO", format!("Removed manual game '{removed_title}'"))
        .await;
    HttpResponse::json(&serde_json::json!({ "ok": true }))
}

async fn handle_rescan_games(state: &HostRuntimeState) -> HttpResponse {
    let custom = state.cfg.lock().await.custom_games.clone();
    let mut combined = scanner::scan_steam_library();
    combined.extend(custom);
    let count = combined.len();
    let resp = map_games_json(&combined);
    *state.games.lock().await = combined;
    state
        .push_event(
            "INFO",
            format!("Rescanned game library ({count} title(s) ready)"),
        )
        .await;
    HttpResponse::json(&resp)
}

async fn handle_launch_game(
    state: &Arc<HostRuntimeState>,
    id_str: &str,
    body: &[u8],
) -> HttpResponse {
    let Ok(id) = Uuid::parse_str(id_str) else {
        return HttpResponse::error(400, "Invalid game ID");
    };
    let req: LaunchGameRequest =
        serde_json::from_slice(body).unwrap_or(LaunchGameRequest { mode: None });
    let default_mode = state.cfg.lock().await.stream_settings.default_mode;
    let mode = req.mode.unwrap_or(default_mode);

    let game_opt = state
        .games
        .lock()
        .await
        .iter()
        .find(|g| g.id == id)
        .cloned();

    let Some(game) = game_opt else {
        return HttpResponse::error(404, "Game not found");
    };

    let title = game.title.clone();
    *state.active_guard.lock().await = Some(display::DisplayWatchdogGuard::enter(mode));
    state.session.lock().await.active_game_title = Some(title.clone());
    state
        .push_event(
            "INFO",
            format!("Launching '{title}' ({mode:?}) from dashboard"),
        )
        .await;

    let st_bg = Arc::clone(state);
    tokio::spawn(async move {
        if let Err(err) = launcher::launch_game_with_splash(&game, mode, |_st| async {}).await {
            warn!("Dashboard launch failed for '{}': {}", game.title, err);
            st_bg
                .push_event("WARN", format!("Launch failed for '{}': {err}", game.title))
                .await;
        }
    });

    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": format!("Launching '{title}' in {mode:?} mode.")
    }))
}

async fn handle_update_settings(state: &HostRuntimeState, body: &[u8]) -> HttpResponse {
    let req: UpdateSettingsRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => return HttpResponse::error(400, &format!("Invalid settings JSON: {err}")),
    };
    let host_name = req.host_name.trim().to_string();
    if host_name.is_empty() || host_name.len() > 64 {
        return HttpResponse::error(400, "Host name must be between 1 and 64 characters");
    }
    let fps = match req.default_fps {
        0..=35 => 30,
        36..=75 => 60,
        76..=105 => 90,
        _ => 120,
    };
    let max_bitrate = req.max_bitrate_kbps.clamp(2_000, 50_000);
    let relay_url = req
        .relay_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref url) = relay_url {
        if url.contains(char::is_whitespace) {
            return HttpResponse::error(400, "Relay URL must not contain spaces");
        }
    }

    {
        let mut cfg = state.cfg.lock().await;
        cfg.host_name = host_name.clone();
        cfg.pairing_ticket.host_name = host_name.clone();
        cfg.pairing_ticket.relay_url = relay_url.clone();
        cfg.stream_settings = HostStreamSettings {
            default_fps: fps,
            max_bitrate_kbps: max_bitrate,
            default_mode: req.default_mode,
        };
        if state.persist_config {
            if let Err(err) = config::save_config(&cfg) {
                return HttpResponse::error(500, &format!("Failed to save config: {err}"));
            }
        }
    }
    let _ = state.relay_tx.send(relay_url);

    state
        .push_event(
            "INFO",
            format!(
                "Updated host settings (name='{}', {}fps, max {} kbps, mode={:?})",
                host_name, fps, max_bitrate, req.default_mode
            ),
        )
        .await;

    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": "Configuration saved to host-config.json."
    }))
}

async fn handle_restore_displays(state: &HostRuntimeState) -> HttpResponse {
    if let Some(mut guard) = state.active_guard.lock().await.take() {
        guard.restore_now();
    } else {
        let snap = display::capture_display_snapshot();
        display::restore_physical_displays(
            display::DisplaySnapshot {
                monitor_count: snap.monitor_count.max(2),
                ..snap
            },
            LaunchMode::PrivateMonitorOff,
        );
    }
    state
        .push_event("INFO", "Physical display restore triggered from dashboard")
        .await;
    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": "Physical monitors restored and wake signal sent."
    }))
}

async fn handle_rescue_windows(state: &HostRuntimeState) -> HttpResponse {
    let moved = display::rescue_offscreen_windows();
    state
        .push_event("INFO", format!("Rescued {moved} off-screen window(s)"))
        .await;
    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": format!("Checked visible windows ({moved} moved back onto primary screen).")
    }))
}

async fn handle_stop_stream(state: &HostRuntimeState) -> HttpResponse {
    state.stream_active.store(false, Ordering::SeqCst);
    state.gamepad.lock().await.disconnect();
    if let Some(mut guard) = state.active_guard.lock().await.take() {
        guard.restore_now();
    }
    {
        let mut sess = state.session.lock().await;
        sess.active_game_title = None;
    }
    state
        .push_event("INFO", "Active stream stopped from dashboard")
        .await;
    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": "Active stream stopped and displays restored."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{DriverReadiness, HardwareEncoderBackend};
    use crate::config::HostConfig;
    use crate::input::VirtualGamepadBridge;
    use crate::state::LiveSessionSnapshot;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::{watch, Mutex};
    use voyager_protocol::abr::{AbrConfig, AbrController};
    use voyager_protocol::pairing::PairingTicket;

    fn mock_state() -> Arc<HostRuntimeState> {
        let (ticket, _) = PairingTicket::generate("Unit-Test-Host", "127.0.0.1", 48900, None);
        let (tx, _rx) = watch::channel(false);
        let (relay_tx, _relay_rx) = watch::channel(None);
        Arc::new(HostRuntimeState {
            cfg: Mutex::new(HostConfig {
                host_name: "Unit-Test-Host".into(),
                udp_port: 48900,
                pairing_ticket: ticket,
                custom_games: Vec::new(),
                stream_settings: HostStreamSettings::default(),
            }),
            games: Mutex::new(Vec::new()),
            encoder: HardwareEncoderBackend::SoftwareFallback,
            drivers: DriverReadiness {
                vigem_bus_installed: false,
                sudo_vda_installed: false,
            },
            lan_ip: "127.0.0.1".into(),
            udp_port: 48900,
            web_port: 48900,
            wan_summary: Mutex::new("disabled".into()),
            stream_active: Arc::new(AtomicBool::new(false)),
            stream_generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            idr_requested: Arc::new(AtomicBool::new(false)),
            active_guard: Arc::new(Mutex::new(None)),
            gamepad: Arc::new(Mutex::new(VirtualGamepadBridge::new(false))),
            abr: Arc::new(Mutex::new(AbrController::new(AbrConfig::default()))),
            session: Mutex::new(LiveSessionSnapshot::default()),
            events: Mutex::new(VecDeque::new()),
            shutdown_tx: tx,
            relay_tx,
            persist_config: false,
        })
    }

    #[tokio::test]
    async fn web_routes_serve_dashboard_status_qr_and_games_crud() {
        let state = mock_state();

        let home = route_request(
            HttpRequest {
                method: "GET".into(),
                path: "/".into(),
                body: Vec::new(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(home.status, 200);
        let html = String::from_utf8(home.body).expect("utf8 html");
        assert!(html.contains("Voyager GC Host Dashboard"));
        assert!(!html.contains('\u{2014}'), "UI must not contain em dashes");

        let status = route_request(
            HttpRequest {
                method: "GET".into(),
                path: "/api/status".into(),
                body: Vec::new(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(status.status, 200);
        let parsed: serde_json::Value = serde_json::from_slice(&status.body).expect("json");
        assert_eq!(parsed["host_name"], "Unit-Test-Host");
        assert!(parsed["ticket_uri"]
            .as_str()
            .unwrap()
            .starts_with("voyager://v1/"));

        let qr = route_request(
            HttpRequest {
                method: "GET".into(),
                path: "/api/qr.svg".into(),
                body: Vec::new(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(qr.status, 200);
        assert!(String::from_utf8(qr.body).unwrap().contains("<svg"));

        let add = route_request(
            HttpRequest {
                method: "POST".into(),
                path: "/api/games".into(),
                body: br#"{"title":"Hades","exe":"C:\\Games\\Hades.exe","cover":null}"#.to_vec(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(add.status, 200);
        let added_json: serde_json::Value = serde_json::from_slice(&add.body).expect("json");
        let id = added_json["games"][0]["id"].as_str().unwrap().to_string();

        let del = route_request(
            HttpRequest {
                method: "DELETE".into(),
                path: format!("/api/games/{id}"),
                body: Vec::new(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(del.status, 200);
        assert!(state.games.lock().await.is_empty());
    }
}
