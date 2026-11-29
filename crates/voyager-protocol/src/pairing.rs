use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::SigningKey;
use qrcode::{render::svg, render::unicode, EcLevel, QrCode};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const TICKET_PREFIX: &str = "voyager://v1/";

#[derive(Debug, Error)]
pub enum PairingError {
    #[error("invalid ticket prefix; expected {TICKET_PREFIX}")]
    InvalidPrefix,
    #[error("invalid base64 ticket payload: {0}")]
    InvalidBase64(#[from] base64::DecodeError),
    #[error("invalid json ticket payload: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error("failed to render QR code: {0}")]
    QrRender(String),
}

/// Zero-config pairing ticket exchanged via QR scan between PC Host and Mobile Client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingTicket {
    pub host_name: String,
    pub host_public_key_b64: String,
    pub session_key_b64: String,
    pub lan_hint: String,
    pub udp_port: u16,
    #[serde(default)]
    pub wan_endpoint: Option<String>,
    #[serde(default)]
    pub tailscale_ip: Option<String>,
    pub relay_url: Option<String>,
}

impl PairingTicket {
    pub fn generate(
        host_name: impl Into<String>,
        lan_hint: impl Into<String>,
        udp_port: u16,
        relay_url: Option<String>,
    ) -> (Self, [u8; 32]) {
        let signing = SigningKey::generate(&mut OsRng);
        let pub_bytes = signing.verifying_key().to_bytes();

        let mut session_key = [0u8; 32];
        OsRng.fill_bytes(&mut session_key);

        let ticket = Self {
            host_name: host_name.into(),
            host_public_key_b64: URL_SAFE_NO_PAD.encode(pub_bytes),
            session_key_b64: URL_SAFE_NO_PAD.encode(session_key),
            lan_hint: lan_hint.into(),
            udp_port,
            wan_endpoint: None,
            tailscale_ip: None,
            relay_url,
        };
        (ticket, session_key)
    }

    pub fn with_wan_endpoint(mut self, wan_endpoint: Option<String>) -> Self {
        self.wan_endpoint = wan_endpoint;
        self
    }

    pub fn session_key_bytes(&self) -> Result<[u8; 32], PairingError> {
        let decoded = URL_SAFE_NO_PAD.decode(&self.session_key_b64)?;
        let arr: [u8; 32] = decoded
            .try_into()
            .map_err(|_| PairingError::InvalidPrefix)?;
        Ok(arr)
    }

    pub fn encode_uri(&self) -> Result<String, PairingError> {
        let json = serde_json::to_vec(self)?;
        Ok(format!("{TICKET_PREFIX}{}", URL_SAFE_NO_PAD.encode(json)))
    }

    pub fn decode_uri(uri: &str) -> Result<Self, PairingError> {
        let encoded = uri
            .trim()
            .strip_prefix(TICKET_PREFIX)
            .ok_or(PairingError::InvalidPrefix)?;
        let raw = URL_SAFE_NO_PAD.decode(encoded)?;
        let ticket = serde_json::from_slice(&raw)?;
        Ok(ticket)
    }

    pub fn render_terminal_qr(&self) -> Result<String, PairingError> {
        let uri = self.encode_uri()?;
        let code =
            QrCode::new(uri.as_bytes()).map_err(|e| PairingError::QrRender(e.to_string()))?;
        let rendered = code
            .render::<unicode::Dense1x2>()
            .dark_color(unicode::Dense1x2::Light)
            .light_color(unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build();
        Ok(rendered)
    }

    pub fn render_svg_qr(&self) -> Result<String, PairingError> {
        let uri = self.encode_uri()?;
        // Use EcLevel::L so the QR modules stay large and crisp for fast mobile camera scanning.
        let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::L)
            .map_err(|e| PairingError::QrRender(e.to_string()))?;
        let rendered = code
            .render::<svg::Color>()
            .min_dimensions(280, 280)
            .dark_color(svg::Color("#000000"))
            .light_color(svg::Color("#FFFFFF"))
            .quiet_zone(true)
            .build();
        Ok(rendered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_ticket_round_trip_and_qr() {
        let (ticket, key) = PairingTicket::generate(
            "Voyager-Test-PC",
            "127.0.0.1",
            48900,
            Some("https://relay.voyager-gc.example".into()),
        );
        let uri = ticket.encode_uri().expect("encode uri");
        assert!(uri.starts_with("voyager://v1/"));

        let decoded = PairingTicket::decode_uri(&uri).expect("decode uri");
        assert_eq!(decoded, ticket);
        assert_eq!(decoded.session_key_bytes().expect("session key"), key);

        let qr = decoded.render_terminal_qr().expect("render qr");
        assert!(qr.lines().count() > 10);

        let svg_qr = decoded.render_svg_qr().expect("render svg qr");
        assert!(svg_qr.contains("<svg"));
        assert!(svg_qr.contains("</svg>"));
    }
}
