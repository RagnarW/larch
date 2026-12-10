//! `larch index`: the timeline of a stack of pull requests, from a fixture file.

use crate::git::Git;
use larch_core::timeline::{self, History, Pr};
use larch_core::{Analyser, Cache, Error, Snapshot};
use larch_java::JavaAnalyser;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A stack of pull requests in a file, so that an index needs no network: the repository name (`owner/name`) and the
/// pull requests, bottom first.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    pub repo: String,
    pub base_oid: String,
    pub prs: Vec<Pr>,
}

/// The repository for the timeline: git, and the analyser with its cache.
struct GitHistory<'a> {
    git: Git,
    cache: &'a dyn Cache,
    analyser: JavaAnalyser,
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
}

/// Builds the timeline of the stack in `fixture` and writes it to `out` as JSON.
pub fn index(repo: &Path, fixture: &Path, out: &Path, cache: &dyn Cache) -> Result<(), Error> {
    let started = Instant::now();
    let fixture: Fixture = serde_json::from_str(&std::fs::read_to_string(fixture)?)?;
    let git = Git::new(repo);
    let mut wanted: Vec<&str> = vec![&fixture.base_oid];
    wanted.extend(fixture.prs.iter().map(|p| p.head_ref_oid.as_str()));
    let missing: Vec<&str> = wanted.into_iter().filter(|sha| !git.resolve(sha).is_ok_and(|c| c.is_some())).collect();
    if !missing.is_empty() {
        return Err(format!("the repository {} lacks fixture commits: {}", repo.display(), missing.join(", ")).into());
    }
    let mut history = GitHistory { git, cache, analyser: JavaAnalyser::default() };
    let mut data = timeline::build(&mut history, &fixture.repo, &fixture.prs, Vec::new(), now())?;
    data.stats.index_millis = started.elapsed().as_millis() as u64;
    data.stats.files_parsed = history.analyser.parsed.load(Ordering::Relaxed);
    data.stats.files_from_cache = history.analyser.from_cache.load(Ordering::Relaxed);
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out, serde_json::to_vec(&data)?)?;
    println!(
        "Stack of {} PRs, {} positions, {} change events, {} types, {} edges, {} selections, {} ms",
        data.prs.len(),
        data.positions.len(),
        data.changes.len(),
        data.types.len(),
        data.edges.len(),
        data.selections.len(),
        data.stats.index_millis
    );
    for w in &data.warnings {
        println!("warning: {w}");
    }
    println!("-> {}", out.display());
    Ok(())
}

/// The time now in UTC, as `2026-01-02T03:04:05Z`.
fn now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // The civil date from the days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3_600, rest % 3_600 / 60, rest % 60)
}
