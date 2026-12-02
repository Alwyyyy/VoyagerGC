use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use voyager_protocol::library::{GameEntry, LaunchMode};
use voyager_protocol::pairing::PairingTicket;
use voyager_protocol::DEFAULT_UDP_PORT;

fn default_audio_channels() -> u8 {
    2
}

fn default_preferred_codec() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostStreamSettings {
    pub default_fps: u32,
    pub max_bitrate_kbps: u32,
    pub default_mode: LaunchMode,
    #[serde(default = "default_audio_channels")]
    pub audio_channels: u8,
    #[serde(default = "default_preferred_codec")]
    pub preferred_codec: String,
    #[serde(default)]
    pub force_full_range: bool,
    #[serde(default)]
    pub enable_hdr: bool,
}

impl Default for HostStreamSettings {
    fn default() -> Self {
        Self {
            default_fps: 60,
            max_bitrate_kbps: 20_000,
            default_mode: LaunchMode::PrivateMonitorOff,
            audio_channels: 2,
            preferred_codec: default_preferred_codec(),
            force_full_range: false,
            enable_hdr: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub host_name: String,
    pub udp_port: u16,
    pub pairing_ticket: PairingTicket,
    pub custom_games: Vec<GameEntry>,
    #[serde(default)]
    pub stream_settings: HostStreamSettings,
}

pub fn config_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("VoyagerGC");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("voyager-gc");
    }
    PathBuf::from(".voyager-gc")
}

pub fn config_file_path() -> PathBuf {
    config_dir().join("host-config.json")
}

pub fn load_or_create_config(
    custom_name: Option<String>,
    udp_port: u16,
    lan_hint: &str,
) -> Result<HostConfig> {
    let path = config_file_path();
    if path.exists() {
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let mut cfg: HostConfig = serde_json::from_str(&raw)?;
        if let Some(name) = custom_name {
            cfg.host_name = name.clone();
            cfg.pairing_ticket.host_name = name;
        }
        cfg.udp_port = udp_port;
        cfg.pairing_ticket.udp_port = udp_port;
        cfg.pairing_ticket.lan_hint = lan_hint.to_string();
        save_config(&cfg)?;
        return Ok(cfg);
    }

    let default_name = custom_name.unwrap_or_else(|| {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "Voyager-PC".into())
    });

    let (ticket, _key) = PairingTicket::generate(
        default_name.clone(),
        lan_hint,
        if udp_port == 0 {
            DEFAULT_UDP_PORT
        } else {
            udp_port
        },
        None,
    );

    let cfg = HostConfig {
        host_name: default_name,
        udp_port,
        pairing_ticket: ticket,
        custom_games: Vec::new(),
        stream_settings: HostStreamSettings::default(),
    };
    save_config(&cfg)?;
    Ok(cfg)
}

pub fn save_config(cfg: &HostConfig) -> Result<()> {
    let dir = config_dir();
    fs::create_dir_all(&dir)?;
    let path = config_file_path();
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(&path, json)?;
    Ok(())
}
