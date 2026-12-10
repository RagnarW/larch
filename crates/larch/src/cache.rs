//! The cache of facts, in a folder. Entries are keyed by blob ID, so one folder can serve all repositories.

use larch_core::Cache;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct DirCache {
    dir: PathBuf,
    next: AtomicU64,
}

impl DirCache {
    /// `LARCH_CACHE`, or `~/.cache/larch`. `None` when neither is known.
    pub fn from_env() -> Option<Self> {
        let dir = match std::env::var_os("LARCH_CACHE") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".cache").join("larch"),
        };
        Some(Self { dir, next: AtomicU64::new(0) })
    }
}

impl Cache for DirCache {
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(key)).ok()
    }

    /// Writes to a file of its own, then renames it, so a reader never sees half an entry. A failure is not an
    /// error: the entry is made again next time.
    fn put(&self, key: &str, value: &[u8]) {
        let path = self.dir.join(key);
        let Some(parent) = path.parent() else { return };
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".tmp-{}-{n}", std::process::id()));
        let written = std::fs::create_dir_all(parent).and_then(|_| std::fs::write(&temp, value));
        if written.and_then(|_| std::fs::rename(&temp, &path)).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    }
}
