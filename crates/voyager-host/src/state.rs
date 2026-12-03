use crate::capture::{DriverReadiness, HardwareEncoderBackend};
use crate::config::HostConfig;
use crate::display::DisplayWatchdogGuard;
use crate::input::VirtualGamepadBridge;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{watch, Mutex};
use voyager_protocol::abr::AbrController;
use voyager_protocol::library::GameEntry;

const MAX_EVENT_LOG: usize = 100;

#[derive(Debug, Clone, Serialize)]
pub struct HostEvent {
    pub timestamp_sec: u64,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LiveSessionSnapshot {
    pub connected_client: Option<String>,
    pub client_model: Option<String>,
    pub peer_addr: Option<String>,
    pub active_game_title: Option<String>,
    pub codec: Option<String>,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
    pub bitrate_kbps: u32,
    pub fec_percentage: u8,
    pub rtt_ms: f32,
    pub frames_sent: u64,
    pub video_capture_fps: f32,
    pub video_input_fps: f32,
    pub video_encoded_fps: f32,
    pub video_send_fps: f32,
    pub video_wire_kbps: u32,
    pub video_peak_frame_bytes: usize,
}

pub struct HostRuntimeState {
    pub cfg: Mutex<HostConfig>,
    pub games: Mutex<Vec<GameEntry>>,
    pub encoder: HardwareEncoderBackend,
    pub drivers: DriverReadiness,
    pub lan_ip: String,
    pub udp_port: u16,
    pub web_port: u16,
    pub wan_summary: Mutex<String>,
    pub stream_active: Arc<AtomicBool>,
    pub stream_generation: Arc<AtomicU64>,
    pub idr_requested: Arc<AtomicBool>,
    pub active_guard: Arc<Mutex<Option<DisplayWatchdogGuard>>>,
    pub gamepad: Arc<Mutex<VirtualGamepadBridge>>,
    pub abr: Arc<Mutex<AbrController>>,
    pub session: Mutex<LiveSessionSnapshot>,
    pub events: Mutex<VecDeque<HostEvent>>,
    pub stream_stop_tx: watch::Sender<()>,
    pub shutdown_tx: watch::Sender<bool>,
    pub relay_tx: watch::Sender<Option<String>>,
    pub persist_config: bool,
}

impl HostRuntimeState {
    pub async fn push_event(&self, level: &str, message: impl Into<String>) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut events = self.events.lock().await;
        if events.len() >= MAX_EVENT_LOG {
            events.pop_front();
        }
        events.push_back(HostEvent {
            timestamp_sec: now,
            level: level.to_string(),
            message: message.into(),
        });
    }

    pub async fn clear_stream(&self) {
        self.stream_active
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.idr_requested
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.gamepad.lock().await.disconnect();
        self.active_guard.lock().await.take();
        self.session.lock().await.active_game_title = None;
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}
