//! The sync key: 32 random bytes every computer of a synced workspace has
//! in its keychain and Cloudflare never sees. Everything synced is sealed
//! with it (AES-256-GCM) before it leaves the computer.

use std::fmt;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::error::{Error, Result};

/// The key's name in the workspace's secret store.
pub const SYNC_KEY_NAME: &str = "sync-key";

const NONCE_LEN: usize = 12;

#[derive(Clone, PartialEq, Eq)]
pub struct SyncKey([u8; 32]);

impl fmt::Debug for SyncKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncKey(hidden)")
    }
}

impl SyncKey {
    pub fn generate() -> Self {
        Self(Aes256Gcm::generate_key(OsRng).into())
    }

    /// The key as text, for the keychain and the pairing code.
    pub fn to_text(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    pub fn from_text(s: &str) -> Result<Self> {
        URL_SAFE_NO_PAD
            .decode(s)
            .ok()
            .and_then(|b| b.try_into().ok())
            .map(Self)
            .ok_or_else(|| Error::Invalid("this is not a sync key".into()))
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.0))
    }

    /// Encrypts `plain`: a random nonce, then the ciphertext. `context` says
    /// what it is (a record's kind, id and stamp); it isn't stored, and
    /// opening needs the same one, so the relay's storage can't pass one
    /// record off as another or an old version as a new one.
    pub fn seal(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let payload = Payload {
            msg: plain,
            aad: context.as_bytes(),
        };
        let sealed = self
            .cipher()
            .encrypt(&nonce, payload)
            .expect("AES-GCM only refuses input over 64 GB");
        [nonce.as_slice(), &sealed].concat()
    }

    /// A name for `what` that only holders of the key can make or
    /// recognise (HMAC-SHA256, 128 bits of it).
    pub fn blind(&self, what: &str) -> String {
        let mac = crate::media_host::hmac_sha256(&self.0, format!("posta-id\n{what}").as_bytes());
        hex::encode(&mac[..16])
    }

    pub fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let refused = || {
            Error::Invalid("this synced data can't be opened with this workspace's sync key".into())
        };
        let (nonce, body) = sealed.split_at_checked(NONCE_LEN).ok_or_else(refused)?;
        let payload = Payload {
            msg: body,
            aad: context.as_bytes(),
        };
        self.cipher()
            .decrypt(Nonce::from_slice(nonce), payload)
            .map_err(|_| refused())
    }
}
