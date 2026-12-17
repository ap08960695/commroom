//! OS keychain / secret-service credential store. Only this crate depends on `keyring`.
//!
//! The grant (tokens) lives in the keychain under service [`SERVICE`]. Replay watermarks hold no
//! secret and change often, so they stay in a private file next to the app's other data.
use commroom_core::store::{CredentialStore, FileStore, Saved, Seqs};
use commroom_core::{Error, Result};
use keyring::Entry;
use std::path::PathBuf;
use std::sync::Arc;

pub const SERVICE: &str = "io.github.ap08960695.commroom";
const GRANT: &str = "grant";

pub struct KeychainStore {
    grant: Entry,
    files: FileStore,
}

/// Error text names the kind only: no platform message, no secret.
fn kc(e: keyring::Error) -> Error {
    Error::Storage(
        match e {
            keyring::Error::PlatformFailure(_) => "keychain failure",
            keyring::Error::NoStorageAccess(_) => "keychain locked or unavailable",
            keyring::Error::BadEncoding(_) | keyring::Error::TooLong(..) | keyring::Error::Invalid(..) => "keychain value rejected",
            _ => "keychain error",
        }
        .into(),
    )
}

impl KeychainStore {
    /// Keychain store; `dir` holds the non-secret watermark file. Errors when no backend is usable.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        Self::with_entry(Entry::new(SERVICE, GRANT).map_err(kc)?, dir)
    }

    /// Probe the entry once so an unusable backend fails here, not on first save.
    fn with_entry(grant: Entry, dir: impl Into<PathBuf>) -> Result<Self> {
        match grant.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(Self { grant, files: FileStore::new(dir) }),
            Err(e) => Err(kc(e)),
        }
    }

    /// Keychain if it works, else the 0600 file store (headless box, no secret service) with a log line.
    pub fn open_or_file(dir: impl Into<PathBuf>) -> Arc<dyn CredentialStore> {
        let dir = dir.into();
        match Self::new(dir.clone()) {
            Ok(k) => Arc::new(k),
            Err(e) => fall_back(e, dir),
        }
    }

    #[cfg(test)]
    fn open_with(entry: Entry, dir: impl Into<PathBuf>) -> Arc<dyn CredentialStore> {
        let dir = dir.into();
        match Self::with_entry(entry, dir.clone()) {
            Ok(k) => Arc::new(k),
            Err(e) => fall_back(e, dir),
        }
    }
}

fn fall_back(e: Error, dir: PathBuf) -> Arc<dyn CredentialStore> {
    tracing::warn!("no usable OS keychain ({e}); credentials are kept in a private file instead");
    Arc::new(FileStore::new(dir))
}

impl CredentialStore for KeychainStore {
    fn load(&self) -> Result<Option<Saved>> {
        match self.grant.get_password() {
            Ok(s) => serde_json::from_str(&s).map(Some).map_err(|_| Error::Storage("corrupt".into())),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(kc(e)),
        }
    }
    fn save(&self, saved: &Saved) -> Result<()> {
        let json = serde_json::to_string(saved).map_err(|_| Error::Storage("encode".into()))?;
        self.grant.set_password(&json).map_err(kc)
    }
    fn clear(&self) -> Result<()> {
        match self.grant.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(kc(e)),
        }
    }
    fn load_seqs(&self) -> Result<Seqs> {
        self.files.load_seqs()
    }
    fn save_seqs(&self, s: &Seqs) -> Result<()> {
        self.files.save_seqs(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use commroom_core::store::Mark;
    use keyring::mock::MockCredential;

    fn saved(rt: &str) -> Saved {
        Saved {
            origin: "https://gw.example".into(),
            grant: serde_json::from_value(serde_json::json!({"access_token": "a", "refresh_token": rt, "expires_at": 5, "provider": "p", "user_id": "u"})).unwrap(),
        }
    }
    fn mock() -> Entry {
        Entry::new_with_credential(Box::new(MockCredential::default()))
    }
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("commroom-secrets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn roundtrip_clear_and_seqs_outside_the_keychain() {
        let dir = tmp("rt");
        let k = KeychainStore::with_entry(mock(), &dir).unwrap();
        assert!(k.load().unwrap().is_none());
        k.save(&saved("r1")).unwrap();
        k.save(&saved("r2")).unwrap();
        assert_eq!(k.load().unwrap().unwrap().grant.refresh_token, "r2");
        let mut seqs = Seqs::new();
        seqs.insert("room".into(), Mark { epoch: "e".into(), seq: 3 });
        k.save_seqs(&seqs).unwrap();
        assert_eq!(k.load_seqs().unwrap(), seqs);
        // the grant never touches the disk
        let on_disk: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(on_disk, vec!["seqs.json".to_string()]);
        k.clear().unwrap();
        k.clear().unwrap();
        assert!(k.load().unwrap().is_none());
        assert_eq!(k.load_seqs().unwrap(), seqs, "clear keeps watermarks");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_value_and_backend_errors_name_no_secret() {
        let entry = mock();
        entry.set_password("{nope").unwrap();
        let k = KeychainStore::with_entry(entry, tmp("bad")).unwrap();
        assert_eq!(k.load().unwrap_err(), Error::Storage("corrupt".into()));
        let e = kc(keyring::Error::PlatformFailure("secret-token-123 at /home/x".into()));
        assert!(!e.to_string().contains("secret") && !e.to_string().contains("/home"));
    }

    fn broken(e: keyring::Error) -> Entry {
        let c = MockCredential::default();
        c.set_error(e);
        Entry::new_with_credential(Box::new(c))
    }

    #[test]
    fn falls_back_to_file_store_when_the_backend_is_unusable() {
        let dir = tmp("fb");
        assert!(KeychainStore::with_entry(broken(keyring::Error::PlatformFailure("x".into())), &dir).is_err());
        let s = KeychainStore::open_with(broken(keyring::Error::NoStorageAccess("no secret service".into())), &dir);
        s.save(&saved("r1")).unwrap();
        assert!(dir.join("grant.json").exists(), "grant went to the file store");
        assert_eq!(s.load().unwrap().unwrap().grant.refresh_token, "r1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn working_backend_is_used_by_open_with() {
        let dir = tmp("ok");
        let s = KeychainStore::open_with(mock(), &dir);
        s.save(&saved("r1")).unwrap();
        assert!(!dir.join("grant.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
