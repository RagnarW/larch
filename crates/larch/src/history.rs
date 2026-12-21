//! The repository as the timeline sees it: git, and the Java analyser with its cache.

use crate::git::Git;
use larch_core::flow::{self, Logged};
use larch_core::timeline::History;
use larch_core::{Analyser, Cache, Error, Snapshot};
use larch_java::JavaAnalyser;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub struct GitHistory<'a> {
    pub git: Git,
    cache: &'a dyn Cache,
    pub analyser: JavaAnalyser,
    /// The logs of the flows, by files and range, when the range names only commits by SHA: then the log cannot
    /// change. Live mode asks for the same logs at each update.
    logs: HashMap<(Vec<String>, Vec<String>), Vec<Logged>>,
    /// The commit times, by SHA.
    times: HashMap<String, String>,
    /// Snapshots made ahead, while GitHub answered ([`GitHistory::prefetch`]): the next snapshot of a commit takes its
    /// own.
    ahead: HashMap<String, Snapshot>,
    /// The snapshots asked for since [`GitHistory::forget_ahead`], and how many of them were made ahead.
    asked: usize,
    taken: usize,
}

impl<'a> GitHistory<'a> {
    pub fn new(git: Git, cache: &'a dyn Cache) -> Self {
        GitHistory {
            git,
            cache,
            analyser: JavaAnalyser::default(),
            logs: HashMap::new(),
            times: HashMap::new(),
            ahead: HashMap::new(),
            asked: 0,
            taken: 0,
        }
    }

    /// The snapshots of `commits`, made on all cores, each thread with a git of its own: another thread can make them
    /// while this one waits for GitHub. Keep them with [`GitHistory::keep_ahead`]. A commit whose snapshot fails is
    /// left out: the build makes it again, and says why. The facts stay in the memory of the analyser also for a
    /// snapshot of no use (a commit that is no position).
    ///
    /// When `enough` is set, no thread starts another snapshot (the build needs no more; what is done is kept).
    pub fn prefetch(&self, commits: &[String], enough: &AtomicBool) -> Vec<(String, Snapshot)> {
        let next = AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(commits.len());
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    scope.spawn(|| {
                        let mut git = Git::new(self.git.repo());
                        let mut made = Vec::new();
                        while !enough.load(Ordering::Relaxed)
                            && let Some(commit) = commits.get(next.fetch_add(1, Ordering::Relaxed))
                        {
                            let files = git.files(commit);
                            if let Ok(s) = files.and_then(|f| self.analyser.analyse(&f, &mut git, self.cache)) {
                                made.push((commit.clone(), s));
                            }
                        }
                        made
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).flatten().collect()
        })
    }

    pub fn keep_ahead(&mut self, made: Vec<(String, Snapshot)>) {
        self.ahead.extend(made);
    }

    /// Makes ahead, on all cores, the snapshots of `commits` that are not made ahead yet: the positions of a stack,
    /// which the timeline then takes one by one.
    pub fn make_ahead(&mut self, commits: impl IntoIterator<Item = String>) {
        let mut wanted: Vec<String> = commits.into_iter().filter(|c| !self.ahead.contains_key(c)).collect();
        wanted.sort();
        wanted.dedup();
        let made = self.prefetch(&wanted, &AtomicBool::new(false));
        self.keep_ahead(made);
    }

    /// Drops the snapshots made ahead (also those that no position took: the guess of the chain was wrong in part),
    /// and starts the counts again. At the start of a build, so a build that failed leaves none, and at its end.
    pub fn forget_ahead(&mut self) {
        self.ahead.clear();
        self.asked = 0;
        self.taken = 0;
    }

    /// How many of the snapshots asked for since [`GitHistory::forget_ahead`] were made ahead, and how many were
    /// asked for.
    pub fn ahead_counts(&self) -> (usize, usize) {
        (self.taken, self.asked)
    }
}

/// True for a full SHA (SHA-1 or SHA-256).
fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl History for GitHistory<'_> {
    fn snapshot(&mut self, commit: &str) -> Result<Rc<Snapshot>, Error> {
        self.asked += 1;
        if let Some(snapshot) = self.ahead.remove(commit) {
            self.taken += 1;
            return Ok(Rc::new(snapshot));
        }
        let files = self.git.files(commit)?;
        Ok(Rc::new(self.analyser.analyse(&files, &mut self.git, self.cache)?))
    }

    fn renames(&mut self, from: &str, to: &str) -> Result<BTreeMap<String, String>, Error> {
        self.git.renames(from, to)
    }

    fn parents(&mut self, commit: &str) -> Result<Vec<String>, Error> {
        self.git.parents(commit)
    }

    fn merge_base(&mut self, a: &str, b: &str) -> Result<String, Error> {
        self.git.merge_base(a, b)
    }

    fn is_ancestor(&mut self, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        self.git.is_ancestor(ancestor, descendant)
    }

    fn first_parent_chain(&mut self, from: &str, to: &str) -> Result<Vec<String>, Error> {
        self.git.first_parent_chain(from, to)
    }

    fn message(&mut self, commit: &str) -> Result<(String, String), Error> {
        self.git.message(commit)
    }

    fn blobs(&mut self, commit: &str) -> Result<HashMap<String, String>, Error> {
        Ok(self.git.files(commit)?.into_iter().map(|f| (f.path, f.blob)).collect())
    }

    fn log(&mut self, files: &BTreeSet<String>, range: &[String]) -> Result<Vec<Logged>, Error> {
        let fixed = range.iter().all(|r| r.starts_with("--since=") || r.split("..").all(is_sha));
        let key = (files.iter().cloned().collect(), range.to_vec());
        if let Some(log) = self.logs.get(&key).filter(|_| fixed) {
            return Ok(log.clone());
        }
        let paths: Vec<&str> = files.iter().map(String::as_str).collect();
        let args: Vec<&str> = range.iter().map(String::as_str).collect();
        let log = flow::parse_log(&self.git.log_files(&paths, &args)?);
        if fixed {
            self.logs.insert(key, log.clone());
        }
        Ok(log)
    }

    fn has_commit(&mut self, commit: &str) -> bool {
        self.git.has_commit(commit)
    }

    fn commit_time(&mut self, commit: &str) -> Result<String, Error> {
        if let Some(time) = self.times.get(commit) {
            return Ok(time.clone());
        }
        let time = self.git.commit_time(commit)?;
        if is_sha(commit) {
            self.times.insert(commit.to_string(), time.clone());
        }
        Ok(time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{git, java};
    use larch_core::NoCache;
    use larch_core::timeline::History;

    #[test]
    fn a_log_is_kept_only_when_its_range_names_commits_by_sha() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        java(repo, "Store", "");
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", "Add the store"]);
        let first = git(repo, &["rev-parse", "HEAD"]);
        let mut history = GitHistory::new(Git::new(repo), &NoCache);
        let files: BTreeSet<String> = ["m/src/main/java/p/Store.java".to_string()].into();
        let log = |h: &mut GitHistory, range: &str| h.log(&files, &[range.to_string()]).expect("a log").len();
        assert_eq!((log(&mut history, "main"), log(&mut history, &first)), (1, 1));
        java(repo, "Store", "int size;");
        git(repo, &["commit", "-q", "-am", "Count the store"]);
        assert_eq!(log(&mut history, "main"), 2, "a branch moves: its log is read again");
        assert_eq!(log(&mut history, &first), 1);
    }
}

#[cfg(test)]
mod ahead_tests {
    use super::*;
    use crate::testing::{git, java};
    use larch_core::NoCache;

    /// A snapshot made ahead is the next snapshot of its commit, with no git process; another commit does not take it.
    #[test]
    fn a_snapshot_made_ahead_is_used_once_for_its_commit() {
        let root = tempfile::tempdir().expect("a temp folder");
        let repo = root.path().join("repo");
        std::fs::create_dir(&repo).expect("the repo folder");
        git(&repo, &["init", "-q", "-b", "main"]);
        java(&repo, "A", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "A"]);
        let first = git(&repo, &["rev-parse", "HEAD"]);
        java(&repo, "B", "A a;");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "B"]);
        let second = git(&repo, &["rev-parse", "HEAD"]);

        let mut history = GitHistory::new(Git::new(&repo), &NoCache);
        let made = history.prefetch(std::slice::from_ref(&first), &AtomicBool::new(false));
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].1.types.len(), 1);
        history.keep_ahead(made);
        let before = crate::git::started();
        let other = history.snapshot(&second).expect("another commit");
        assert_eq!(other.types.len(), 2);
        assert!(crate::git::started() > before, "another commit is made, not taken");
        let before = crate::git::started();
        assert_eq!(history.snapshot(&first).expect("the commit made ahead").types.len(), 1);
        assert_eq!(crate::git::started(), before, "no git process for the snapshot made ahead");
        assert!(history.snapshot(&first).is_ok());
        assert!(crate::git::started() > before, "it is used once");
        assert_eq!(history.ahead_counts(), (1, 3), "one of three made ahead");
        // When the build needs no more (GitHub has answered), no snapshot is started.
        let enough = AtomicBool::new(true);
        assert!(history.prefetch(&[first.clone(), second.clone()], &enough).is_empty());
        history.forget_ahead();
        assert_eq!(history.ahead_counts(), (0, 0));
    }
}
