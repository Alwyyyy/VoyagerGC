use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};
use voyager_protocol::packet::GamepadState;

pub async fn run(_no_browser: bool) -> Result<()> {
    let http = match TcpListener::bind("127.0.0.1:48198").await {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind("127.0.0.1:0").await?,
    };
    let ws = TcpListener::bind("127.0.0.1:0").await?;
    let token = uuid::Uuid::new_v4().to_string();
    let url = format!("http://{}/{}", http.local_addr()?, token);
    let page = include_str!("player.html").replace("WS_PORT", &ws.local_addr()?.port().to_string());
    println!("Voyager player {url}");
    #[cfg(windows)]
    if !_no_browser {
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()?;
    }
    let route = format!("GET /{token} HTTP/");
    loop {
        tokio::select! {
            result=http.accept()=> {
                let (mut socket,_)=result?;
                let page=page.clone();let route=route.clone();
                tokio::spawn(async move {
                    let mut buf=[0;4096];
                    if let Ok(n)=socket.read(&mut buf).await {
                        if buf[..n].starts_with(route.as_bytes()) {
                            let header=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",page.len());
                            let _=socket.write_all(header.as_bytes()).await;
                            let _=socket.write_all(page.as_bytes()).await;
                        }
                    }
                });
            }
            result=ws.accept()=> {
                let (socket,_)=result?;let token=token.clone();
                tokio::spawn(async move {
                    if let Ok(mut ws)=tokio_tungstenite::accept_async(socket).await {
                        if let Err(error)=session(&mut ws,&token).await {
                            let _=ws.send(Message::Text(serde_json::json!({"error":error.to_string()}).to_string())).await;
                        }
                    }
                });
            }
        }
    }
}

async fn session(ws: &mut WebSocketStream<TcpStream>, token: &str) -> Result<()> {
    let hello = ws
        .next()
        .await
        .ok_or_else(|| anyhow!("connection closed"))??;
    let hello: serde_json::Value = serde_json::from_str(hello.to_text()?)?;
    anyhow::ensure!(hello["token"].as_str() == Some(token), "Unknown player");
    let ticket = PairingTicket::decode_uri(hello["ticket"].as_str().unwrap_or_default())?;
    let client = VoyagerClient::connect_with_ticket(
        &ticket,
        "Voyager PC".into(),
        DeviceProfile::midrange_20_9_60fps("Desktop"),
        720,
        60,
    )
    .await?;
    let games = client.fetch_library().await?;
    ws.send(Message::Text(
        serde_json::json!({"host":client.host_name,"games":games}).to_string(),
    ))
    .await?;
    client
        .endpoint
        .send_packet(&Packet::RequestArtwork, client.host_addr)
        .await?;
    let mut stream_id = 0;
    let mut reassembler = FrameReassembler::new();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(1));
    let mut seq = 0u32;
    let mut pending = None;
    let mut codec = if hello["h264"].as_bool() == Some(true) {
        VideoCodecFormat::H264AnnexB
    } else {
        VideoCodecFormat::JpegBaseline
    };
    let mut last_frame = None;
    let mut buf = Box::new([0; MAX_UDP_DATAGRAM]);
    let result = async {
    loop {
        let command = tokio::select! {
            _=heartbeat.tick()=>Packet::Ping{client_time_us:now_micros()},
            input=ws.next()=>{
                let Some(Ok(Message::Text(text)))=input else {break};
                let msg:serde_json::Value=serde_json::from_str(&text)?;
                if let Some(id)=msg["play"].as_str(){
                    let id=uuid::Uuid::parse_str(id)?;
                    pending=Some(id);
                    Packet::LaunchGame{game_id:id,mode:LaunchMode::Desktop}
                }else if msg.get("keyframe").is_some(){
                    Packet::RequestKeyframe
                }else if msg.get("fallback").is_some() && pending.is_some(){
                    codec=VideoCodecFormat::JpegBaseline;
                    stream_id=now_micros();
                    reassembler=FrameReassembler::for_stream(stream_id);
                    Packet::StartStream{stream_id,width:1280,height:720,fps:60,max_frames:0,codec,manual_bitrate_kbps:None,full_range:false,hdr:false,audio_channels:Some(2)}
                }else if let Some(state)=msg.get("pad"){
                    seq=seq.wrapping_add(1);
                    Packet::GamepadInput{seq,state:serde_json::from_value::<GamepadState>(state.clone())?}
                }else{pending=None;Packet::StopStream}
            }
            recv=client.endpoint.recv_packet_with_buffer(&mut buf)=>{
                let (pkt,peer)=recv?;
                if peer!=client.host_addr {continue}
                match pkt{
                    Packet::Artwork{id,jpeg}=>{
                        ws.send(Message::Text(serde_json::json!({"cover":id,"jpeg":jpeg}).to_string())).await?;continue
                    }
                    Packet::SessionStateUpdate(SessionState::InGame{game_id,..}) if pending==Some(game_id)=>{
                        stream_id=now_micros();
                    reassembler=FrameReassembler::for_stream(stream_id);
                        last_frame=None;
                        Packet::StartStream{stream_id,width:1280,height:720,fps:60,max_frames:0,codec,manual_bitrate_kbps:None,full_range:false,hdr:false,audio_channels:Some(2)}
                    }
                    Packet::VideoShard(shard) if pending.is_some()=>{
                        if let Some(frame)=reassembler.push_shard(shard){
                            let bytes=if frame.codec==VideoCodecFormat::H264AnnexB {
                                if !frame.is_keyframe && last_frame!=frame.frame_id.checked_sub(1) {
                                    last_frame=None;
                                    client.endpoint.send_packet(&Packet::RequestKeyframe,client.host_addr).await?;
                                    continue;
                                }
                                last_frame=Some(frame.frame_id);
                                let mut bytes=Vec::with_capacity(frame.data.len()+1);
                                bytes.push(if frame.is_keyframe {2} else {1});
                                bytes.extend(frame.data);bytes
                            }else{frame.data};
                            ws.send(Message::Binary(bytes)).await?;
                        }
                        continue
                    }
                    Packet::AudioFrame(audio) if pending.is_some() && audio.stream_id == stream_id=>{
                        if audio.channels != 2 {continue}
                        let pcm=decode_stereo_ima_adpcm(&audio.payload);
                        let mut data=vec![0];data.extend(audio.sample_rate_hz.to_le_bytes());
                        for sample in pcm {data.extend(sample.to_le_bytes());}
                        ws.send(Message::Binary(data)).await?;continue
                    }
                    _=>continue,
                }
            }
        };
        client
            .endpoint
            .send_packet(&command, client.host_addr)
            .await?;
    }
        Ok(())
    }.await;
    let _ = client
        .endpoint
        .send_packet(&Packet::StopStream, client.host_addr)
        .await;
    result
}
