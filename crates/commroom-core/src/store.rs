//! Credential + replay-watermark persistence. Secrets never reach Debug/Display.
use crate::error::{Error, Result};
use crate::signin::Grant;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What `restore()` needs: the gateway origin and the grant for it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    pub origin: String,
    pub grant: Grant,
}

impl std::fmt::Debug for Saved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Saved(<redacted>)")
    }
}

/// Last event seen for one room. `seq` only means something under the same gateway `epoch`
/// (seqs restart when the gateway process restarts), so a bare number would be wrong.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub epoch: String,
    pub seq: u64,
}

/// Stored room id -> mark.
pub type Seqs = BTreeMap<String, Mark>;

pub trait CredentialStore: Send + Sync {
    fn load(&self) -> Result<Option<Saved>>;
    fn save(&self, saved: &Saved) -> Result<()>;
    /// Forget the grant (sign-out). Watermarks stay: they hold no secret.
    fn clear(&self) -> Result<()>;
    fn load_seqs(&self) -> Result<Seqs>;
    fn save_seqs(&self, seqs: &Seqs) -> Result<()>;
}

/// Process-memory store (tests, or a UI that keeps nothing on disk).
#[derive(Default)]
pub struct MemoryStore {
    saved: Mutex<Option<Saved>>,
    seqs: Mutex<Seqs>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialStore for MemoryStore {
    fn load(&self) -> Result<Option<Saved>> {
        Ok(self.saved.lock().unwrap().clone())
    }
    fn save(&self, s: &Saved) -> Result<()> {
        *self.saved.lock().unwrap() = Some(s.clone());
        Ok(())
    }
    fn clear(&self) -> Result<()> {
        *self.saved.lock().unwrap() = None;
        Ok(())
    }
    fn load_seqs(&self) -> Result<Seqs> {
        Ok(self.seqs.lock().unwrap().clone())
    }
    fn save_seqs(&self, s: &Seqs) -> Result<()> {
        *self.seqs.lock().unwrap() = s.clone();
        Ok(())
    }
}

/// Files `grant.json` (0600) and `seqs.json` (0600) in a directory (0700), written atomically:
/// temp file in the same directory, fsync, rename.
/// ponytail: plain file, not the OS keychain. The platform glue can add a keychain-backed store.
pub struct FileStore {
    dir: PathBuf,
}

const GRANT: &str = "grant.json";
const SEQS: &str = "seqs.json";

fn io(e: std::io::Error) -> Error {
    Error::Storage(e.kind().to_string()) // kind only: paths and contents stay out of messages
}

impl FileStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        match std::fs::read(self.dir.join(name)) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|_| Error::Storage("corrupt".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io(e)),
        }
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        use std::io::Write;
        create_dir(&self.dir)?;
        let bytes = serde_json::to_vec(value).map_err(|e| Error::Storage(e.to_string()))?;
        let tmp = self.dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let res = (|| -> std::io::Result<()> {
            let mut f = private_file(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, self.dir.join(name))
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res.map_err(io)
    }
}

#[cfg(unix)]
fn create_dir(p: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p).map_err(io)
}
#[cfg(not(unix))]
fn create_dir(p: &Path) -> Result<()> {
    std::fs::create_dir_all(p).map_err(io)
}

#[cfg(unix)]
fn private_file(p: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)
}
#[cfg(not(unix))]
fn private_file(p: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(p)
}

impl CredentialStore for FileStore {
    fn load(&self) -> Result<Option<Saved>> {
        self.read(GRANT)
    }
    fn save(&self, s: &Saved) -> Result<()> {
        self.write(GRANT, s)
    }
    fn clear(&self) -> Result<()> {
        match std::fs::remove_file(self.dir.join(GRANT)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)),
            _ => Ok(()),
        }
    }
    fn load_seqs(&self) -> Result<Seqs> {
        Ok(self.read(SEQS)?.unwrap_or_default())
    }
    fn save_seqs(&self, s: &Seqs) -> Result<()> {
        self.write(SEQS, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Saved {
        Saved {
            origin: "https://gw.example".into(),
            grant: serde_json::from_value(serde_json::json!({"access_token": "a", "refresh_token": "r", "expires_at": 5, "provider": "p", "user_id": "u"})).unwrap(),
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("commroom-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn file_store_roundtrip_private_and_atomic() {
        let dir = tmp("rt");
        let s = FileStore::new(dir.join("sub"));
        assert!(s.load().unwrap().is_none());
        s.save(&saved()).unwrap();
        let mut seqs = Seqs::new();
        seqs.insert("room".into(), Mark { epoch: "e1".into(), seq: 9 });
        s.save_seqs(&seqs).unwrap();
        assert_eq!(s.load().unwrap().unwrap().grant.refresh_token, "r");
        assert_eq!(s.load_seqs().unwrap(), seqs);
        // overwrite leaves no temp file behind
        s.save(&saved()).unwrap();
        let names: Vec<_> = std::fs::read_dir(dir.join("sub")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for n in [GRANT, SEQS] {
                assert_eq!(std::fs::metadata(dir.join("sub").join(n)).unwrap().permissions().mode() & 0o777, 0o600);
            }
            assert_eq!(std::fs::metadata(dir.join("sub")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        s.clear().unwrap();
        s.clear().unwrap();
        assert!(s.load().unwrap().is_none());
        assert_eq!(s.load_seqs().unwrap(), seqs, "clear keeps watermarks");
        std::fs::write(dir.join("sub").join(GRANT), b"{nope").unwrap();
        assert_eq!(s.load().unwrap_err(), Error::Storage("corrupt".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_store_roundtrip_and_redacted_debug() {
        let m = MemoryStore::new();
        m.save(&saved()).unwrap();
        assert!(!format!("{:?}", m.load().unwrap().unwrap()).contains("\"r\""));
        m.clear().unwrap();
        assert!(m.load().unwrap().is_none());
    }
}
