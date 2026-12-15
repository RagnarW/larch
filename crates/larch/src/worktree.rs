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

/// More changed paths than this: stage the whole tree with one `add -A`.
const MAX_PATHS: usize = 200;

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
    /// True when the last staging took the whole tree (`add -A`), false when it took the changed paths only.
    whole_tree: bool,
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
            whole_tree: true,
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

    /// Stages the changes since the last call in the private index, and returns its tree. None when nothing changed.
    ///
    /// Only changes since the last staging count: the second status column, or files that git does not track. The
    /// user's config can hide those (`status.showUntrackedFiles=no`), so ask for them. Git then stages only the paths
    /// that `status` named: `add -A` on the whole tree walks every folder, which takes 0.9 s on 21,000 files. When
    /// the changes are not known (a new index), too many, or git cannot take a path, it stages the whole tree.
    fn stage(&mut self) -> Result<Option<String>, Error> {
        let mut paths = None;
        if !self.dirty {
            let status =
                self.git.run_with_index(&self.index, &["status", "--porcelain", "-z", "--untracked-files=normal"])?;
            let changed = changed_paths(&status);
            self.dirty = !changed.is_empty();
            paths = Some(changed);
        }
        if !self.dirty {
            return Ok(None);
        }
        let tree = self.stage_paths(paths)?;
        // Only now: when the staging failed, the next check stages the whole tree again.
        self.dirty = false;
        Ok(Some(tree))
    }

    /// Stages `paths` (None: not known) and returns the tree. See [`WorkTree::stage`].
    fn stage_paths(&mut self, paths: Option<Vec<String>>) -> Result<String, Error> {
        self.whole_tree = true;
        if let Some(p) = paths.filter(|p| can_stage_by_path(p)) {
            match self.git.add_paths(&self.index, &p) {
                Ok(()) => self.whole_tree = false,
                // A path that went away between the status and the add, or one that git does not take.
                Err(e) => eprintln!("larch: staging {} changed path(s) failed, staging the whole tree: {e}", p.len()),
            }
        }
        if self.whole_tree {
            self.git.run_with_index(&self.index, &["add", "-A"])?;
        }
        Ok(self.git.run_with_index(&self.index, &["write-tree"])?.trim().to_string())
    }

    /// Checks the working tree. True when the snapshots changed: a new or changed live snapshot, a live snapshot that
    /// went away (the files are back as before), or a live snapshot that was kept after the quiet period.
    pub fn poll(&mut self) -> Result<bool, Error> {
        if let Some(tree) = self.stage()? {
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

/// True when staging these paths one by one is safe and cheap: not too many, and none with a byte that is not UTF-8
/// (the text of the status has U+FFFD there, which is no path of the working tree).
fn can_stage_by_path(paths: &[String]) -> bool {
    paths.len() <= MAX_PATHS && !paths.iter().any(|p| p.contains('\u{fffd}'))
}

/// The paths that `git status --porcelain -z` shows as changed in the working tree: the second column is not a space,
/// or the file is not tracked. A staged rename (`R`, `C`) has its old path in the next record: skip it. A folder of
/// new files is one path with a `/` at its end.
fn changed_paths(status: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut records = status.split('\0');
    while let Some(record) = records.next() {
        let bytes = record.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        if matches!(bytes[0], b'R' | b'C') {
            records.next();
        }
        if bytes[1] != b' ' {
            paths.push(record[3..].to_string());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{git, java};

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
    fn a_new_file_counts_when_the_config_hides_new_files() {
        let (_root, repo, mut work, _head) = setup(Duration::ZERO);
        git(&repo, &["config", "status.showUntrackedFiles", "no"]);
        assert!(!work.poll().expect("poll"), "the first poll after a reset");
        java(&repo, "Cache", "Store store;");
        assert!(work.poll().expect("poll"), "the new file makes a live snapshot");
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

    /// The tree that `add -A` of the whole working tree gives, on an index of its own (the reference).
    fn full_tree(repo: &std::path::Path, head: &str, name: &str) -> String {
        let index = repo.parent().expect("a folder").join(name);
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .env("GIT_INDEX_FILE", &index)
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["read-tree", head]);
        run(&["add", "-A"]);
        run(&["write-tree"])
    }

    #[test]
    fn changed_paths_reads_status_records() {
        let status = " M a b.txt\0?? new/\0R  to.txt\0from.txt\0A  staged.txt\0MM both.txt\0 D gone.txt\0";
        assert_eq!(changed_paths(status), ["a b.txt", "new/", "both.txt", "gone.txt"]);
        assert!(changed_paths("").is_empty());
        // A copy has its old path in the next record too, and a path of one character is a path.
        assert_eq!(changed_paths("C  copy.txt\0orig.txt\0 M a\0?? b\0"), ["a", "b"]);
        assert_eq!(changed_paths("CM copy.txt\0orig.txt\0"), ["copy.txt"]);
    }

    #[test]
    fn only_a_few_paths_without_a_replacement_character_are_staged_by_path() {
        let n = |k: usize| (0..k).map(|i| format!("f{i}")).collect::<Vec<_>>();
        assert!(can_stage_by_path(&n(MAX_PATHS)));
        assert!(!can_stage_by_path(&n(MAX_PATHS + 1)));
        assert!(!can_stage_by_path(&["ok".to_string(), "bad\u{fffd}name".to_string()]));
        assert!(can_stage_by_path(&[]));
    }

    /// Staging only the paths that status names gives the tree of a full `add -A`, after each kind of change.
    #[test]
    fn staging_the_changed_paths_gives_the_tree_of_add_all() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_root, repo, mut work, _head) = setup(Duration::ZERO);
        let w = |path: &str, text: &str| {
            let file = repo.join(path);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            std::fs::write(file, text).expect("a file");
        };
        w(".gitignore", "*.log\nbuild/\n");
        for name in ["docs/a.md", "docs/b.md", "docs/deep/c.md", "src/x.txt", "gone/1.txt", "gone/2.txt", "m.txt"] {
            w(name, "start\n");
        }
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Files"]);
        let head2 = git(&repo, &["rev-parse", "HEAD"]);
        work.reset(&head2).expect("reset");
        // After a reset the first staging is of the whole tree: nothing is known about the changes yet.
        let first = work.stage().expect("stage");
        assert_eq!(first, Some(full_tree(&repo, &head2, "ref-index-0")));
        assert!(work.whole_tree, "the first staging after a reset is of the whole tree");
        let mut last = first.expect("a tree");
        let mut n = 0;
        let mut check = |work: &mut WorkTree, what: &str| {
            n += 1;
            let staged = work.stage().expect("stage");
            let want = full_tree(&repo, &head2, &format!("ref-index-{n}"));
            match staged {
                Some(tree) => {
                    assert_eq!(tree, want, "{what}");
                    last = tree;
                }
                None => assert_eq!(last, want, "{what}: no change found, but the tree differs"),
            }
        };
        check(&mut work, "nothing changed");
        w("docs/a.md", "changed\n");
        check(&mut work, "a changed file");
        assert!(!work.whole_tree, "one changed path is staged by its path");
        w("deep/er/est/New.java", "class New {}\n");
        check(&mut work, "a new file in new folders");
        w("docs/new.md", "x\n");
        check(&mut work, "a new file in a folder that exists");
        std::fs::remove_file(repo.join("docs/b.md")).expect("remove");
        check(&mut work, "a deleted file");
        std::fs::remove_dir_all(repo.join("gone")).expect("remove");
        check(&mut work, "a deleted folder");
        std::fs::rename(repo.join("src/x.txt"), repo.join("src/y.txt")).expect("rename");
        check(&mut work, "a rename");
        std::fs::set_permissions(repo.join("m.txt"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        check(&mut work, "a mode change");
        for name in [
            "we ird [x]*?.txt",
            "\u{fc}n\u{ef}.java",
            "q\"uote.txt",
            "-dash.txt",
            ":colon.txt",
            "new\nline.txt",
            "a\\b.txt",
        ] {
            w(&format!("odd/{name}"), "x\n");
        }
        check(&mut work, "names with spaces, globs, quotes, a dash, a colon, a newline, a backslash and non-ASCII");
        w("x.log", "ignored\n");
        w("build/out.txt", "ignored\n");
        check(&mut work, "ignored files only");
        w("x.log", "ignored again\n");
        w("docs/a.md", "changed twice\n");
        check(&mut work, "an ignored change and a real one");
        std::fs::remove_file(repo.join("docs/new.md")).expect("remove");
        w("docs/new.md/inner.txt", "a folder where a file was\n");
        check(&mut work, "a file replaced by a folder");
        std::fs::remove_dir_all(repo.join("docs/deep")).expect("remove");
        w("docs/deep", "a file where a folder was\n");
        check(&mut work, "a folder replaced by a file");
        symlink("README.md", repo.join("link")).expect("symlink");
        symlink("nowhere", repo.join("broken")).expect("symlink");
        check(&mut work, "symlinks");
        std::fs::create_dir_all(repo.join("empty/dir")).expect("folder");
        check(&mut work, "an empty folder");
        w("docs/a.md", "start\n");
        check(&mut work, "a file back to its old text");
        for i in 0..(MAX_PATHS + 50) {
            w(&format!("docs/g{i}.txt"), "x\n");
        }
        check(&mut work, "more paths than the limit: the whole tree");
        assert!(work.whole_tree, "more paths than the limit: `add -A`");
        w("docs/g1.txt", "once more\n");
        check(&mut work, "one change after many");
        assert!(!work.whole_tree);
        check(&mut work, "nothing changed again");
    }

    /// `add_paths` itself takes each odd name as it is: the fallback to the whole tree must not hide a failure.
    #[test]
    fn add_paths_takes_names_literally() {
        let (_root, repo, work, _head) = setup(Duration::ZERO);
        let names = [
            "we ird [x]*?.txt",
            ":colon.txt",
            ":(exclude)x.txt",
            "-dash.txt",
            "q\"uote.txt",
            "\u{fc}.java",
            "a\\b.txt",
        ];
        for name in names {
            std::fs::write(repo.join(name), "x\n").expect("a file");
        }
        let paths: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        work.git.add_paths(&work.index, &paths).expect("git takes every name as it is");
        let staged = work.git.run_with_index(&work.index, &["ls-files", "--stage"]).expect("ls-files");
        for name in ["we ird [x]*?.txt", ":colon.txt", ":(exclude)x.txt", "-dash.txt"] {
            assert!(staged.contains(name), "{name} is staged");
        }
    }

    /// A path that went away between the status and the add makes `add` fail: the whole tree is staged then.
    #[test]
    fn a_path_that_git_does_not_take_falls_back_to_the_whole_tree() {
        let (_root, repo, mut work, _head) = setup(Duration::ZERO);
        work.stage().expect("stage");
        std::fs::write(repo.join("real.txt"), "x\n").expect("a file");
        let tree = work.stage_paths(Some(vec!["real.txt".into(), "no/such/path".into()])).expect("stage");
        assert!(work.whole_tree, "the staging by path failed, so the whole tree was staged");
        assert_eq!(tree, full_tree(&repo, &git(&repo, &["rev-parse", "HEAD"]), "ref-index"));
        std::fs::write(repo.join("real2.txt"), "x\n").expect("a file");
        let tree = work.stage_paths(Some(vec!["real2.txt".into()])).expect("stage");
        assert!(!work.whole_tree);
        assert_eq!(tree, full_tree(&repo, &git(&repo, &["rev-parse", "HEAD"]), "ref-index-2"));
    }

    /// When the staging fails (git refuses an empty repository inside the tree), the change is not forgotten: the next
    /// check stages again, and works when the cause is gone.
    #[test]
    fn a_failed_staging_is_tried_again() {
        let (_root, repo, mut work, head) = setup(Duration::ZERO);
        work.stage().expect("stage");
        std::fs::write(repo.join("good.txt"), "x\n").expect("a file");
        git(&repo, &["init", "-q", "nested"]);
        assert!(work.stage().is_err(), "git cannot stage a repository with no commit");
        assert!(work.dirty, "the change stays to be staged");
        std::fs::remove_dir_all(repo.join("nested")).expect("remove");
        let tree = work.stage().expect("stage").expect("the change is still there");
        assert_eq!(tree, full_tree(&repo, &head, "ref-index"));
        assert!(!work.dirty);
    }
}
