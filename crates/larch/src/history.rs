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
}

impl<'a> GitHistory<'a> {
    pub fn new(git: Git, cache: &'a dyn Cache) -> Self {
        GitHistory { git, cache, analyser: JavaAnalyser::default() }
    }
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
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let range: Vec<&str> = range.iter().map(String::as_str).collect();
        Ok(flow::parse_log(&self.git.log_files(&files, &range)?))
    }

    fn has_commit(&mut self, commit: &str) -> bool {
        self.git.has_commit(commit)
    }

    fn commit_time(&mut self, commit: &str) -> Result<String, Error> {
        self.git.commit_time(commit)
    }
}
