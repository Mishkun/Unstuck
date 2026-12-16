use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// A disposable, user-private copy of the last complete service snapshot.
/// Different workspaces and source configurations must never share queue data.
pub(super) struct QueueCache(PrivateCache);

pub(super) struct PrivateCache(PathBuf);

#[derive(Serialize, Deserialize)]
pub(super) struct SavedQueue {
    pub at: DateTime<Local>,
    pub snapshot: Value,
}

#[derive(Serialize, Deserialize)]
pub(super) struct SavedSelection {
    pub id: String,
    pub kind: SelectionKind,
}

#[derive(Serialize, Deserialize)]
pub(super) enum SelectionKind {
    Message,
    Form,
    Permission,
}

impl SavedQueue {
    pub fn read(path: &Path) -> io::Result<Self> {
        read_json::<Self>(path)?.validate()
    }

    fn validate(self) -> io::Result<Self> {
        for key in ["messages", "forms", "triage"] {
            if !self.snapshot[key]
                .as_array()
                .is_some_and(|rows| rows.iter().all(Value::is_object))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("snapshot.{key} must be an array of objects"),
                ));
            }
        }
        Ok(self)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

impl QueueCache {
    pub fn configured() -> Option<Self> {
        // v1 snapshots can contain legacy handoff notices without their guard
        // identities. Rebuild once from the owning services before displaying them.
        PrivateCache::configured("queue-v2").map(Self)
    }

    pub fn load(&self) -> Option<SavedQueue> {
        self.0.load::<SavedQueue>()?.validate().ok()
    }

    pub fn save(&self, snapshot: &Value, at: DateTime<Local>) -> io::Result<()> {
        self.0
            .save(&serde_json::json!({"at":at.to_rfc3339(),"snapshot":snapshot}))
    }
}

impl PrivateCache {
    pub fn preferences(kind: &str) -> Option<Self> {
        let home = PathBuf::from(env::var_os("HOME")?);
        let root = fs::canonicalize(env::var_os("INBOX_PROJECT_ROOT")?).ok()?;
        let directory = home.join("Library/Application Support")
            .join(opencode_inbox::instance::id()).join("Preferences");
        // Host identity is already part of each key. Adding another host must
        // not discard the user's choices for existing sessions.
        Some(Self::scoped(&directory, kind, &root, &[]))
    }

    pub fn configured(kind: &str) -> Option<Self> {
        let home = PathBuf::from(env::var_os("HOME")?);
        let root = fs::canonicalize(env::var_os("INBOX_PROJECT_ROOT")?).ok()?;
        let config = env::var_os("ASYNC_INBOX_SOURCES_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("opencode/async-inbox-sources.json")
            });
        let sources = match fs::read(config) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return None,
        };
        let directory = home
            .join("Library/Caches")
            .join(opencode_inbox::instance::id());
        Some(Self::scoped(&directory, kind, &root, &sources))
    }

    fn scoped(directory: &Path, kind: &str, root: &Path, sources: &[u8]) -> Self {
        let mut scope = blake3::Hasher::new();
        scope.update(root.as_os_str().as_encoded_bytes());
        scope.update(b"\0");
        scope.update(sources);
        Self(directory.join(format!("{kind}-{}.json", scope.finalize().to_hex())))
    }

    pub fn load<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        let dir = fs::symlink_metadata(self.0.parent()?).ok()?;
        let file = fs::symlink_metadata(&self.0).ok()?;
        if !dir.is_dir()
            || !file.is_file()
            || (dir.permissions().mode() | file.permissions().mode()) & 0o077 != 0
        {
            return None;
        }
        read_json(&self.0).ok()
    }

    pub fn save(&self, snapshot: &impl Serialize) -> io::Result<()> {
        let dir = self.0.parent().unwrap_or(Path::new("."));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let metadata = fs::symlink_metadata(dir)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("Snapshot cache directory is not private"));
        }
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(file.as_file_mut(), snapshot)?;
        file.persist(&self.0)?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn at(path: PathBuf) -> Self {
        Self(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_private_complete_snapshots_and_rejects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/queue.json");
        let cache = QueueCache(PrivateCache::at(path.clone()));
        assert!(cache.load().is_none());
        let data = serde_json::json!({"messages":[{"messageID":"m"}],"forms":[],"triage":[]});
        cache.save(&data, Local::now()).unwrap();
        assert_eq!(cache.load().unwrap().snapshot, data);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::write(&path, b"not JSON").unwrap();
        assert!(cache.load().is_none());
    }

    #[test]
    fn workspace_source_config_and_snapshot_kind_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path().join("private");
        let cache =
            |kind, root, sources| PrivateCache::scoped(&directory, kind, Path::new(root), sources);
        let snapshot = serde_json::json!({"private":"contents"});
        let projects = "projects-v1";
        cache(projects, "/a", b"one").save(&snapshot).unwrap();
        assert_eq!(
            cache(projects, "/a", b"one").load::<Value>(),
            Some(snapshot)
        );
        assert!(cache(projects, "/b", b"one").load::<Value>().is_none());
        assert!(cache(projects, "/a", b"two").load::<Value>().is_none());
        assert!(cache("queue-v1", "/a", b"one").load::<Value>().is_none());
    }
}
