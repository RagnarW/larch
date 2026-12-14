//! The repository as the timeline sees it: git, and the Java analyser with its cache.

use crate::git::Git;
use larch_core::flow::{self, Logged};
use larch_core::timeline::History;
use larch_core::{Analyser, Cache, Error, Snapshot};
use larch_java::JavaAnalyser;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

pub struct GitHistory<'a> {
    pub git: Git,
    cache: &'a dyn Cache,
    pub analyser: JavaAnalyser,
    /// The logs of the flows, by files and range, when the range names only commits by SHA: then the log cannot
    /// change. Live mode asks for the same logs at each update.
    logs: HashMap<(Vec<String>, Vec<String>), Vec<Logged>>,
    /// The commit times, by SHA.
    times: HashMap<String, String>,
}

impl<'a> GitHistory<'a> {
    pub fn new(git: Git, cache: &'a dyn Cache) -> Self {
        GitHistory { git, cache, analyser: JavaAnalyser::default(), logs: HashMap::new(), times: HashMap::new() }
    }
}

/// True for a full SHA (SHA-1 or SHA-256).
fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl History for GitHistory<'_> {
    fn snapshot(&mut self, commit: &str) -> Result<Rc<Snapshot>, Error> {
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
