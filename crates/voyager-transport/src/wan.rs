use rand::rngs::OsRng;
use rand::RngCore;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpStream, UdpSocket};
use tracing::debug;

const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_SUCCESS: u16 = 0x0101;
const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// Public RFC 5389 STUN endpoints used to discover the host's external NAT-mapped UDP address.
pub const DEFAULT_STUN_SERVERS: &[&str] = &[
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
    "stun1.l.google.com:19302",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPath {
    Tailscale,
    LanDirect,
    WanP2p,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WanDiscoveryResult {
    pub mapped_addr: SocketAddr,
    pub stun_server: String,
    pub rtt_ms: f32,
}

/// Builds a 20-byte RFC 5389 STUN Binding Request with a random 96-bit transaction ID.
pub fn build_stun_binding_request(transaction_id: [u8; 12]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    pkt[2..4].copy_from_slice(&0u16.to_be_bytes());
    pkt[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    pkt[8..20].copy_from_slice(&transaction_id);
    pkt
}

/// Parses an RFC 5389 STUN Binding Response and extracts `XOR-MAPPED-ADDRESS` (or `MAPPED-ADDRESS`).
pub fn parse_stun_binding_response(buf: &[u8], expected_tx_id: &[u8; 12]) -> Option<SocketAddr> {
    if buf.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([buf[0], buf[1]]);
    let msg_len = usize::from(u16::from_be_bytes([buf[2], buf[3]]));
    let magic = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if msg_type != STUN_BINDING_SUCCESS || magic != STUN_MAGIC_COOKIE {
        return None;
    }
    if &buf[8..20] != expected_tx_id || buf.len() < 20 + msg_len {
        return None;
    }

    let mut offset = 20;
    let end = 20 + msg_len;
    let mut fallback_mapped = None;

    while offset + 4 <= end {
        let attr_type = u16::from_be_bytes([buf[offset], buf[offset + 1]]);
        let attr_len = usize::from(u16::from_be_bytes([buf[offset + 2], buf[offset + 3]]));
        offset += 4;
        if offset + attr_len > end {
            break;
        }
        let val = &buf[offset..offset + attr_len];

        if attr_type == ATTR_XOR_MAPPED_ADDRESS {
            if let Some(addr) = decode_xor_mapped_address(val, expected_tx_id) {
                return Some(addr);
            }
        } else if attr_type == ATTR_MAPPED_ADDRESS && fallback_mapped.is_none() {
            fallback_mapped = decode_mapped_address(val);
        }

        // STUN attributes are padded to 4-byte boundaries.
        let padded = (attr_len + 3) & !3;
        offset = offset.saturating_add(padded);
    }

    fallback_mapped
}

fn decode_xor_mapped_address(val: &[u8], tx_id: &[u8; 12]) -> Option<SocketAddr> {
    if val.len() < 8 {
        return None;
    }
    let family = val[1];
    let xport = u16::from_be_bytes([val[2], val[3]]);
    let port = xport ^ ((STUN_MAGIC_COOKIE >> 16) as u16);

    match family {
        0x01 if val.len() >= 8 => {
            let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
            let ip = Ipv4Addr::new(
                val[4] ^ cookie[0],
                val[5] ^ cookie[1],
                val[6] ^ cookie[2],
                val[7] ^ cookie[3],
            );
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        }
        0x02 if val.len() >= 20 => {
            let mut mask = [0u8; 16];
            mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
            mask[4..16].copy_from_slice(tx_id);
            let mut octets = [0u8; 16];
            for i in 0..16 {
                octets[i] = val[4 + i] ^ mask[i];
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

fn decode_mapped_address(val: &[u8]) -> Option<SocketAddr> {
    if val.len() < 8 {
        return None;
    }
    let family = val[1];
    let port = u16::from_be_bytes([val[2], val[3]]);
    match family {
        0x01 if val.len() >= 8 => Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(val[4], val[5], val[6], val[7])),
            port,
        )),
        0x02 if val.len() >= 20 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&val[4..20]);
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

/// Discovers this UDP socket's external NAT-mapped WAN `IP:port` using public RFC 5389 STUN servers.
pub async fn discover_public_endpoint(
    socket: &UdpSocket,
    per_server_timeout: Duration,
) -> Option<WanDiscoveryResult> {
    let mut recv_buf = [0u8; 512];

    for server in DEFAULT_STUN_SERVERS {
        let Ok(Ok(addrs)) = tokio::time::timeout(per_server_timeout, lookup_host(*server)).await
        else {
            continue;
        };
        let Some(target) = addrs.into_iter().find(|a| a.is_ipv4()) else {
            continue;
        };

        let mut tx_id = [0u8; 12];
        OsRng.fill_bytes(&mut tx_id);
        let req = build_stun_binding_request(tx_id);
        let started = Instant::now();

        if socket.send_to(&req, target).await.is_err() {
            continue;
        }

        let deadline = started + per_server_timeout;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            match tokio::time::timeout(remaining, socket.recv_from(&mut recv_buf)).await {
                Ok(Ok((len, _peer))) => {
                    if let Some(mapped) = parse_stun_binding_response(&recv_buf[..len], &tx_id) {
                        let rtt_ms = started.elapsed().as_secs_f32() * 1000.0;
                        debug!(
                            "STUN discovery succeeded via {} -> {} ({:.1} ms)",
                            server, mapped, rtt_ms
                        );
                        return Some(WanDiscoveryResult {
                            mapped_addr: mapped,
                            stun_server: (*server).to_string(),
                            rtt_ms,
                        });
                    }
                }
                _ => break,
            }
        }
    }

    None
}

/// Sends a single fire-and-forget STUN Binding Request to keep the router's UDP NAT pinhole alive.
pub async fn send_stun_keepalive(socket: &UdpSocket) {
    let mut tx_id = [0u8; 12];
    OsRng.fill_bytes(&mut tx_id);
    let req = build_stun_binding_request(tx_id);
    for server in DEFAULT_STUN_SERVERS.iter().take(2) {
        if let Ok(Ok(mut addrs)) =
            tokio::time::timeout(Duration::from_millis(800), lookup_host(*server)).await
        {
            if let Some(target) = addrs.find(|a| a.is_ipv4()) {
                let _ = socket.send_to(&req, target).await;
                return;
            }
        }
    }
}

/// Attempts automatic UPnP IGD UDP port forwarding on the local home router so mobile data
/// clients can reach the host directly without manual router configuration.
pub async fn try_upnp_map_udp_port(local_ip: &str, udp_port: u16) -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    let msearch = concat!(
        "M-SEARCH * HTTP/1.1\r\n",
        "HOST: 239.255.255.250:1900\r\n",
        "MAN: \"ssdp:discover\"\r\n",
        "MX: 1\r\n",
        "ST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n"
    );
    let target: SocketAddr = "239.255.255.250:1900".parse().ok()?;
    sock.send_to(msearch.as_bytes(), target).await.ok()?;

    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_millis(1200);
    let mut locations = Vec::new();
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _))) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if line.len() > 9 && line[..9].eq_ignore_ascii_case("location:") {
                        let url = line[9..].trim().to_string();
                        if !locations.contains(&url) {
                            locations.push(url);
                        }
                    }
                }
            }
            _ => break,
        }
    }

    for loc in locations {
        if let Some(mapped) = map_via_igd_location(&loc, local_ip, udp_port).await {
            return Some(mapped);
        }
    }
    None
}

async fn map_via_igd_location(location_url: &str, local_ip: &str, udp_port: u16) -> Option<String> {
    let stripped = location_url.strip_prefix("http://")?;
    let (host_port, desc_path) = match stripped.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (stripped, "/".to_string()),
    };

    let xml = http_exchange(
        host_port,
        &format!("GET {desc_path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"),
    )
    .await?;

    let (service_type, control_url) = extract_wan_control_url(&xml)?;
    let full_control = if control_url.starts_with("http://") {
        control_url
            .strip_prefix("http://")
            .and_then(|s| s.split_once('/'))
            .map(|(_, p)| format!("/{p}"))
            .unwrap_or_else(|| "/".to_string())
    } else if control_url.starts_with('/') {
        control_url
    } else {
        format!("/{control_url}")
    };

    let soap = format!(
        "<?xml version=\"1.0\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:AddPortMapping xmlns:u=\"{service_type}\">\
         <NewRemoteHost></NewRemoteHost>\
         <NewExternalPort>{udp_port}</NewExternalPort>\
         <NewProtocol>UDP</NewProtocol>\
         <NewInternalPort>{udp_port}</NewInternalPort>\
         <NewInternalClient>{local_ip}</NewInternalClient>\
         <NewEnabled>1</NewEnabled>\
         <NewPortMappingDescription>VoyagerGC</NewPortMappingDescription>\
         <NewLeaseDuration>3600</NewLeaseDuration>\
         </u:AddPortMapping></s:Body></s:Envelope>"
    );

    let req = format!(
        "POST {full_control} HTTP/1.1\r\n\
         Host: {host_port}\r\n\
         Content-Type: text/xml; charset=\"utf-8\"\r\n\
         SOAPAction: \"{service_type}#AddPortMapping\"\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{soap}",
        soap.len()
    );

    let resp = http_exchange(host_port, &req).await?;
    if resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200") {
        debug!(
            "UPnP IGD mapped UDP {} -> {}:{} via {}",
            udp_port, local_ip, udp_port, host_port
        );
        return Some(host_port.to_string());
    }
    None
}

async fn http_exchange(host_port: &str, request: &str) -> Option<String> {
    let mut stream =
        tokio::time::timeout(Duration::from_millis(1200), TcpStream::connect(host_port))
            .await
            .ok()?
            .ok()?;
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut resp = Vec::with_capacity(8192);
    let _ = tokio::time::timeout(Duration::from_millis(1200), stream.read_to_end(&mut resp)).await;
    Some(String::from_utf8_lossy(&resp).into_owned())
}

fn extract_wan_control_url(xml: &str) -> Option<(String, String)> {
    let candidates = [
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANIPConnection:2",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
    ];
    for svc in candidates {
        if let Some(pos) = xml.find(svc) {
            let tail = &xml[pos..];
            let end_service = tail.find("</service>").unwrap_or(tail.len());
            let block = &tail[..end_service];
            if let (Some(c_start), Some(c_end)) =
                (block.find("<controlURL>"), block.find("</controlURL>"))
            {
                let url = block[c_start + 12..c_end].trim().to_string();
                if !url.is_empty() {
                    return Some((svc.to_string(), url));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc5389_xor_mapped_ipv4_and_rejects_wrong_tx_id() {
        let tx_id = [0x11u8; 12];
        let req = build_stun_binding_request(tx_id);
        assert_eq!(&req[0..2], &[0x00, 0x01]);
        assert_eq!(&req[4..8], &STUN_MAGIC_COOKIE.to_be_bytes());

        // Construct a synthetic STUN Binding Success response for 203.0.113.42:51820.
        let ip = [203u8, 0, 113, 42];
        let port: u16 = 51820;
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        let xport = port ^ ((STUN_MAGIC_COOKIE >> 16) as u16);

        let mut resp = Vec::new();
        resp.extend_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
        resp.extend_from_slice(&12u16.to_be_bytes()); // attr header (4) + value (8)
        resp.extend_from_slice(&cookie);
        resp.extend_from_slice(&tx_id);
        resp.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        resp.extend_from_slice(&8u16.to_be_bytes());
        resp.push(0x00);
        resp.push(0x01); // IPv4
        resp.extend_from_slice(&xport.to_be_bytes());
        for i in 0..4 {
            resp.push(ip[i] ^ cookie[i]);
        }

        let parsed = parse_stun_binding_response(&resp, &tx_id).expect("parse xor-mapped ipv4");
        assert_eq!(parsed, "203.0.113.42:51820".parse::<SocketAddr>().unwrap());

        let wrong_tx = [0x22u8; 12];
        assert!(parse_stun_binding_response(&resp, &wrong_tx).is_none());
    }

    #[test]
    fn parses_rfc5389_xor_mapped_ipv6() {
        let tx_id = [0x5Au8; 12];
        let ipv6: Ipv6Addr = "2001:db8::42".parse().unwrap();
        let port: u16 = 48900;
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        let xport = port ^ ((STUN_MAGIC_COOKIE >> 16) as u16);

        let mut mask = [0u8; 16];
        mask[0..4].copy_from_slice(&cookie);
        mask[4..16].copy_from_slice(&tx_id);
        let octets = ipv6.octets();

        let mut resp = Vec::new();
        resp.extend_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
        resp.extend_from_slice(&24u16.to_be_bytes());
        resp.extend_from_slice(&cookie);
        resp.extend_from_slice(&tx_id);
        resp.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        resp.extend_from_slice(&20u16.to_be_bytes());
        resp.push(0x00);
        resp.push(0x02); // IPv6
        resp.extend_from_slice(&xport.to_be_bytes());
        for i in 0..16 {
            resp.push(octets[i] ^ mask[i]);
        }

        let parsed = parse_stun_binding_response(&resp, &tx_id).expect("parse xor-mapped ipv6");
        assert_eq!(parsed, SocketAddr::new(IpAddr::V6(ipv6), port));
    }
}
