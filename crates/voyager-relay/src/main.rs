use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum ControlMsg {
    #[serde(rename = "register_host")]
    RegisterHost {
        host_key: String,
        #[serde(default)]
        wan_hint: Option<String>,
    },
    #[serde(rename = "join_client")]
    JoinClient {
        host_key: String,
        #[serde(default)]
        client_wan_hint: Option<String>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
enum ServerMsg {
    #[serde(rename = "registered")]
    Registered { host_key: String },
    #[serde(rename = "host_ready")]
    HostReady {
        client_id: u32,
        wan_hint: Option<String>,
    },
    #[serde(rename = "client_joined")]
    ClientJoined {
        client_id: u32,
        client_wan_hint: Option<String>,
    },
    #[serde(rename = "host_offline")]
    HostOffline,
}

struct HostRoom {
    tx: mpsc::Sender<Message>,
    wan_hint: Option<String>,
}

struct RelayState {
    hosts: RwLock<HashMap<String, HostRoom>>,
    clients: RwLock<HashMap<u32, mpsc::Sender<Message>>>,
    next_client_id: AtomicU32,
}

impl RelayState {
    fn new() -> Self {
        Self {
            hosts: RwLock::new(HashMap::new()),
            clients: RwLock::new(HashMap::new()),
            next_client_id: AtomicU32::new(1),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(7860);
    let bind_addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;
    let listener = TcpListener::bind(bind_addr).await?;
    let state = Arc::new(RelayState::new());

    info!("Voyager GC Relay listening on 0.0.0.0:{}", port);

    loop {
        let (stream, peer) = listener.accept().await?;
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(err) = handle_tcp(stream, peer, st).await {
                warn!("Connection {} closed: {}", peer, err);
            }
        });
    }
}

async fn handle_tcp(
    mut stream: TcpStream,
    _peer: SocketAddr,
    state: Arc<RelayState>,
) -> Result<()> {
    let mut peek_buf = [0u8; 512];
    let n = stream.peek(&mut peek_buf).await?;
    let head = String::from_utf8_lossy(&peek_buf[..n]);

    // Plain HTTP healthcheck (required by Hugging Face Spaces on port 7860)
    let is_ws = head
        .lines()
        .any(|l| l.to_ascii_lowercase().contains("upgrade: websocket"));
    if !is_ws {
        let mut drain = [0u8; 1024];
        let _ = stream.read(&mut drain).await;
        let hosts_online = state.hosts.read().await.len();
        let clients_online = state.clients.read().await.len();
        let body = serde_json::json!({
            "service": "voyager-gc-relay",
            "status": "ok",
            "hosts_online": hosts_online,
            "clients_online": clients_online
        })
        .to_string();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    #[allow(clippy::result_large_err)]
    let ws_stream =
        tokio_tungstenite::accept_hdr_async(stream, |_req: &Request, resp: Response| Ok(resp))
            .await?;

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(256);

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    let mut role_host_key: Option<String> = None;
    let mut role_client: Option<(u32, String)> = None;

    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(txt) => {
                if let Ok(ctrl) = serde_json::from_str::<ControlMsg>(&txt) {
                    match ctrl {
                        ControlMsg::RegisterHost { host_key, wan_hint } => {
                            role_host_key = Some(host_key.clone());
                            state.hosts.write().await.insert(
                                host_key.clone(),
                                HostRoom {
                                    tx: out_tx.clone(),
                                    wan_hint,
                                },
                            );
                            info!(
                                "Host registered: {}...",
                                &host_key[..host_key.len().min(12)]
                            );
                            let ack = serde_json::to_string(&ServerMsg::Registered { host_key })?;
                            let _ = out_tx.send(Message::Text(ack)).await;
                        }
                        ControlMsg::JoinClient {
                            host_key,
                            client_wan_hint,
                        } => {
                            let client_id = state.next_client_id.fetch_add(1, Ordering::Relaxed);
                            role_client = Some((client_id, host_key.clone()));
                            state
                                .clients
                                .write()
                                .await
                                .insert(client_id, out_tx.clone());

                            let host_info = {
                                let hosts = state.hosts.read().await;
                                hosts
                                    .get(&host_key)
                                    .map(|h| (h.tx.clone(), h.wan_hint.clone()))
                            };

                            if let Some((host_tx, host_wan)) = host_info {
                                let to_client = serde_json::to_string(&ServerMsg::HostReady {
                                    client_id,
                                    wan_hint: host_wan,
                                })?;
                                let _ = out_tx.send(Message::Text(to_client)).await;

                                let to_host = serde_json::to_string(&ServerMsg::ClientJoined {
                                    client_id,
                                    client_wan_hint,
                                })?;
                                let _ = host_tx.send(Message::Text(to_host)).await;
                            } else {
                                let offline = serde_json::to_string(&ServerMsg::HostOffline)?;
                                let _ = out_tx.send(Message::Text(offline)).await;
                            }
                        }
                    }
                }
            }
            Message::Binary(bytes) => {
                if let Some(ref _host_key) = role_host_key {
                    // Host -> Client: [4-byte client_id LE][sealed payload]
                    if bytes.len() > 4 {
                        let cid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                        if let Some(client_tx) = state.clients.read().await.get(&cid).cloned() {
                            let _ = client_tx.try_send(Message::Binary(bytes[4..].to_vec()));
                        }
                    }
                } else if let Some((client_id, ref host_key)) = role_client {
                    // Client -> Host: prepend [4-byte client_id LE]
                    if let Some(host_tx) =
                        state.hosts.read().await.get(host_key).map(|h| h.tx.clone())
                    {
                        let mut framed = Vec::with_capacity(4 + bytes.len());
                        framed.extend_from_slice(&client_id.to_le_bytes());
                        framed.extend_from_slice(&bytes);
                        let _ = host_tx.try_send(Message::Binary(framed));
                    }
                }
            }
            Message::Ping(p) => {
                let _ = out_tx.try_send(Message::Pong(p));
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    if let Some(hk) = role_host_key {
        state.hosts.write().await.remove(&hk);
        info!("Host disconnected: {}...", &hk[..hk.len().min(12)]);
    }
    if let Some((cid, _)) = role_client {
        state.clients.write().await.remove(&cid);
    }
    writer.abort();
    Ok(())
}
