mod cache;
mod clock;
mod clones;
mod flows;
mod git;
mod github;
mod history;
mod index;
mod live;
mod live_server;
mod proposals;
mod repo_file;
mod serve;
mod server_file;
mod source;
#[cfg(test)]
mod testing;
mod worktree;

use clap::{Parser, Subcommand};
use larch_core::{Analyser, Cache, ChangeKind, Error, NoCache, Snapshot, kind};
use larch_java::JavaAnalyser;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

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
        /// The flow files. Default: `.larch/flows` in the repository.
        #[arg(long)]
        flows: Option<PathBuf>,
        /// The proposals. Default: `.larch/proposals` in the repository. A proposal in a folder that you name also
        /// binds to the head branch of the top pull request.
        #[arg(long)]
        proposals: Option<PathBuf>,
    },
    /// Serve the live timeline of a working tree, or a timeline file, and the UI on 127.0.0.1, and open the page.
    ///
    /// The live timeline is the stack of the open pull request of the checked-out branch, or the branch compared with
    /// its base branch. Then come the commits that are not pushed and snapshots of the working tree. It follows
    /// commits, branch switches and edits, and checks GitHub for new heads. One server runs for each working tree: a
    /// second `serve` opens the page of the first.
    Serve {
        /// What to show: a path to a working tree, or a link to a pull request or a branch on GitHub
        /// (https://github.com/OWNER/REPO/pull/N, https://github.com/OWNER/REPO/tree/BRANCH, or OWNER/REPO@BRANCH). A
        /// link needs no clone of yours: Larch keeps its own clones in ~/.cache/larch/clones. Default: --repo.
        #[arg(conflicts_with_all = ["repo", "pr", "timeline"])]
        source: Option<String>,
        /// A timeline file that `larch index` wrote, served as it is: no git, no live updates.
        #[arg(long, conflicts_with_all = ["repo", "pr", "base", "no_local", "proposals"])]
        timeline: Option<PathBuf>,
        /// The proposals. Default: `.larch/proposals` in the working tree. A proposal in a folder that you name also
        /// binds to the head branch of the top pull request.
        #[arg(long)]
        proposals: Option<PathBuf>,
        /// The working tree. Default: the one that holds the current folder.
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Show the stack of this pull request. Default: the open pull request of the checked-out branch.
        #[arg(long)]
        pr: Option<u32>,
        /// The branch that a branch with no pull request is compared with. Default: the nearest of origin/HEAD,
        /// origin/dev, origin/main and origin/master.
        #[arg(long)]
        base: Option<String>,
        /// The port. 0 takes a free port.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Check GitHub for changes every this many seconds.
        #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
        /// Keep the working tree as a snapshot after this many seconds with no change. 0: only on request.
        #[arg(long, default_value_t = 60)]
        quiet: u64,
        /// The quiet period in milliseconds, in place of --quiet (for tests).
        #[arg(long, hide = true)]
        quiet_ms: Option<u64>,
        /// Stop when no page has been open for this many milliseconds (for tests; a link stops after 30 minutes).
        #[arg(long, hide = true)]
        idle_ms: Option<u64>,
        /// How often HEAD and the working tree are checked, in milliseconds (for tests).
        #[arg(long, hide = true, default_value_t = 500, value_parser = clap::value_parser!(u64).range(1..))]
        tick_ms: u64,
        /// Do not show the commits that are not pushed and the working tree.
        #[arg(long)]
        no_local: bool,
        /// Do not open the page in the browser.
        #[arg(long)]
        no_open: bool,
    },
    /// Check flow files: hand-written descriptions of how something works, step by step, with the classes of each step.
    Flow {
        #[command(subcommand)]
        command: FlowCommand,
    },
    /// Plan an architecture change as a proposal, and compare it with the code. COMMAND: save, agree [vN],
    /// restore vN, note TEXT, realized, check, or guide (prints the guide for an agent and the format).
    Proposal {
        /// save, agree, restore, note, realized, check or guide.
        command: String,
        /// The version for agree and restore, the text for note.
        rest: Vec<String>,
        /// The name of the proposal: its folder in `.larch/proposals`.
        #[arg(long)]
        name: Option<String>,
        /// The working tree. Default: the one that holds the current folder.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// save: the version file.
        #[arg(long)]
        file: Option<PathBuf>,
        /// save and restore: the note of the new version.
        #[arg(long)]
        note: Option<String>,
        /// note and realized: the id of the item.
        #[arg(long)]
        item: Option<String>,
        /// realized: the FQN that the item was built as.
        #[arg(long = "as")]
        fqn: Option<String>,
        /// check: compare with this commit, not with the working tree.
        #[arg(long)]
        at: Option<String>,
    },
    /// Ask the live server of the working tree to keep a snapshot of the working tree now. For a hook at the end of an
    /// agent's turn: exits 0 also when no server runs.
    Snapshot {
        /// The working tree. Default: the one that holds the current folder.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
    /// Stop the server of a source: a path to a working tree, or a link (as for `serve`). Exits 0 also when none runs.
    Stop {
        /// The source. Default: the working tree that holds the current folder.
        source: Option<String>,
    },
}

#[derive(Subcommand)]
enum FlowCommand {
    /// Check a flow file: its size, kinds, lanes, steps, paths and `checkedAt`, and that each anchor is a type at a
    /// commit. Prints the counts and exits 0, or prints each problem and exits 1.
    Check {
        /// The git repository.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// The flow file.
        #[arg(long)]
        file: PathBuf,
        /// The commit at which the anchors must be types.
        #[arg(long, default_value = "HEAD")]
        at: String,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Facts { repo, at } => facts(&repo, &at),
        Command::Changes { repo, from, to } => changes(&repo, &from, &to),
        Command::Index { repo, pr, fixture, out, flows, proposals } => {
            let source = match (pr, &fixture) {
                (Some(n), _) => index::Source::Pr(n),
                (None, Some(file)) => index::Source::Fixture(file),
                (None, None) => unreachable!("clap requires --pr or --fixture"),
            };
            // The top of the working tree, as for serve and proposal: the check of links in the repository is against
            // it, not against a folder in it (which a pull request can make a link).
            working_tree(repo).and_then(|repo| {
                let flows = flows.unwrap_or_else(|| flows::dir_of(&repo));
                let top_pr = proposals.is_some();
                let proposals = (proposals.unwrap_or_else(|| proposals::dir_of(&repo)), top_pr);
                with_cache(|cache| index::index(&repo, source, &out, &flows, &proposals, cache))
                    .map(|()| ExitCode::SUCCESS)
            })
        }
        Command::Serve { timeline: Some(timeline), port, no_open, .. } => {
            serve::run(&timeline, port, !no_open).map(|()| ExitCode::SUCCESS)
        }
        Command::Serve {
            source,
            timeline: None,
            repo,
            pr,
            base,
            port,
            interval,
            quiet,
            quiet_ms,
            tick_ms,
            idle_ms,
            no_local,
            no_open,
            proposals,
        } => {
            let quiet = quiet_ms.map_or(Duration::from_secs(quiet), Duration::from_millis);
            let options = live::Options { pr, base, local: !no_local, quiet, proposals, remote: None, reload: None };
            let settings = live_server::Settings {
                port,
                open: !no_open,
                interval: Duration::from_secs(interval),
                tick: Duration::from_millis(tick_ms),
                idle: idle_ms.map(Duration::from_millis),
            };
            let source = match source {
                Some(input) => source::parse(&input),
                None => Ok(source::Source::Local { path: repo.unwrap_or_else(|| PathBuf::from(".")) }),
            };
            source.and_then(|source| serve_source(source, options, settings)).map(|()| ExitCode::SUCCESS)
        }
        Command::Flow { command: FlowCommand::Check { repo, file, at } } => {
            with_cache(|cache| flows::check(&repo, &file, &at, cache))
        }
        Command::Proposal { command, rest, name, repo, file, note, item, fqn, at } => {
            if command == "guide" {
                print!("{}", proposals::guide());
                return ExitCode::SUCCESS;
            }
            let Some(name) = name else {
                use clap::CommandFactory;
                Cli::command()
                    .error(clap::error::ErrorKind::MissingRequiredArgument, "proposal needs --name NAME")
                    .exit()
            };
            let args = proposals::Args { file, note, item, fqn, at };
            working_tree(repo)
                .and_then(|top| with_cache(|cache| Ok(proposals::run(&top, &name, &command, &rest, &args, cache))))
        }
        Command::Snapshot { repo } => working_tree(repo).and_then(|top| snapshot_now(&top)),
        Command::Stop { source } => source::parse(source.as_deref().unwrap_or("."))
            .and_then(source_dir)
            .and_then(|dir| stop(&dir))
            .map(|()| ExitCode::SUCCESS),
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

/// Serves a source: a working tree of the user's, or a clone of the cache for a link.
fn serve_source(
    source: source::Source,
    mut options: live::Options,
    settings: live_server::Settings,
) -> Result<(), Error> {
    use clones::Target;
    use source::Source;
    if let Source::Local { path } = source {
        return live_server::run(&working_tree(home(path)?)?, options, settings);
    }
    // From here on, every git call of this process is for the clone: no config of the user, no attributes.
    git::isolate_process();
    check_git_version()?;
    let clones = clones::Clones::from_env()?;
    let (slug, target) = match source {
        Source::Local { .. } => unreachable!("served above"),
        Source::Pr { slug, number } => (slug, Target::Pr(number)),
        Source::Branch { slug, branch } => (slug, Target::Branch(branch)),
        Source::Tree { slug, rest } => {
            let branch = clones.resolve_tree(&slug, &rest)?;
            (slug, Target::Branch(branch))
        }
    };
    // A server of a link can run in the background: it stops when no page has been open for a while.
    let mut settings = settings;
    settings.idle = settings.idle.or(Some(IDLE));
    // A server of this source runs: show it, and leave its working tree as it is.
    let dir = clones.worktree_dir(&slug, &target)?;
    if dir.join(".git").is_file() && live_server::show_running(&dir, settings.open)? {
        return Ok(());
    }
    println!("Fetching {} from GitHub …", clones.url(&slug));
    let checkout = clones.open(&slug, &target)?;
    println!("{} at {}", checkout.dir.display(), &checkout.commit[..checkout.commit.len().min(12)]);
    options.local = false;
    // The clone has the branches of GitHub as `origin/…` only.
    options.base = options.base.map(|b| if b.starts_with("origin/") { b } else { format!("origin/{b}") });
    options.remote = Some(match &target {
        Target::Pr(n) => {
            options.pr = Some(*n);
            live::RemoteSource::Pr(*n)
        }
        Target::Branch(b) => live::RemoteSource::Branch(b.as_str().to_string()),
    });
    options.reload = Some(Box::new(move || clones.open(&slug, &target).map(|_| ())));
    live_server::run(&checkout.dir, options, settings)
}

/// A server of a link stops when no page has been open for this long.
const IDLE: Duration = Duration::from_secs(30 * 60);

/// The working tree of a source: the user's, or the one of a link in the clone cache (which may not exist yet).
fn source_dir(source: source::Source) -> Result<PathBuf, Error> {
    use clones::Target;
    use source::Source;
    if let Source::Local { path } = source {
        return working_tree(home(path)?);
    }
    git::isolate_process();
    let clones = clones::Clones::from_env()?;
    match source {
        Source::Local { .. } => unreachable!("returned above"),
        Source::Pr { slug, number } => clones.worktree_dir(&slug, &Target::Pr(number)),
        Source::Branch { slug, branch } => clones.worktree_dir(&slug, &Target::Branch(branch)),
        Source::Tree { slug, rest } => {
            let branch = clones.resolve_tree(&slug, &rest)?;
            clones.worktree_dir(&slug, &Target::Branch(branch))
        }
    }
}

/// Stops the server of the working tree `dir` (SIGTERM: it removes its server file), and waits for it to go.
fn stop(dir: &Path) -> Result<(), Error> {
    let running = match dir.join(".git").exists() {
        true => server_file::ServerFile::of(&git::Git::new(dir))?.running().map(|r| (r, dir)),
        false => None,
    };
    let Some((running, dir)) = running else {
        println!("No larch server runs for {}", dir.display());
        return Ok(());
    };
    // The process and the port of a server file can both be reused after a server was killed: signal the process only
    // when the server on the port says that it is that process.
    let (_, body) = server_file::get(running.port, "/api/status")?;
    let pid = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|s| s["pid"].as_u64());
    if pid != Some(u64::from(running.pid)) {
        return Err(format!(
            "the server file of {} names process {}, but its port answers as another",
            dir.display(),
            running.pid
        )
        .into());
    }
    server_file::terminate(running.pid)?;
    let file = server_file::ServerFile::of(&git::Git::new(dir))?;
    for _ in 0..100 {
        if file.running().is_none() {
            println!("Stopped the larch server at {}", running.url());
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("the larch server at {} (process {}) does not stop", running.url(), running.pid).into())
}

/// The clone cache needs git 2.44 or later: `GIT_NO_LAZY_FETCH` (else each blob of a large tree is a fetch of its
/// own) and `GIT_ATTR_SOURCE`.
fn check_git_version() -> Result<(), Error> {
    let output = std::process::Command::new("git").arg("version").output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text.split_whitespace().nth(2).unwrap_or("").split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    let (major, minor) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    if (major, minor) < (2, 44) {
        return Err(format!("A link needs git 2.44 or later; this is {}", text.trim()).into());
    }
    Ok(())
}

/// A path with `~/` (or `~` alone) at its start in the home folder.
fn home(path: PathBuf) -> Result<PathBuf, Error> {
    let Ok(rest) = path.strip_prefix("~") else { return Ok(path) };
    Ok(PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(rest))
}

/// The top folder of the working tree that holds `dir`.
fn working_tree(dir: PathBuf) -> Result<PathBuf, Error> {
    let dir = std::path::absolute(&dir)?;
    git::Git::top_level(&dir).ok_or_else(|| format!("{} is not in a git working tree", dir.display()).into())
}

/// Asks the live server of the working tree to keep a snapshot. Exit 0 also when no server runs.
fn snapshot_now(repo: &Path) -> Result<ExitCode, Error> {
    let Some(running) = server_file::ServerFile::of(&git::Git::new(repo))?.running() else {
        eprintln!("snapshot: no larch server runs for {}", repo.display());
        return Ok(ExitCode::SUCCESS);
    };
    let (status, body) = server_file::post(running.port, "/api/snapshot")?;
    println!("{body}");
    Ok(if status == 200 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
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
