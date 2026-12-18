// The current GitHub credential is always required, even on a cache hit.
// Keep prompts and generated messages out of the cache.
use std::io::{Read, Write};
use std::path::PathBuf;

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::hmac;
use serde::{Serialize, de::DeserializeOwned};

pub struct Cache {
    root: PathBuf,
    key: RandomizedNonceKey,
}

impl Cache {
    pub fn new(oauth: &str) -> Option<Self> {
        if std::env::var_os("GCM_NO_CACHE").is_some() {
            return None;
        }
        Self::at(dirs::cache_dir()?.join("gcm"), oauth)
    }

    fn at(root: PathBuf, oauth: &str) -> Option<Self> {
        let secret = hmac::Key::new(hmac::HMAC_SHA256, oauth.as_bytes());
        let material = hmac::sign(&secret, b"gcm copilot cache v1");
        let key = RandomizedNonceKey::new(&AES_256_GCM, material.as_ref()).ok()?;
        Some(Self { root, key })
    }

    pub fn read<T: DeserializeOwned>(&self, name: &str, now: u64) -> Option<T> {
        let file = crate::worktree::open_regular(&self.root, name.as_ref()).ok()??;
        let mut bytes = Vec::new();
        file.take(2_000_000).read_to_end(&mut bytes).ok()?;
        let (nonce, body) = bytes.split_at_mut_checked(12)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let data = self
            .key
            .open_in_place(nonce, Aad::from(name.as_bytes()), body)
            .ok()?;
        let (expires, value): (u64, T) = serde_json::from_slice(data).ok()?;
        (expires > now).then_some(value)
    }

    pub fn write(&self, name: &str, expires: u64, value: &impl Serialize) -> Option<()> {
        let mut data = serde_json::to_vec(&(expires, value)).ok()?;
        let nonce = self
            .key
            .seal_in_place_append_tag(Aad::from(name.as_bytes()), &mut data)
            .ok()?;
        std::fs::create_dir_all(&self.root).ok()?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root).ok()?;
        file.write_all(nonce.as_ref()).ok()?;
        file.write_all(&data).ok()?;
        file.persist(self.root.join(name)).ok()?;
        Some(())
    }

    pub fn clear() -> std::io::Result<()> {
        if let Some(dir) = dirs::cache_dir() {
            for name in ["session", "models"] {
                match std::fs::remove_file(dir.join("gcm").join(name)) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(())
    }

    pub fn invalidate(&self) {
        let _ = std::fs::remove_file(self.root.join("session"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_credentials_can_reuse_unexpired_entries() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path().to_owned(), "test credential").unwrap();
        let other = Cache::at(dir.path().to_owned(), "unrelated").unwrap();
        cache.write("session", 100, &"example token").unwrap();
        let data = std::fs::read(dir.path().join("session")).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("example token"));
        assert_eq!(
            cache.read::<String>("session", 99).unwrap(),
            "example token"
        );
        assert!(cache.read::<String>("session", 100).is_none());
        assert!(other.read::<String>("session", 90).is_none());
        std::fs::write(dir.path().join("models"), data).unwrap();
        assert!(cache.read::<String>("models", 90).is_none());
        cache.invalidate();
        assert!(cache.read::<String>("session", 90).is_none());
    }
}
