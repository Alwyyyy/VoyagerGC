use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{Key, Tag, XChaCha20Poly1305, XNonce};
use rand::{rngs::OsRng, RngCore};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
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
    #[error("duplicate or stale encrypted frame")]
    Replay,
    #[error("authentication tag verification failed")]
    DecryptFailed,
}

const FRAME_VERSION: u8 = 2;
const HEADER_LEN: usize = 26;
const TAG_LEN: usize = 16;
const REPLAY_WINDOW: usize = 8192;
const MAX_SENDERS: usize = 64;

struct ReplayWindow {
    highest: u64,
    seen: Vec<u64>,
}

impl ReplayWindow {
    fn accept(&mut self, seq: u64) -> bool {
        if self.highest.saturating_sub(seq) >= REPLAY_WINDOW as u64 {
            return false;
        }
        let slot = seq as usize % REPLAY_WINDOW;
        if self.seen[slot] == seq {
            return false;
        }
        self.seen[slot] = seq;
        self.highest = self.highest.max(seq);
        true
    }
}

/// Each sender instance gets a fresh 128-bit random nonce prefix, even when reusing a pairing key.
pub struct SessionCipher {
    cipher: XChaCha20Poly1305,
    role: PeerRole,
    nonce_prefix: [u8; 16],
    tx_counter: AtomicU64,
    received: Mutex<HashMap<[u8; 16], ReplayWindow>>,
}

impl SessionCipher {
    pub fn new(shared_key: [u8; 32], role: PeerRole) -> Self {
        let mut nonce_prefix = [0u8; 16];
        OsRng.fill_bytes(&mut nonce_prefix);
        Self {
            cipher: XChaCha20Poly1305::new(Key::from_slice(&shared_key)),
            role,
            nonce_prefix,
            tx_counter: AtomicU64::new(0),
            received: Mutex::new(HashMap::new()),
        }
    }

    pub fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut frame = Vec::with_capacity(HEADER_LEN + plaintext.len() + TAG_LEN);
        self.seal_into(&mut frame, |frame| {
            frame.extend_from_slice(plaintext);
            Ok(())
        })?;
        Ok(frame)
    }

    pub(crate) fn seal_into<E: From<CryptoError>>(
        &self,
        frame: &mut Vec<u8>,
        encode: impl FnOnce(&mut Vec<u8>) -> Result<(), E>,
    ) -> Result<(), E> {
        frame.clear();
        let mut seq = self.tx_counter.load(Ordering::Relaxed);
        loop {
            let next = seq.checked_add(1).ok_or(CryptoError::EncryptFailed)?;
            match self.tx_counter.compare_exchange_weak(
                seq,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => seq = actual,
            }
        }
        frame.extend_from_slice(&[FRAME_VERSION, self.role as u8]);
        frame.extend_from_slice(&self.nonce_prefix);
        frame.extend_from_slice(&seq.to_le_bytes());
        encode(frame)?;
        let (header, data) = frame.split_at_mut(HEADER_LEN);
        let tag = self
            .cipher
            .encrypt_in_place_detached(XNonce::from_slice(&header[2..]), header, data)
            .map_err(|_| CryptoError::EncryptFailed)?;
        frame.extend_from_slice(&tag);
        Ok(())
    }

    pub fn open(&self, frame: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if frame.len() < HEADER_LEN + TAG_LEN {
            return Err(CryptoError::FrameTooShort(frame.len()));
        }
        let (header, sealed) = frame.split_at(HEADER_LEN);
        let (data, tag) = sealed.split_at(sealed.len() - TAG_LEN);
        let mut plaintext = data.to_vec();
        self.decrypt(header, &mut plaintext, tag)?;
        Ok(plaintext)
    }

    pub(crate) fn open_in_place<'a>(&self, frame: &'a mut [u8]) -> Result<&'a [u8], CryptoError> {
        if frame.len() < HEADER_LEN + TAG_LEN {
            return Err(CryptoError::FrameTooShort(frame.len()));
        }
        let (header, sealed) = frame.split_at_mut(HEADER_LEN);
        let (data, tag) = sealed.split_at_mut(sealed.len() - TAG_LEN);
        self.decrypt(header, data, tag)?;
        Ok(data)
    }

    fn decrypt(&self, header: &[u8], data: &mut [u8], tag: &[u8]) -> Result<(), CryptoError> {
        let peer = match self.role {
            PeerRole::Host => PeerRole::Client,
            PeerRole::Client => PeerRole::Host,
        };
        if header[..2] != [FRAME_VERSION, peer as u8] {
            return Err(CryptoError::DecryptFailed);
        }
        self.cipher
            .decrypt_in_place_detached(
                XNonce::from_slice(&header[2..]),
                header,
                data,
                Tag::from_slice(tag),
            )
            .map_err(|_| CryptoError::DecryptFailed)?;
        let prefix: [u8; 16] = header[2..18].try_into().expect("fixed header field");
        let seq = u64::from_le_bytes(header[18..26].try_into().expect("fixed header field"));
        let mut received = self
            .received
            .lock()
            .map_err(|_| CryptoError::DecryptFailed)?;
        if received.len() >= MAX_SENDERS && !received.contains_key(&prefix) {
            // Pairing usually has only a handful of clients. Bound receive state across restarts.
            if let Some(&old) = received.keys().next() {
                received.remove(&old);
            }
        }
        let window = received.entry(prefix).or_insert_with(|| ReplayWindow {
            highest: seq,
            seen: vec![u64::MAX; REPLAY_WINDOW],
        });
        if !window.accept(seq) {
            return Err(CryptoError::Replay);
        }
        Ok(())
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
        assert!(client.open(&sealed).is_err());
        assert!(matches!(host.open(&sealed), Err(CryptoError::Replay)));

        let earlier = client.seal(b"earlier").expect("seal");
        let later = client.seal(b"later").expect("seal");
        assert_eq!(host.open(&later).unwrap(), b"later");
        assert_eq!(host.open(&earlier).unwrap(), b"earlier");
        assert!(matches!(host.open(&earlier), Err(CryptoError::Replay)));

        let restarted = SessionCipher::new(key, PeerRole::Client);
        let after_restart = restarted.seal(b"voyager-hello").expect("seal");
        assert_ne!(&sealed[2..18], &after_restart[2..18]);
        assert_eq!(host.open(&after_restart).expect("open"), b"voyager-hello");

        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(host.open(&tampered).is_err());
    }
}
