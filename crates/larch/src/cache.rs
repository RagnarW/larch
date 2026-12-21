//! The cache of facts, in a folder. Entries are keyed by blob ID, so one folder can serve all repositories.
//!
//! One thread writes the entries: a `put` hands its entry over and returns. A parse of a large tree puts tens of
//! thousands of entries, and the file system lets the writes of many threads (a file of its own, then a rename) run
//! nearly one at a time: the parse threads waited for it more than they parsed (measured: 21,000 files, the parse
//! step 16 to 21 s with the writes in the parse threads). An entry that is not written yet is a miss, and is made again:
//! the cache is only a cache. Dropping the cache waits until all entries are written, so a command that ends writes
//! them all. A process that ends with `exit` (the live server) loses the entries that wait; a write that it stops
//! leaves a temporary file, which a later writer removes.

use larch_core::Cache;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

/// Numbers the temporary files of this process: two caches on one folder never write the same temporary file.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A temporary file older than this was left by a process that stopped while it wrote.
const LEFT: Duration = Duration::from_secs(3600);

pub struct DirCache {
    dir: PathBuf,
    /// To the writer thread. None after the drop has begun.
    writer: Option<Sender<(String, Vec<u8>)>>,
    thread: Option<JoinHandle<()>>,
}

impl DirCache {
    /// `LARCH_CACHE`, or `~/.cache/larch`. `None` when neither is known.
    pub fn from_env() -> Option<Self> {
        let dir = match std::env::var_os("LARCH_CACHE") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".cache").join("larch"),
        };
        Some(Self::at(dir))
    }

    fn at(dir: PathBuf) -> Self {
        let (writer, entries) = mpsc::channel::<(String, Vec<u8>)>();
        let root = dir.clone();
        let thread = std::thread::spawn(move || {
            remove_left(&root);
            let mut made: HashSet<PathBuf> = HashSet::new();
            for (key, value) in entries {
                write(&root, &key, &value, &mut made);
            }
        });
        Self { dir, writer: Some(writer), thread: Some(thread) }
    }
}

/// Removes the temporary files that are older than [`LEFT`], where the writes go: `{version}/{ab}/.tmp-{pid}-{n}`.
/// Only that layout: the version folder is a name, a `-` and digits (`java-3`), the next folder two hex digits, the
/// file `.tmp-` and two numbers. `LARCH_CACHE` can name any folder (a home folder), and no file of the user that only
/// looks like a temporary file may go. It runs in the writer thread before the first write, so no caller waits for it.
fn remove_left(root: &Path) {
    let old = |path: &Path| {
        std::fs::symlink_metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age > LEFT))
    };
    // The folders in `dir` (not links to folders) whose names `fits`.
    let folders = |dir: &Path, fits: &dyn Fn(&str) -> bool| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_str().is_some_and(fits))
            .map(|e| e.path())
            .collect()
    };
    for version in folders(root, &version_name) {
        for dir in folders(&version, &|name| name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())) {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let is_file = entry.file_type().is_ok_and(|t| t.is_file());
                if is_file && entry.file_name().to_str().is_some_and(temp_name) && old(&entry.path()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// `java-3`: a name of letters, a `-`, and digits.
fn version_name(name: &str) -> bool {
    name.split_once('-').is_some_and(|(kind, n)| {
        !kind.is_empty()
            && kind.bytes().all(|b| b.is_ascii_lowercase())
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// `.tmp-123-45`: the name of a temporary file of [`write`].
fn temp_name(name: &str) -> bool {
    name.strip_prefix(".tmp-").and_then(|rest| rest.split_once('-')).is_some_and(|(pid, n)| {
        [pid, n].iter().all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Writes one entry to a file of its own, then renames it, so a reader never sees half an entry. A failure is not an
/// error: the entry is made again next time. `made`: the folders made so far, so each is made once.
fn write(root: &Path, key: &str, value: &[u8], made: &mut HashSet<PathBuf>) {
    let path = root.join(key);
    let Some(parent) = path.parent() else { return };
    if !made.contains(parent) {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        made.insert(parent.to_path_buf());
    }
    let temp = parent.join(format!(".tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&temp, value).and_then(|_| std::fs::rename(&temp, &path)).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}

impl Cache for DirCache {
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(key)).ok()
    }

    fn put(&self, key: &str, value: &[u8]) {
        if let Some(writer) = &self.writer {
            let _ = writer.send((key.to_string(), value.to_vec()));
        }
    }
}

impl Drop for DirCache {
    /// Waits until the writer has written every entry.
    fn drop(&mut self) {
        drop(self.writer.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_put_returns_at_once_and_the_drop_writes_every_entry() {
        let root = tempfile::tempdir().expect("a temp folder");
        let cache = DirCache::at(root.path().to_path_buf());
        for n in 0..500 {
            cache.put(&format!("v1/{:02x}/{n}.json", n % 7), format!("{{\"n\":{n}}}").as_bytes());
        }
        drop(cache);
        let cache = DirCache::at(root.path().to_path_buf());
        for n in 0..500 {
            let entry = cache.get(&format!("v1/{:02x}/{n}.json", n % 7)).expect("the entry");
            assert_eq!(entry, format!("{{\"n\":{n}}}").into_bytes());
        }
        assert_eq!(cache.get("v1/none.json"), None);
        // No temporary file is left.
        let left: Vec<_> = walk(root.path()).into_iter().filter(|p| p.contains(".tmp-")).collect();
        assert_eq!(left, Vec::<String>::new());
    }

    /// A temporary file left by a process that stopped while it wrote goes when it is old; a new one stays (another
    /// process may be writing it).
    #[test]
    fn an_old_temporary_file_goes_and_a_new_one_stays() {
        let root = tempfile::tempdir().expect("a temp folder");
        let dir = root.path().join("java-3/ab");
        std::fs::create_dir_all(&dir).expect("a folder");
        let (old, new) = (dir.join(".tmp-1-1"), dir.join(".tmp-1-2"));
        for path in [&old, &new] {
            std::fs::write(path, "half").expect("a file");
        }
        let file = std::fs::OpenOptions::new().append(true).open(&old).expect("the file");
        file.set_modified(SystemTime::now() - LEFT - Duration::from_secs(60)).expect("the time");
        drop(DirCache::at(root.path().to_path_buf()));
        assert!(!old.exists(), "the old one goes");
        assert!(new.exists(), "the new one stays");
    }

    /// `LARCH_CACHE` can name a home folder: an old file that only looks like a temporary file, outside the layout of
    /// the cache, stays.
    #[test]
    fn only_a_temporary_file_in_the_layout_of_the_cache_goes() {
        let root = tempfile::tempdir().expect("a temp folder");
        let old = |path: &str| {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
            std::fs::write(&path, "x").expect("a file");
            let file = std::fs::OpenOptions::new().append(true).open(&path).expect("the file");
            file.set_modified(SystemTime::now() - LEFT - Duration::from_secs(60)).expect("the time");
            path
        };
        let goes = old("java-3/ab/.tmp-12-3");
        let stay = [
            old("projects/notes/.tmp-draft.txt"),
            old("projects/ab/.tmp-12-3"),
            old("java-3/abc/.tmp-12-3"),
            old("java-3/zz/.tmp-12-3"),
            old("java-3/ab/.tmp-draft"),
            old("java-3/ab/.tmp-12-"),
            old("clones/ab/.tmp-12-3"),
            old("java-3/ab/c.json"),
        ];
        std::fs::create_dir_all(root.path().join("java-3/ab/.tmp-1-2")).expect("a folder named like a temporary file");
        drop(DirCache::at(root.path().to_path_buf()));
        assert!(!goes.exists(), "the temporary file of the cache goes");
        for path in stay {
            assert!(path.exists(), "{} stays", path.display());
        }
        assert!(root.path().join("java-3/ab/.tmp-1-2").is_dir(), "a folder stays");
    }

    fn walk(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|e| match e.path().is_dir() {
                true => walk(&e.path()),
                false => vec![e.path().display().to_string()],
            })
            .collect()
    }
}
