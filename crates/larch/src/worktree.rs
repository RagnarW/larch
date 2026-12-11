//! Snapshots of the working tree. Each snapshot is a real git commit that no branch points to, made with an index file
//! of its own: the user's index and working tree never change. Its parent is the snapshot before it, or HEAD, so the
//! timeline treats a snapshot like any other commit.
//!
//! The live snapshot is the working tree now. It is kept when its files do not change for the quiet period, or when
//! [`WorkTree::keep`] is called (the button on the page, or a hook at the end of an agent's turn). Snapshots belong to
//! one HEAD: when HEAD moves (a commit, a checkout, a rebase), they go, because the commits now hold the changes.
//! Kept snapshots are saved, so a switch back to a branch brings them back.

use crate::clock;
use crate::git::Git;
use larch_core::Error;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// One snapshot: the commit, its tree, when it was taken (ISO 8601), and the HEAD it belongs to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub sha: String,
    pub tree: String,
    pub time: String,
    pub head: String,
}

/// At most this many kept snapshots are saved, for all HEADs together.
const MAX_SAVED: usize = 500;

pub struct WorkTree {
    git: Git,
    index: PathBuf,
    state_file: PathBuf,
    quiet: Duration,
    head: String,
    kept: Vec<Snap>,
    live: Option<Snap>,
    last_change: Instant,
    dirty: bool,
}

impl WorkTree {
    /// The index file and the saved snapshots go in `dir`. `quiet`: the quiet period; zero keeps no snapshot on its own.
    pub fn new(git: Git, dir: PathBuf, quiet: Duration) -> WorkTree {
        WorkTree {
            git,
            index: dir.join("index"),
            state_file: dir.join("snapshots.json"),
            quiet,
            head: String::new(),
            kept: Vec::new(),
            live: None,
            last_change: Instant::now(),
            dirty: true,
        }
    }

    pub fn kept(&self) -> &[Snap] {
        &self.kept
    }

    pub fn live(&self) -> Option<&Snap> {
        self.live.as_ref()
    }

    /// Starts again at a new HEAD. The index file starts as a copy of the user's index, which has the file stat data,
    /// so git does not hash every file again. Kept snapshots of this HEAD come back from the saved ones.
    pub fn reset(&mut self, head: &str) -> Result<(), Error> {
        self.head = head.to_string();
        let dir = self.index.parent().expect("the index file is in a folder");
        std::fs::create_dir_all(dir)?;
        let user_index = self.git.git_path("index")?;
        if user_index.is_file() {
            std::fs::copy(&user_index, &self.index)?;
        } else {
            self.git.run_with_index(&self.index, &["read-tree", head])?;
        }
        self.kept = self.load().into_iter().filter(|s| s.head == head && self.git.has_commit(&s.sha)).collect();
        self.live = None;
        // The user's index can hold staged changes, so take a snapshot at once.
        self.dirty = true;
        Ok(())
    }

    /// Checks the working tree. True when the snapshots changed: a new or changed live snapshot, a live snapshot that
    /// went away (the files are back as before), or a live snapshot that was kept after the quiet period.
    pub fn poll(&mut self) -> Result<bool, Error> {
        if !self.dirty {
            // Only changes since the last `add -A` count: the second status column, or files that git does not track.
            let status = self.git.run_with_index(&self.index, &["status", "--porcelain"])?;
            self.dirty = status.lines().any(|l| l.starts_with("??") || l.as_bytes().get(1).is_some_and(|&c| c != b' '));
        }
        if self.dirty {
            self.dirty = false;
            self.git.run_with_index(&self.index, &["add", "-A"])?;
            let tree = self.git.run_with_index(&self.index, &["write-tree"])?.trim().to_string();
            if self.live.as_ref().is_some_and(|live| self.git.same_java(&live.tree, &tree)) {
                return Ok(false);
            }
            let (parent, parent_tree) = match self.kept.last() {
                Some(s) => (s.sha.clone(), s.tree.clone()),
                None => (self.head.clone(), self.git.tree(&self.head)?),
            };
            if self.git.same_java(&parent_tree, &tree) {
                return Ok(self.live.take().is_some());
            }
            let sha = self.git.commit_tree(&tree, &parent, "larch snapshot")?;
            let time = clock::iso(SystemTime::now(), true);
            self.live = Some(Snap { sha, tree, time, head: self.head.clone() });
            self.last_change = Instant::now();
            return Ok(true);
        }
        if self.live.is_some() && !self.quiet.is_zero() && self.last_change.elapsed() >= self.quiet {
            self.keep_live()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Keeps the working tree now as a snapshot. False when nothing changed since the last snapshot.
    pub fn keep(&mut self) -> Result<bool, Error> {
        self.dirty = true;
        self.poll()?;
        if self.live.is_none() {
            return Ok(false);
        }
        self.keep_live()?;
        Ok(true)
    }

    fn keep_live(&mut self) -> Result<(), Error> {
        if let Some(live) = self.live.take() {
            self.kept.push(live);
        }
        self.save()
    }

    fn load(&self) -> Vec<Snap> {
        std::fs::read(&self.state_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Saves the kept snapshots, with those of other HEADs, through a file of its own and a rename.
    fn save(&self) -> Result<(), Error> {
        let mut all: Vec<Snap> = self.load().into_iter().filter(|s| s.head != self.head).collect();
        all.extend(self.kept.iter().cloned());
        if all.len() > MAX_SAVED {
            all.drain(..all.len() - MAX_SAVED);
        }
        let temp = self.state_file.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec(&all)?)?;
        std::fs::rename(&temp, &self.state_file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn java(dir: &Path, name: &str, body: &str) {
        let path = dir.join(format!("m/src/main/java/p/{name}.java"));
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder is made");
        std::fs::write(path, format!("package p;\npublic class {name} {{ {body} }}\n")).expect("the file is written");
    }

    /// A repository with one commit, and a work tree on it with its files in `state`.
    fn setup(quiet: Duration) -> (tempfile::TempDir, PathBuf, WorkTree, String) {
        let root = tempfile::tempdir().expect("a temp folder");
        let repo = root.path().join("repo");
        std::fs::create_dir(&repo).expect("the repo folder");
        git(&repo, &["init", "-q", "-b", "main"]);
        java(&repo, "Store", "");
        std::fs::write(repo.join("README.md"), "hello\n").expect("a file that is not Java");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Base"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let mut work = WorkTree::new(Git::new(&repo), root.path().join("state"), quiet);
        work.reset(&head).expect("reset");
        (root, repo, work, head)
    }

    #[test]
    fn a_change_makes_a_live_snapshot_and_keep_keeps_it() {
        let (_root, repo, mut work, head) = setup(Duration::ZERO);
        assert!(!work.poll().expect("poll"), "a clean tree has no live snapshot");
        assert!(work.live().is_none());

        java(&repo, "Cache", "Store store;");
        assert!(work.poll().expect("poll"));
        let live = work.live().expect("a live snapshot").clone();
        assert_eq!(git(&repo, &["rev-parse", &format!("{}^", live.sha)]), head, "its parent is HEAD");
        assert!(!work.poll().expect("poll"), "no change, no new snapshot");

        assert!(work.keep().expect("keep"));
        assert_eq!(work.kept(), std::slice::from_ref(&live));
        assert!(work.live().is_none());
        assert!(!work.keep().expect("keep"), "nothing changed since the last snapshot");

        java(&repo, "Index", "Cache cache;");
        assert!(work.poll().expect("poll"));
        let next = work.live().expect("a live snapshot");
        assert_eq!(git(&repo, &["rev-parse", &format!("{}^", next.sha)]), live.sha, "its parent is the kept one");
        let status = git(&repo, &["status", "--porcelain", "-uall"]);
        assert_eq!(
            status, "?? m/src/main/java/p/Cache.java\n?? m/src/main/java/p/Index.java",
            "the user's index is the same"
        );
    }

    #[test]
    fn only_java_changes_count_and_an_undone_change_ends_the_live_snapshot() {
        let (_root, repo, mut work, _head) = setup(Duration::ZERO);
        std::fs::write(repo.join("README.md"), "changed\n").expect("the file is written");
        assert!(!work.poll().expect("poll"), "a change outside Java files is no snapshot");
        java(&repo, "Store", "int size;");
        assert!(work.poll().expect("poll"));
        java(&repo, "Store", "");
        assert!(work.poll().expect("poll"), "the live snapshot went away");
        assert!(work.live().is_none());
    }

    #[test]
    fn the_quiet_period_keeps_the_live_snapshot_and_a_reset_brings_kept_ones_back() {
        let (_root, repo, mut work, head) = setup(Duration::from_millis(1));
        java(&repo, "Cache", "");
        assert!(work.poll().expect("poll"));
        std::thread::sleep(Duration::from_millis(5));
        assert!(work.poll().expect("poll"), "kept after the quiet period");
        assert_eq!(work.kept().len(), 1);

        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Add a cache"]);
        let new_head = git(&repo, &["rev-parse", "HEAD"]);
        work.reset(&new_head).expect("reset");
        assert!(work.kept().is_empty(), "snapshots belong to one HEAD");
        git(&repo, &["reset", "-q", "--soft", &head]);
        work.reset(&head).expect("reset");
        assert_eq!(work.kept().len(), 1, "the kept snapshot of the old HEAD comes back");
    }
}
