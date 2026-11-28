use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PeerRole {
    Host = 1,
    Client = 2,
}

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("ciphertext frame too short ({0} bytes)")]
    FrameTooShort(usize),
    #[error("encryption failed")]
    EncryptFailed,
    #[error("authentication tag verification failed")]
    DecryptFailed,
}

/// Single-layer ChaCha20-Poly1305 AEAD session cipher.
/// Replaces double VPN + streaming encryption with one zero-overhead authenticated UDP frame layer.
pub struct SessionCipher {
    cipher: ChaCha20Poly1305,
    role: PeerRole,
    tx_counter: AtomicU64,
}

impl SessionCipher {
    pub fn new(shared_key: [u8; 32], role: PeerRole) -> Self {
        let key = Key::from_slice(&shared_key);
        Self {
            cipher: ChaCha20Poly1305::new(key),
            role,
            tx_counter: AtomicU64::new(1),
        }
    }

    /// Encrypts plaintext into `[role:1][counter:8][ciphertext+tag]`.
    pub fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let seq = self.tx_counter.fetch_add(1, Ordering::Relaxed);
        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[0] = self.role as u8;
        nonce_bytes[4..12].copy_from_slice(&seq.to_le_bytes());

        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(nonce, plaintext)
            .map_err(|_| CryptoError::EncryptFailed)?;

        let mut frame = Vec::with_capacity(9 + ciphertext.len());
        frame.push(self.role as u8);
        frame.extend_from_slice(&seq.to_le_bytes());
        frame.extend_from_slice(&ciphertext);
        Ok(frame)
    }

    /// Authenticates and decrypts an incoming frame from the peer.
    pub fn open(&self, frame: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if frame.len() < 9 + 16 {
            return Err(CryptoError::FrameTooShort(frame.len()));
        }
        let sender_role = frame[0];
        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[0] = sender_role;
        nonce_bytes[4..12].copy_from_slice(&frame[1..9]);

        let nonce = Nonce::from_slice(&nonce_bytes);
        self.cipher
            .decrypt(nonce, &frame[9..])
            .map_err(|_| CryptoError::DecryptFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_client_exchange_authenticated_frames() {
        let key = [0x42u8; 32];
        let host = SessionCipher::new(key, PeerRole::Host);
        let client = SessionCipher::new(key, PeerRole::Client);

        let sealed = client.seal(b"voyager-hello").expect("seal");
        let opened = host.open(&sealed).expect("open");
        assert_eq!(opened, b"voyager-hello");

        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(host.open(&tampered).is_err());
    }
}
