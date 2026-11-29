use crate::crypto::SessionCipher;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};
use voyager_protocol::packet::{decode_packet, encode_packet, Packet};

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
enum RelayOutControl {
    #[serde(rename = "register_host")]
    RegisterHost {
        host_key: String,
        wan_hint: Option<String>,
    },
    #[serde(rename = "join_client")]
    JoinClient {
        host_key: String,
        client_wan_hint: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum RelayInControl {
    #[serde(rename = "registered")]
    Registered {},
    #[serde(rename = "host_ready")]
    HostReady {
        #[allow(dead_code)]
        client_id: u32,
        wan_hint: Option<String>,
    },
    #[serde(rename = "client_joined")]
    ClientJoined {
        #[allow(dead_code)]
        client_id: u32,
        client_wan_hint: Option<String>,
    },
    #[serde(rename = "host_offline")]
    HostOffline,
}

#[derive(Clone)]
pub struct RelaySendHandle {
    tx: mpsc::Sender<(u32, Vec<u8>)>,
    cipher: Arc<SessionCipher>,
}

impl RelaySendHandle {
    pub async fn send_packet(&self, client_id: u32, packet: &Packet) -> anyhow::Result<()> {
        let raw = encode_packet(packet)?;
        let sealed = self.cipher.seal(&raw)?;
        let mut framed = Vec::with_capacity(4 + sealed.len());
        framed.extend_from_slice(&client_id.to_le_bytes());
        framed.extend_from_slice(&sealed);
        self.tx
            .send((client_id, framed))
            .await
            .map_err(|_| anyhow::anyhow!("relay channel closed"))?;
        Ok(())
    }

    pub fn try_send_packet(&self, client_id: u32, packet: &Packet) -> bool {
        let Ok(raw) = encode_packet(packet) else {
            return false;
        };
        let Ok(sealed) = self.cipher.seal(&raw) else {
            return false;
        };
        let mut framed = Vec::with_capacity(4 + sealed.len());
        framed.extend_from_slice(&client_id.to_le_bytes());
        framed.extend_from_slice(&sealed);
        self.tx.try_send((client_id, framed)).is_ok()
    }
}

pub enum HostRelayEvent {
    Packet { client_id: u32, packet: Packet },
    ClientWanHint(String),
    Status(String),
}

/// Normalizes a user-supplied relay URL (e.g. `https://space.hf.space` -> `wss://space.hf.space/ws`).
pub fn normalize_relay_ws_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let ws = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        format!("wss://{trimmed}")
    };
    let clean = ws.trim_end_matches('/');
    if clean.ends_with("/ws") {
        Some(clean.to_string())
    } else {
        Some(format!("{clean}/ws"))
    }
}

/// Maintains a persistent outbound WebSocket tunnel from the PC Host to the Cloud Relay.
pub fn spawn_host_relay_loop(
    relay_url: String,
    host_key: String,
    wan_hint: Option<String>,
    cipher: Arc<SessionCipher>,
) -> (RelaySendHandle, mpsc::UnboundedReceiver<HostRelayEvent>) {
    let (out_tx, mut out_rx) = mpsc::channel::<(u32, Vec<u8>)>(512);
    let (in_tx, in_rx) = mpsc::unbounded_channel::<HostRelayEvent>();
    let send_handle = RelaySendHandle {
        tx: out_tx,
        cipher: Arc::clone(&cipher),
    };

    tokio::spawn(async move {
        let Some(ws_url) = normalize_relay_ws_url(&relay_url) else {
            return;
        };
        loop {
            match tokio_tungstenite::connect_async(&ws_url).await {
                Ok((ws_stream, _)) => {
                    info!("Connected to Cloud Relay {}", ws_url);
                    let _ = in_tx.send(HostRelayEvent::Status(format!(
                        "Connected to Cloud Relay ({ws_url})"
                    )));
                    let (mut ws_tx, mut ws_rx) = ws_stream.split();
                    let reg = serde_json::to_string(&RelayOutControl::RegisterHost {
                        host_key: host_key.clone(),
                        wan_hint: wan_hint.clone(),
                    })
                    .unwrap_or_default();
                    if ws_tx.send(Message::Text(reg)).await.is_err() {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        continue;
                    }

                    let mut ping_tick = tokio::time::interval(Duration::from_secs(20));
                    loop {
                        tokio::select! {
                            _ = ping_tick.tick() => {
                                if ws_tx.send(Message::Ping(vec![1])).await.is_err() {
                                    break;
                                }
                            }
                            maybe_out = out_rx.recv() => {
                                match maybe_out {
                                    Some((_cid, framed)) => {
                                        if ws_tx.send(Message::Binary(framed)).await.is_err() {
                                            break;
                                        }
                                    }
                                    None => return,
                                }
                            }
                            maybe_in = ws_rx.next() => {
                                match maybe_in {
                                    Some(Ok(Message::Binary(bytes))) if bytes.len() > 4 => {
                                        let cid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                                        if let Ok(plain) = cipher.open(&bytes[4..]) {
                                            if let Ok(pkt) = decode_packet(&plain) {
                                                let _ = in_tx.send(HostRelayEvent::Packet {
                                                    client_id: cid,
                                                    packet: pkt,
                                                });
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Text(txt))) => {
                                        if let Ok(RelayInControl::ClientJoined { client_wan_hint: Some(hint), .. }) =
                                            serde_json::from_str::<RelayInControl>(&txt)
                                        {
                                            let _ = in_tx.send(HostRelayEvent::ClientWanHint(hint));
                                        }
                                    }
                                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    debug!("Relay connect retry ({}): {}", ws_url, err);
                    let _ =
                        in_tx.send(HostRelayEvent::Status(format!("Relay reconnecting: {err}")));
                }
            }
            while out_rx.try_recv().is_ok() {}
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });

    (send_handle, in_rx)
}

pub struct ClientRelayConn {
    tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::UnboundedReceiver<Packet>,
    pub host_wan_hint: Option<String>,
    cipher: Arc<SessionCipher>,
}

impl ClientRelayConn {
    pub async fn connect(
        relay_url: &str,
        host_key: &str,
        client_wan_hint: Option<String>,
        cipher: Arc<SessionCipher>,
    ) -> anyhow::Result<Self> {
        let ws_url = normalize_relay_ws_url(relay_url)
            .ok_or_else(|| anyhow::anyhow!("Invalid relay URL"))?;
        let (ws_stream, _) = tokio::time::timeout(
            Duration::from_secs(6),
            tokio_tungstenite::connect_async(&ws_url),
        )
        .await??;

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let join = serde_json::to_string(&RelayOutControl::JoinClient {
            host_key: host_key.to_string(),
            client_wan_hint,
        })?;
        ws_tx.send(Message::Text(join)).await?;

        let mut host_wan_hint = None;
        let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while let Some(rem) = ready_deadline.checked_duration_since(tokio::time::Instant::now()) {
            match tokio::time::timeout(rem, ws_rx.next()).await {
                Ok(Some(Ok(Message::Text(txt)))) => {
                    if let Ok(ctrl) = serde_json::from_str::<RelayInControl>(&txt) {
                        match ctrl {
                            RelayInControl::HostReady { wan_hint, .. } => {
                                host_wan_hint = wan_hint;
                                break;
                            }
                            RelayInControl::HostOffline => {
                                anyhow::bail!("PC Host is currently offline on Cloud Relay");
                            }
                            RelayInControl::Registered {} | RelayInControl::ClientJoined { .. } => {
                            }
                        }
                    }
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Err(_) => {
                    anyhow::bail!("Timed out waiting for PC Host on Cloud Relay");
                }
                _ => {}
            }
        }

        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(128);
        let (in_tx, in_rx) = mpsc::unbounded_channel::<Packet>();
        let cipher_rx = Arc::clone(&cipher);

        tokio::spawn(async move {
            let mut ping_tick = tokio::time::interval(Duration::from_secs(20));
            loop {
                tokio::select! {
                    _ = ping_tick.tick() => {
                        if ws_tx.send(Message::Ping(vec![1])).await.is_err() {
                            break;
                        }
                    }
                    maybe_out = out_rx.recv() => {
                        match maybe_out {
                            Some(sealed) => {
                                if ws_tx.send(Message::Binary(sealed)).await.is_err() {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    maybe_in = ws_rx.next() => {
                        match maybe_in {
                            Some(Ok(Message::Binary(bytes))) => {
                                if let Ok(plain) = cipher_rx.open(&bytes) {
                                    if let Ok(pkt) = decode_packet(&plain) {
                                        if in_tx.send(pkt).is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                                warn!("Client Relay WebSocket closed");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        Ok(Self {
            tx: out_tx,
            rx: in_rx,
            host_wan_hint,
            cipher,
        })
    }

    pub async fn send_packet(&self, packet: &Packet) -> anyhow::Result<()> {
        let raw = encode_packet(packet)?;
        let sealed = self.cipher.seal(&raw)?;
        self.tx
            .send(sealed)
            .await
            .map_err(|_| anyhow::anyhow!("relay send closed"))?;
        Ok(())
    }
}
