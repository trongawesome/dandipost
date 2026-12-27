//! The sync key: random bytes every computer of a synced workspace has in
//! its keychain and Cloudflare never sees. Everything synced is sealed with
//! it (AES-256-GCM) before it leaves the computer.
//!
//! It has two halves. One seals, and is replaced when a computer is removed.
//! The other makes the names records go by at the relay, and stays: what was
//! claimed or done under a name can't happen again because of a new key.

use std::fmt;
use std::io::{Read, Write};
use std::path::Path;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::error::{Error, Result};

/// The key's name in the workspace's secret store.
pub const SYNC_KEY_NAME: &str = "sync-key";

const NONCE_LEN: usize = 12;
/// A sealed file is a random salt, then its chunks, each with its tag.
const SALT_LEN: usize = 32;
const FILE_CHUNK: usize = 1024 * 1024;
const TAG_LEN: usize = 16;

#[derive(Clone, PartialEq, Eq)]
pub struct SyncKey {
    seal: [u8; 32],
    names: [u8; 32],
}

impl fmt::Debug for SyncKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncKey(hidden)")
    }
}

impl SyncKey {
    pub fn generate() -> Self {
        Self {
            seal: Aes256Gcm::generate_key(OsRng).into(),
            names: Aes256Gcm::generate_key(OsRng).into(),
        }
    }

    /// The key after a computer was removed: opens nothing sealed before,
    /// and gives everything the same name.
    #[must_use]
    pub fn renewed(&self) -> Self {
        Self {
            seal: Aes256Gcm::generate_key(OsRng).into(),
            names: self.names,
        }
    }

    /// The key as text, for the keychain and the pairing code.
    pub fn to_text(&self) -> String {
        URL_SAFE_NO_PAD.encode([self.seal, self.names].concat())
    }

    pub fn from_text(s: &str) -> Result<Self> {
        let halves = |b: Vec<u8>| {
            let (seal, names) = b.split_at_checked(32)?;
            Some(Self {
                seal: seal.try_into().ok()?,
                names: names.try_into().ok()?,
            })
        };
        URL_SAFE_NO_PAD
            .decode(s)
            .ok()
            .and_then(halves)
            .ok_or_else(|| Error::Invalid("this is not a sync key".into()))
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.seal))
    }

    /// The key that seals names only.
    fn for_names(&self) -> Self {
        Self {
            seal: crate::media_host::hmac_sha256(&self.names, b"posta-names"),
            names: self.names,
        }
    }

    /// Seals which post a claim is about: ids and a time, never text. Every
    /// key of the workspace opens it, so claims outlive a new key.
    pub fn seal_name(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        self.for_names().seal(context, plain)
    }

    pub fn open_name(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        self.for_names().open(context, sealed)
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

    /// A name for `what` that only holders of a key of the workspace can make or
    /// recognise (HMAC-SHA256, 128 bits of it).
    pub fn blind(&self, what: &str) -> String {
        let mac =
            crate::media_host::hmac_sha256(&self.names, format!("posta-id\n{what}").as_bytes());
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

    /// Encrypts the file `from` into `to`, a chunk at a time (a video can be
    /// 1 GB). Every file has a key of its own, made from the sync key and a
    /// random salt, so chunks can be numbered instead of having random
    /// nonces. The last chunk is marked: a file cut short doesn't open.
    pub fn seal_file(&self, context: &str, from: &Path, to: &Path) -> std::io::Result<()> {
        let salt: [u8; SALT_LEN] = Aes256Gcm::generate_key(OsRng).into();
        let cipher = self.file_cipher(&salt);
        let mut input = std::fs::File::open(from)?;
        let mut out = std::io::BufWriter::new(std::fs::File::create(to)?);
        out.write_all(&salt)?;
        chunks(&mut input, FILE_CHUNK, |n, last, chunk| {
            let payload = Payload {
                msg: chunk,
                aad: context.as_bytes(),
            };
            let sealed = cipher
                .encrypt(&chunk_nonce(n, last), payload)
                .map_err(|_| std::io::Error::other("could not encrypt the file"))?;
            out.write_all(&sealed)
        })?;
        out.into_inner()
            .map_err(std::io::IntoInnerError::into_error)?
            .sync_all()
    }

    /// Decrypts what [`Self::seal_file`] wrote. An error leaves part of the
    /// file in `to`.
    pub fn open_file(&self, context: &str, from: &Path, to: &Path) -> std::io::Result<()> {
        let refused = || std::io::Error::other("the synced file can't be opened");
        let mut input = std::fs::File::open(from)?;
        let mut salt = [0; SALT_LEN];
        input.read_exact(&mut salt).map_err(|_| refused())?;
        let cipher = self.file_cipher(&salt);
        let mut out = std::io::BufWriter::new(std::fs::File::create(to)?);
        chunks(&mut input, FILE_CHUNK + TAG_LEN, |n, last, chunk| {
            let payload = Payload {
                msg: chunk,
                aad: context.as_bytes(),
            };
            let plain = cipher
                .decrypt(&chunk_nonce(n, last), payload)
                .map_err(|_| refused())?;
            out.write_all(&plain)
        })?;
        out.into_inner()
            .map_err(std::io::IntoInnerError::into_error)?
            .sync_all()
    }

    fn file_cipher(&self, salt: &[u8]) -> Aes256Gcm {
        let key = crate::media_host::hmac_sha256(&self.seal, &[b"posta-file\n", salt].concat());
        Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key))
    }
}

fn chunk_nonce(n: u64, last: bool) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut nonce = [0; NONCE_LEN];
    nonce[0] = last.into();
    nonce[4..].copy_from_slice(&n.to_be_bytes());
    nonce.into()
}

/// Calls `f` with each `size` bytes of `input`: its number, whether it is
/// the last, and the bytes. An empty input is one empty chunk.
fn chunks(
    input: &mut impl Read,
    size: usize,
    mut f: impl FnMut(u64, bool, &[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut read = || -> std::io::Result<Vec<u8>> {
        let mut v = Vec::with_capacity(size);
        input.by_ref().take(size as u64).read_to_end(&mut v)?;
        Ok(v)
    };
    let mut chunk = read()?;
    for n in 0.. {
        let next = if chunk.len() < size { vec![] } else { read()? };
        let last = next.is_empty();
        f(n, last, &chunk)?;
        if last {
            break;
        }
        chunk = next;
    }
    Ok(())
}

#[cfg(test)]
mod file_tests {
    use super::*;

    #[test]
    fn a_sealed_file_opens_only_whole_and_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        let key = SyncKey::generate();
        for len in [0, 1, FILE_CHUNK, FILE_CHUNK + 1, 3 * FILE_CHUNK] {
            let plain: Vec<u8> = (0..len).map(|i| (i / 7) as u8).collect();
            std::fs::write(at("plain"), &plain).unwrap();
            key.seal_file("a", &at("plain"), &at("sealed")).unwrap();
            key.open_file("a", &at("sealed"), &at("back")).unwrap();
            assert!(std::fs::read(at("back")).unwrap() == plain, "{len} bytes");
        }
        let sealed = std::fs::read(at("sealed")).unwrap();
        let refused = |what: &str, bytes: &[u8], key: &SyncKey, context: &str| {
            std::fs::write(at("bad"), bytes).unwrap();
            let r = key.open_file(context, &at("bad"), &at("back"));
            assert!(r.is_err(), "{what}");
        };
        let chunk = FILE_CHUNK + TAG_LEN;
        refused("another key", &sealed, &SyncKey::generate(), "a");
        refused("another file's name", &sealed, &key, "b");
        refused("cut short", &sealed[..SALT_LEN + 2 * chunk], &key, "a");
        refused("nothing", &[], &key, "a");
        let mut swapped = sealed[..SALT_LEN].to_vec();
        swapped.extend(&sealed[SALT_LEN + chunk..SALT_LEN + 2 * chunk]);
        swapped.extend(&sealed[SALT_LEN..SALT_LEN + chunk]);
        swapped.extend(&sealed[SALT_LEN + 2 * chunk..]);
        refused("chunks swapped", &swapped, &key, "a");
    }
}
