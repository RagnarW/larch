mod cache;
mod git;
mod github;
mod index;
mod serve;

use clap::{Parser, Subcommand};
use larch_core::{Analyser, Cache, ChangeKind, Error, NoCache, Snapshot, kind};
use larch_java::JavaAnalyser;
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

/// Shows the changes of a branch or a pull request stack as an architecture map with a timeline.
#[derive(Parser)]
#[command(name = "larch", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the types and the class-to-class edges of one commit, as JSON.
    Facts {
        /// The git repository.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// The commit.
        #[arg(long, default_value = "HEAD")]
        at: String,
    },
    /// Print the change events between two commits, as JSON.
    Changes {
        /// The git repository.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// The commit before.
        #[arg(long)]
        from: String,
        /// The commit after.
        #[arg(long)]
        to: String,
    },
    /// Write the timeline of a stack of pull requests, as JSON.
    #[command(group = clap::ArgGroup::new("stack").required(true).args(["pr", "fixture"]))]
    Index {
        /// The git repository. Its remote `origin` is on GitHub.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// A pull request: the stack is the open pull requests above and below it, from `gh`.
        #[arg(long)]
        pr: Option<u32>,
        /// The stack in a file instead: the repository name and the pull requests, bottom first.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// The timeline file.
        #[arg(long, default_value = "timeline.json")]
        out: PathBuf,
    },
    /// Serve a timeline file and the UI on 127.0.0.1, and open the page.
    Serve {
        /// The timeline file that `larch index` wrote.
        #[arg(long)]
        timeline: PathBuf,
        /// The port. 0 takes a free port.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Do not open the page in the browser.
        #[arg(long)]
        no_open: bool,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Facts { repo, at } => facts(&repo, &at),
        Command::Changes { repo, from, to } => changes(&repo, &from, &to),
        Command::Index { repo, pr, fixture, out } => {
            let source = match (pr, &fixture) {
                (Some(n), _) => index::Source::Pr(n),
                (None, Some(file)) => index::Source::Fixture(file),
                (None, None) => unreachable!("clap requires --pr or --fixture"),
            };
            with_cache(|cache| index::index(&repo, source, &out, cache)).map(|()| ExitCode::SUCCESS)
        }
        Command::Serve { timeline, port, no_open } => serve::run(&timeline, port, !no_open).map(|()| ExitCode::SUCCESS),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("larch: {e}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Serialize)]
struct EdgeOut<'a> {
    source: &'a str,
    target: &'a str,
    kinds: Vec<&'static str>,
}

#[derive(Serialize)]
struct FactsOut<'a> {
    commit: &'a str,
    types: Vec<&'a larch_core::Type>,
    edges: Vec<EdgeOut<'a>>,
    files: std::collections::BTreeMap<&'a str, FileOut<'a>>,
}

#[derive(Serialize)]
struct FileOut<'a> {
    error: Option<&'a str>,
}

/// Runs `f` with the cache in `LARCH_CACHE` or the user cache folder, or with no cache.
fn with_cache<T>(f: impl FnOnce(&dyn Cache) -> Result<T, Error>) -> Result<T, Error> {
    match cache::DirCache::from_env() {
        Some(c) => f(&c),
        None => f(&NoCache),
    }
}

/// The snapshot of one commit.
fn snapshot(git: &mut git::Git, commit: &str) -> Result<Snapshot, Error> {
    let files = git.files(commit)?;
    with_cache(|cache| JavaAnalyser::default().analyse(&files, git, cache))
}

fn facts(repo: &std::path::Path, at: &str) -> Result<ExitCode, Error> {
    let mut git = git::Git::new(repo);
    let Some(commit) = git.resolve(at)? else {
        eprintln!("larch facts: {at} is not a commit in {}", repo.display());
        return Ok(ExitCode::FAILURE);
    };
    let snapshot = snapshot(&mut git, &commit)?;
    let edges = snapshot
        .edges
        .iter()
        .flat_map(|(source, targets)| {
            targets.iter().map(move |(target, bits)| EdgeOut { source, target, kinds: kind::names(*bits) })
        })
        .collect();
    let out = FactsOut {
        commit: &commit,
        types: snapshot.types.values().collect(),
        edges,
        files: snapshot.files.iter().map(|(p, e)| (p.as_str(), FileOut { error: e.as_deref() })).collect(),
    };
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(ExitCode::SUCCESS)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeOut<'a> {
    fqn: &'a str,
    kind: ChangeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    moved_from: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    members: &'a [String],
}

#[derive(Serialize)]
struct ChangesOut<'a> {
    from: &'a str,
    to: &'a str,
    changes: Vec<ChangeOut<'a>>,
}

fn changes(repo: &std::path::Path, from: &str, to: &str) -> Result<ExitCode, Error> {
    let mut git = git::Git::new(repo);
    let (Some(from_commit), Some(to_commit)) = (git.resolve(from)?, git.resolve(to)?) else {
        let bad = if git.resolve(from)?.is_none() { from } else { to };
        eprintln!("larch changes: {bad} is not a commit in {}", repo.display());
        return Ok(ExitCode::FAILURE);
    };
    let a = snapshot(&mut git, &from_commit)?;
    let b = snapshot(&mut git, &to_commit)?;
    let changes = larch_core::changes::diff(&a, &b, &git.renames(&from_commit, &to_commit)?);
    let out = ChangesOut {
        from: &from_commit,
        to: &to_commit,
        changes: changes
            .iter()
            .map(|c| ChangeOut { fqn: &c.fqn, kind: c.kind, moved_from: c.moved_from.as_deref(), members: &c.members })
            .collect(),
    };
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(ExitCode::SUCCESS)
}
