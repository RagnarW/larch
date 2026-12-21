//! `larch index`: the timeline of a stack of pull requests, from GitHub or from a fixture file.

use crate::git::Git;
use crate::github;
use crate::history::GitHistory;
use larch_core::flow::Window;
use larch_core::timeline::{self, Pr, Timeline};
use larch_core::{Cache, Error};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;

/// A stack of pull requests in a file, so that an index needs no network: the repository name (`owner/name`) and the
/// pull requests, bottom first. `history` pins the history window of the flows, so that the timeline does not change
/// when the base branch moves.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fixture {
    pub repo: String,
    pub base_oid: String,
    #[serde(default)]
    pub history: Option<Window>,
    pub prs: Vec<Pr>,
}

/// Where the stack comes from.
pub enum Source<'a> {
    /// The open pull requests on GitHub: the stack that holds this one.
    Pr(u32),
    /// A fixture file.
    Fixture(&'a Path),
}

/// The stack of a pull request on GitHub: the repository comes from the URL of `origin`. The stack search stops at the
/// default branch and the protected branches. Heads and the bottom base that the clone lacks are fetched from `origin`.
fn from_github(git: &Git, start: u32, warnings: &mut Vec<String>) -> Result<Fixture, Error> {
    let url = git.origin_url()?;
    let repo = github::slug(&url).ok_or_else(|| format!("origin is not a GitHub repository: {url}"))?;
    // Two calls to GitHub at the same time: the list of open pull requests takes seconds on a large repository.
    let default = git.default_branch();
    let (stops, open) = std::thread::scope(|scope| {
        let stops = scope.spawn(|| github::stop_branches(&repo, default));
        let open = github::list_open(&repo, true);
        (stops.join().expect("the gh thread does not panic"), open)
    });
    let (stops, open) = (stops?, open?);
    let prs = github::stack(&open, start, &repo, &stops, warnings)?;
    fetch_missing(git, &prs)?;
    Ok(Fixture { repo, base_oid: prs[0].base_ref_oid.clone(), history: None, prs })
}

/// Fetches from `origin` the heads whose commits the clone lacks, and the base branch of the bottom pull request when
/// the clone lacks its commit. The head of a pull request from a fork is not a branch of `origin`: it comes from
/// `refs/pull/N/head`, which GitHub keeps for each pull request.
pub fn fetch_missing(git: &Git, prs: &[Pr]) -> Result<(), Error> {
    let mut fetch: Vec<String> = Vec::new();
    let lacking = prs.iter().filter(|p| !git.has_commit(&p.head_ref_oid)).map(|p| {
        if p.is_cross_repository {
            format!("refs/pull/{}/head", p.number)
        } else {
            format!("refs/heads/{}", p.head_ref_name)
        }
    });
    let base =
        prs.first().filter(|p| !git.has_commit(&p.base_ref_oid)).map(|p| format!("refs/heads/{}", p.base_ref_name));
    for r in lacking.chain(base) {
        if !fetch.contains(&r) {
            fetch.push(r);
        }
    }
    if fetch.is_empty() { Ok(()) } else { git.fetch(&fetch) }
}

/// Builds the timeline of a stack, with the flows in `flows` and the proposals in `proposals` (the folder, and whether
/// a proposal binds to the head branch of the top pull request too), and writes it to `out` as JSON.
pub fn index(
    repo: &Path,
    source: Source,
    out: &Path,
    flows: &Path,
    proposals: &(PathBuf, bool),
    cache: &dyn Cache,
) -> Result<(), Error> {
    let started = Instant::now();
    let git = Git::new(repo);
    let mut warnings = Vec::new();
    let fixture: Fixture = match source {
        Source::Pr(n) => from_github(&git, n, &mut warnings)?,
        Source::Fixture(file) => serde_json::from_str(&std::fs::read_to_string(file)?)?,
    };
    let mut wanted: Vec<&str> = vec![&fixture.base_oid];
    wanted.extend(fixture.prs.iter().map(|p| p.head_ref_oid.as_str()));
    let missing: Vec<&str> = wanted.into_iter().filter(|sha| !git.has_commit(sha)).collect();
    if !missing.is_empty() {
        return Err(format!("the repository {} lacks the commits {}", repo.display(), missing.join(", ")).into());
    }
    let mut history = GitHistory::new(git, cache);
    let first = fixture.prs.first().ok_or("the stack has no pull requests")?;
    let segments = timeline::segments(&mut history, &first.base_ref_oid, &fixture.prs, &mut warnings)?;
    let (bottom, net_base) = (segments[0].chain_base.clone(), segments[0].base.clone());
    let mut timeline = Timeline::remote(&mut history, &fixture.repo, &segments, &bottom, &net_base, warnings)?;
    timeline.set_flows(crate::flows::files(repo, flows, fixture.history));
    timeline.set_proposals(crate::proposals::read(&proposals.0, &history.git, proposals.1));
    let mut data = timeline.data(&mut history, crate::clock::now())?;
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
