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
    app_id: Option<String>,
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
    #[serde(default)]
    audio_channels: Option<u8>,
    #[serde(default)]
    preferred_codec: Option<String>,
    #[serde(default)]
    force_full_range: Option<bool>,
    #[serde(default)]
    enable_hdr: Option<bool>,
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    local_picker: bool,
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
            403 => "Forbidden",
            404 => "Not Found",
            409 => "Conflict",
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
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut content_length = 0usize;
    let mut picker_header = false;
    let mut local_host = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("x-voyager-picker") {
                picker_header = v.trim() == "1";
            } else if k.eq_ignore_ascii_case("host") {
                let host = v.trim().split(':').next().unwrap_or_default();
                local_host = matches!(host, "localhost" | "127.0.0.1");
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

    Ok(Some(HttpRequest {
        method,
        path,
        query,
        local_picker: picker_header && local_host && stream.peer_addr()?.ip().is_loopback(),
        body,
    }))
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
                app_id: g.app_id.clone(),
                launch_target: g.launch_target.clone(),
                has_cover: g
                    .cover_path
                    .as_deref()
                    .map(|p| Path::new(p).exists())
                    .unwrap_or(false)
                    || Path::new(&g.launch_target).is_file(),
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
        ("GET", "/season/orbit.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!("../../../android/app/src/main/res/drawable-nodpi/voyager_orbit.png")
                .to_vec(),
        ),
        ("GET", "/season/winter.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!("../../../android/app/src/main/res/drawable-nodpi/voyager_winter.png")
                .to_vec(),
        ),
        ("GET", "/season/christmas.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!(
                "../../../android/app/src/main/res/drawable-nodpi/voyager_christmas.png"
            )
            .to_vec(),
        ),
        ("GET", "/season/halloween.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!(
                "../../../android/app/src/main/res/drawable-nodpi/voyager_halloween.png"
            )
            .to_vec(),
        ),
        ("GET", "/season/ramadan.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!("../../../android/app/src/main/res/drawable-nodpi/voyager_ramadan.png")
                .to_vec(),
        ),
        ("GET", "/season/valentine.png") => HttpResponse::ok_bytes(
            "image/png",
            include_bytes!(
                "../../../android/app/src/main/res/drawable-nodpi/voyager_valentine.png"
            )
            .to_vec(),
        ),
        ("GET", "/api/status") => handle_get_status(&state).await,
        ("GET", "/api/qr.svg") => handle_get_qr(&state).await,
        ("GET", "/api/games") => {
            let list = state.games.lock().await;
            HttpResponse::json(&map_games_json(&list))
        }
        ("POST", "/api/games/pick-executable") if req.local_picker => pick_executable().await,
        ("POST", "/api/games/pick-executable") => {
            HttpResponse::error(403, "Open the dashboard on this PC to browse its files.")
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
        ("GET", "/api/store/search") => handle_store_search(&req.query).await,
        ("POST", "/api/store/install") => handle_store_install(&state, &req.body).await,
        ("GET", p) if p.starts_with("/api/cover/") => {
            let id_str = &p["/api/cover/".len()..];
            handle_get_cover(&state, id_str).await
        }
        ("POST", p) if p.starts_with("/api/games/") && p.ends_with("/launch") => {
            match p
                .strip_prefix("/api/games/")
                .and_then(|rest| rest.strip_suffix("/launch"))
            {
                Some(inner) => handle_launch_game(&state, inner, &req.body).await,
                None => HttpResponse::error(400, "Invalid game ID"),
            }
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
    let game_opt = {
        let games = state.games.lock().await;
        games.iter().find(|g| g.id == id).cloned()
    };
    let Some(game) = game_opt else {
        return HttpResponse::error(404, "Game not found");
    };
    if let Some(path_str) = &game.cover_path {
        if let Ok(bytes) = tokio::fs::read(path_str).await {
            let ct = if path_str.to_ascii_lowercase().ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            return HttpResponse::ok_bytes(ct, bytes);
        }
    }
    if let Ok(Some(b64)) =
        tokio::task::spawn_blocking(move || scanner::library_artwork(&game)).await
    {
        use base64::Engine;
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
            return HttpResponse::ok_bytes("image/jpeg", bytes);
        }
    }
    HttpResponse::error(404, "Cover image unavailable")
}

#[cfg(windows)]
async fn pick_executable() -> HttpResponse {
    static PICKER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let Ok(permit) = PICKER.try_acquire() else {
        return HttpResponse::error(409, "The Windows file picker is already open.");
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        pick_windows_executable()
    })
    .await
    {
        Ok(Ok(path)) => HttpResponse::json(&serde_json::json!({ "path": path })),
        Ok(Err(code)) => {
            HttpResponse::error(500, &format!("Windows file picker failed ({code:#x})."))
        }
        Err(err) => HttpResponse::error(500, &err.to_string()),
    }
}

#[cfg(windows)]
fn pick_windows_executable() -> Result<Option<String>, u32> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = "Windows executable (*.exe)\0*.exe\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Voyager GC - Select game executable\0"
        .encode_utf16()
        .collect();
    let mut path = vec![0u16; 32_768];
    let mut dialog: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.lpstrFilter = filter.as_ptr();
    dialog.lpstrTitle = title.as_ptr();
    dialog.lpstrFile = path.as_mut_ptr();
    dialog.nMaxFile = path.len() as u32;
    dialog.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 { Ok(None) } else { Err(error) };
    }
    let len = path
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(path.len());
    Ok(Some(String::from_utf16_lossy(&path[..len])))
}

#[cfg(not(windows))]
async fn pick_executable() -> HttpResponse {
    HttpResponse::error(404, "The executable picker is available on Windows.")
}

async fn handle_add_game(state: &HostRuntimeState, body: &[u8]) -> HttpResponse {
    let req: AddGameRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => return HttpResponse::error(400, &format!("Invalid JSON: {err}")),
    };
    let title = req.title.trim().to_string();
    let exe = req.exe.trim();
    let exe = exe
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
        .unwrap_or(exe)
        .trim()
        .to_string();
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
                cfg.custom_games.pop();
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
    let mut combined = scanner::scan_all_libraries();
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
    let fps = req.default_fps.clamp(15, 240);
    let max_bitrate = req.max_bitrate_kbps.clamp(1_000, 100_000);
    let audio_channels = match req.audio_channels.unwrap_or(2) {
        6 => 6,
        8 => 8,
        _ => 2,
    };
    let preferred_codec = match req.preferred_codec.as_deref().unwrap_or("auto") {
        "h264" => "h264".to_string(),
        "hevc" => "hevc".to_string(),
        "jpeg" => "jpeg".to_string(),
        _ => "auto".to_string(),
    };
    let force_full_range = req.force_full_range.unwrap_or(false);
    let enable_hdr = req.enable_hdr.unwrap_or(false);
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
            audio_channels,
            preferred_codec: preferred_codec.clone(),
            force_full_range,
            enable_hdr,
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
                "Updated host settings (name='{}', {}fps, max {} kbps, {}ch, codec={}, mode={:?})",
                host_name, fps, max_bitrate, audio_channels, preferred_codec, req.default_mode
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

fn extract_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode_plus(v));
            }
        }
    }
    None
}

fn percent_decode_plus(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

async fn handle_store_search(query: &str) -> HttpResponse {
    let term = extract_query_param(query, "q")
        .unwrap_or_default()
        .trim()
        .to_string();
    if term.len() < 2 {
        return HttpResponse::json(&serde_json::json!({ "items": [] }));
    }
    let url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US",
        percent_encode_component(&term)
    );
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let mut cmd = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let out = cmd.args(["-sL", "--max-time", "6", &url]).output()?;
        let val: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        Ok(val)
    })
    .await;

    match result {
        Ok(Ok(val)) => {
            let items: Vec<serde_json::Value> = val
                .get("items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .take(15)
                        .filter_map(|item| {
                            let app_id = item.get("id")?.as_u64()?.to_string();
                            let title = item.get("name")?.as_str()?.to_string();
                            let tiny_image = item
                                .get("tiny_image")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            Some(serde_json::json!({
                                "app_id": app_id,
                                "title": title,
                                "cover": format!("https://cdn.akamai.steamstatic.com/steam/apps/{app_id}/library_600x900_2x.jpg"),
                                "header": format!("https://cdn.akamai.steamstatic.com/steam/apps/{app_id}/header.jpg"),
                                "tiny_image": tiny_image,
                                "hero": format!("https://cdn.akamai.steamstatic.com/steam/apps/{app_id}/library_hero.jpg"),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            HttpResponse::json(&serde_json::json!({ "items": items }))
        }
        _ => HttpResponse::json(&serde_json::json!({ "items": [] })),
    }
}

async fn handle_store_install(state: &HostRuntimeState, body: &[u8]) -> HttpResponse {
    #[derive(Deserialize)]
    struct InstallReq {
        app_id: String,
    }
    let Ok(req) = serde_json::from_slice::<InstallReq>(body) else {
        return HttpResponse::error(400, "Invalid install JSON");
    };
    if !scanner::trigger_steam_install(&req.app_id) {
        return HttpResponse::error(400, "Invalid Steam App ID");
    }
    state
        .push_event(
            "INFO",
            format!("Started Steam install for App {}", req.app_id),
        )
        .await;
    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": format!("Opening Steam installer for App {}...", req.app_id)
    }))
}

async fn handle_stop_stream(state: &HostRuntimeState) -> HttpResponse {
    state.stream_stop_tx.send_modify(|_| ());
    state
        .push_event("INFO", "Active stream stopped from dashboard")
        .await;
    HttpResponse::json(&serde_json::json!({
        "ok": true,
        "message": "Stream stop requested."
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

    #[tokio::test]
    async fn sends_video_over_the_live_encrypted_path() {
        use voyager_protocol::media::{FrameReassembler, VideoCodecFormat};
        use voyager_protocol::packet::Packet;
        use voyager_transport::{
            crypto::PeerRole,
            session::{EncryptedUdpEndpoint, MAX_UDP_DATAGRAM},
        };

        let state = mock_state();
        state.stream_active.store(true, Ordering::SeqCst);
        state.stream_generation.store(1, Ordering::SeqCst);
        let key = [7u8; 32];
        let host = Arc::new(
            EncryptedUdpEndpoint::bind("127.0.0.1:0".parse().unwrap(), key, PeerRole::Host)
                .await
                .unwrap(),
        );
        let phone =
            EncryptedUdpEndpoint::bind("127.0.0.1:0".parse().unwrap(), key, PeerRole::Client)
                .await
                .unwrap();
        let target = crate::ReplyTarget::Udp(phone.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let sender = tokio::spawn(crate::send_stream_media(
            host,
            Arc::clone(&state),
            1,
            target.clone(),
            rx,
        ));
        let capture_state = Arc::clone(&state);
        let capture = std::thread::spawn(move || {
            crate::run_live_capture_stream_thread(
                (3500, 10),
                tx,
                capture_state,
                1,
                44,
                target,
                640,
                360,
                60,
                0,
                VideoCodecFormat::H264AnnexB,
                None,
                false,
            );
        });

        let received = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            let mut buf = Box::new([0; MAX_UDP_DATAGRAM]);
            let mut reassembler = FrameReassembler::for_stream(44);
            let mut frames = Vec::new();
            while frames.len() < 16 {
                let (packet, _) = phone.recv_packet_with_buffer(&mut buf).await.unwrap();
                let Packet::VideoShard(shard) = packet else {
                    continue;
                };
                if let Some(frame) = reassembler.push_shard(shard) {
                    frames.push(frame);
                }
            }
            frames
        })
        .await;
        state.stream_active.store(false, Ordering::SeqCst);
        tokio::task::spawn_blocking(move || capture.join())
            .await
            .unwrap()
            .unwrap();
        sender.await.unwrap();
        let frames = received.expect("live stream should send complete frames over UDP");
        assert!(frames[0].is_keyframe);
        assert!(frames.iter().all(|frame| !frame.data.is_empty()));
        eprintln!(
            "Received {} complete live {:?} frames",
            frames.len(),
            frames[0].codec
        );
    }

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
            stream_stop_tx: watch::channel(()).0,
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
                query: String::new(),
                local_picker: false,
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
                query: String::new(),
                local_picker: false,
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
                query: String::new(),
                local_picker: false,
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
                query: String::new(),
                local_picker: false,
                body: br#"{"title":"Hades","exe":"\"C:\\Games\\Hades.exe\"","cover":null}"#
                    .to_vec(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(add.status, 200);
        let response: serde_json::Value = serde_json::from_slice(&add.body).expect("json");
        assert_eq!(response["games"][0]["launch_target"], r"C:\Games\Hades.exe");
        let added_json: serde_json::Value = serde_json::from_slice(&add.body).expect("json");
        let id = added_json["games"][0]["id"].as_str().unwrap().to_string();

        let del = route_request(
            HttpRequest {
                method: "DELETE".into(),
                path: format!("/api/games/{id}"),
                query: String::new(),
                local_picker: false,
                body: Vec::new(),
            },
            Arc::clone(&state),
        )
        .await;
        assert_eq!(del.status, 200);
        assert!(state.games.lock().await.is_empty());
    }
}
