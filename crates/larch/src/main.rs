mod cache;
mod git;

use clap::{Parser, Subcommand};
use larch_core::{Analyser, Cache, Error, NoCache, Snapshot, kind};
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
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Facts { repo, at } => facts(&repo, &at),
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
    files: &'a std::collections::BTreeMap<String, serde_json::Value>,
}

fn facts(repo: &std::path::Path, at: &str) -> Result<ExitCode, Error> {
    let mut git = git::Git::new(repo);
    let Some(commit) = git.resolve(at)? else {
        eprintln!("larch facts: {at} is not a commit in {}", repo.display());
        return Ok(ExitCode::FAILURE);
    };
    let files = git.files(&commit)?;
    let dir_cache = cache::DirCache::from_env();
    let cache: &dyn Cache = match &dir_cache {
        Some(c) => c,
        None => &NoCache,
    };
    let snapshot: Snapshot = JavaAnalyser.analyse(&files, &mut git, cache)?;
    let edges = snapshot
        .edges
        .iter()
        .flat_map(|(source, targets)| {
            targets.iter().map(move |(target, bits)| EdgeOut { source, target, kinds: kind::names(*bits) })
        })
        .collect();
    let out = FactsOut { commit: &commit, types: snapshot.types.values().collect(), edges, files: &snapshot.files };
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(ExitCode::SUCCESS)
}
