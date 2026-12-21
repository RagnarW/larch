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
mod lock;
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
        /// Wait this many milliseconds before the first build (for tests of the page that waits for it).
        #[arg(long, hide = true)]
        start_delay_ms: Option<u64>,
        /// Another process (`larch open`) opened the page: a first build that fails waits for it, as with no
        /// --no-open.
        #[arg(long, hide = true)]
        page_opened: bool,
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
    /// Show a source in the browser: the page of its running server, or a new server in the background. A source is a
    /// path to a working tree, or a link (as for `serve`). Prints the address. For an agent that shows the user a pull
    /// request, a branch or a folder. A server that `open` starts stops when no page has been open for 30 minutes.
    Open {
        /// The source. Default: the working tree that holds the current folder.
        source: Option<String>,
        /// Only print the address.
        #[arg(long)]
        no_open: bool,
        /// The idle time of a new server, in milliseconds (for tests).
        #[arg(long, hide = true)]
        idle_ms: Option<u64>,
    },
    /// List the larch servers that run: the address and the source of each.
    Ls,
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
            start_delay_ms,
            page_opened,
            no_local,
            no_open,
            proposals,
        } => {
            let quiet = quiet_ms.map_or(Duration::from_secs(quiet), Duration::from_millis);
            let options = live::Options {
                pr,
                base,
                local: !no_local,
                quiet,
                proposals,
                remote: None,
                reload: None,
                progress: Default::default(),
            };
            let settings = live_server::Settings {
                port,
                open: !no_open,
                interval: Duration::from_secs(interval),
                tick: Duration::from_millis(tick_ms),
                idle: idle_ms.map(Duration::from_millis),
                source: None,
                start_delay: start_delay_ms.map(Duration::from_millis),
                page_opened,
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
        Command::Open { source, no_open, idle_ms } => {
            let idle = idle_ms.map_or(IDLE, Duration::from_millis);
            open(source.as_deref().unwrap_or("."), !no_open, idle).map(|()| ExitCode::SUCCESS)
        }
        Command::Ls => {
            for server in server_file::list() {
                println!("{}  {}", server.url(), label(&server));
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Stop { source } => stop_source(source.as_deref().unwrap_or(".")),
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
        let top = working_tree(home(path)?)?;
        let larch_dir = git::Git::new(&top).git_dir()?.join("larch");
        std::fs::create_dir_all(&larch_dir)?;
        let Some(_lock) = hold_server(&larch_dir.join("server.lock"), &top, settings.open)? else { return Ok(()) };
        return live_server::run(&top, options, settings);
    }
    let label = source.to_string();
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
    settings.source = Some(label);
    // A server of this source runs, or starts: show it, and leave its working tree as it is.
    let dir = clones.worktree_dir(&slug, &target)?;
    let Some(_lock) = hold_server(&clones.serve_lock(&slug, &target)?, &dir, settings.open)? else { return Ok(()) };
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

/// The lock of the server of the working tree `dir`, held while it runs. When another process holds it, that server
/// runs or starts: wait until it serves, show it, and give None. When it stops before it serves, the lock is free, and
/// this process takes it.
fn hold_server(lock: &Path, dir: &Path, open: bool) -> Result<Option<lock::Lock>, Error> {
    if let Some(held) = lock::Lock::try_take(lock)? {
        return Ok(Some(held));
    }
    let started = std::time::Instant::now();
    let mut told = false;
    while started.elapsed() < START_LIMIT {
        // `.git` is a folder in a clone of the user's, a file in a working tree of the cache.
        if dir.join(".git").exists() && live_server::show_running(dir, open)? {
            return Ok(None);
        }
        if let Some(held) = lock::Lock::try_take(lock)? {
            return Ok(Some(held));
        }
        if !told {
            println!("Another larch server of {} is starting: waiting for it …", dir.display());
            told = true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("the other larch server of {} has not started after {} s", dir.display(), START_LIMIT.as_secs()).into())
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

/// The longest wait of `open` for a new server to answer: a first clone of a large repository.
const START_LIMIT: Duration = Duration::from_secs(20 * 60);

/// Shows a source: the running server, or a new `larch serve` in a session of its own (it runs on when this process
/// ends), with its output in `logs/` of the state folder. Waits until it serves, then prints the address and opens it
/// when `browser`.
fn open(input: &str, browser: bool, idle: Duration) -> Result<(), Error> {
    let source = source::parse(input)?;
    // A path goes to the server as an absolute path: the server runs in another folder.
    let argument = match &source {
        source::Source::Local { path } => {
            let top = working_tree(home(path.clone())?)?;
            top.to_str().ok_or_else(|| format!("a path that is not UTF-8: {}", top.display()))?.to_string()
        }
        other => other.to_string(),
    };
    let dir = source_dir(source)?;
    let running = || {
        dir.join(".git").exists().then(|| server_file::ServerFile::of(&git::Git::new(&dir)).ok()?.running()).flatten()
    };
    // One limit for the whole wait: a first clone of a large repository, then its first build.
    let deadline = std::time::Instant::now() + START_LIMIT;
    let mut page = Page { browser, shown: None };
    let mut child: Option<(std::process::Child, PathBuf)> = None;
    let mut starts = 0;
    loop {
        if let Some(running) = running() {
            let ours = child.as_mut().filter(|(c, _)| c.id() == running.pid).map(|(c, log)| (c, log.as_path()));
            if wait_built(&running, &mut page, &argument, ours, deadline)? {
                return Ok(());
            }
        }
        // No server, or one of another process that failed or ended: this `open` starts one, once more at most.
        if let Some((process, log)) = &mut child {
            if let Some(status) = process.try_wait()? {
                // It can have shown a server that another `open` started at the same time, and exited.
                if running().is_some() {
                    continue;
                }
                if status.success() && starts < 2 {
                    child = None;
                    continue;
                }
                return Err(ended(status, log).into());
            }
        } else if running().is_none() {
            if starts == 2 {
                return Err(
                    format!("the larch server of {} ended twice before its first build", escaped(&argument)).into()
                );
            }
            starts += 1;
            child = Some(start(&argument, idle, browser)?);
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("the server has not started after {} s", START_LIMIT.as_secs()).into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Starts `larch serve` of a source in a session of its own, with its output in a new log file: the process, and the
/// log file.
fn start(argument: &str, idle: Duration, browser: bool) -> Result<(std::process::Child, PathBuf), Error> {
    let (log, output) = server_file::log_file(argument)?;
    println!("Starting a larch server for {} (output in {}) …", escaped(argument), log.display());
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.args(["serve", argument, "--no-open", "--idle-ms", &idle.as_millis().to_string()]);
    if browser {
        command.arg("--page-opened");
    }
    command.stdin(std::process::Stdio::null()).stdout(output.try_clone()?).stderr(output);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid, getrlimit and fcntl are safe to call in the child after fork: they allocate nothing.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                // The server runs on for 30 minutes, and git starts a daemon of its own for a working tree: no file
                // that this process inherited may go with them. Without this, an output pipe that leaked into `open`
                // (another thread of its parent started a process at the same time) stays open in that daemon, and
                // a parent that reads the pipe to its end never ends. 0, 1 and 2 are set already.
                let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                let top = match libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) {
                    0 => limit.rlim_cur.min(65_536) as libc::c_int,
                    _ => 1_024,
                };
                for fd in 3..top {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }
    }
    Ok((command.spawn()?, log))
}

/// What a server process that `open` started says when it ends: the last lines of its log, which end with the error.
fn ended(status: std::process::ExitStatus, log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let what = match (text.contains("Serving http"), status.code()) {
        (true, Some(1)) => "the first build failed",
        (true, _) => "the server ended before its first build was done",
        (false, _) => "the server did not start",
    };
    let last: Vec<&str> = text.lines().rev().take(5).collect();
    format!("{what} ({status}):\n{}", last.into_iter().rev().collect::<Vec<_>>().join("\n"))
}

/// The page of `open`: shown in the browser, once for each server, when `browser`.
struct Page {
    browser: bool,
    shown: Option<String>,
}

/// Waits for the first build of a server that answers: prints each step when it starts, and opens the page at once
/// when `browser` (it shows the steps too). Then it shows the server (true), or returns the error of the build, so
/// that a caller never gets the address of a server that has ended. False: a server of another process failed (an
/// earlier try: it waits until it has gone) or ended, so the caller can start another. `ours`: the process of the
/// server and its log, when this `open` started it.
fn wait_built(
    running: &server_file::Entry,
    page: &mut Page,
    source: &str,
    mut ours: Option<(&mut std::process::Child, &Path)>,
    deadline: std::time::Instant,
) -> Result<bool, Error> {
    let url = running.url();
    let mut printed = 0;
    loop {
        let status = server_file::get(running.port, "/api/status")
            .ok()
            .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(&body).ok());
        if let Some(status) = &status {
            if let Some(failed) = status["failed"].as_str() {
                if ours.is_some() {
                    return Err(format!("the first build failed: {}", escaped(failed)).into());
                }
                while running.answers() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(200));
                }
                return Ok(false);
            }
            // Not the page of an earlier failure.
            if page.browser && page.shown.as_ref() != Some(&url) {
                serve::open_browser(&url);
                page.shown = Some(url.clone());
            }
            let Some(building) = status.get("building") else {
                show(&url, false, source)?;
                return Ok(true);
            };
            let steps = building["steps"].as_array().map_or(&[][..], Vec::as_slice);
            for step in steps.iter().skip(printed) {
                println!("  {}", escaped(step.as_str().unwrap_or_default()));
            }
            printed = printed.max(steps.len());
        }
        match &mut ours {
            Some((child, log)) => {
                if let Some(code) = child.try_wait()? {
                    return Err(ended(code, log).into());
                }
            }
            // A server of another process: its file goes when it ends.
            None if status.is_none() && !running.answers() => return Ok(false),
            None => {}
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("the first build has not ended after {} s; see {url}", START_LIMIT.as_secs()).into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Prints how to stop the server, then its address (the last line: an agent reads it), and opens it in the browser
/// when `browser`.
fn show(url: &str, browser: bool, source: &str) -> Result<(), Error> {
    println!("Stop it with: {}", stop_command(source, url));
    println!("{url}");
    if browser {
        serve::open_browser(url);
    }
    Ok(())
}

/// `s` in single quotes for a shell: a `'` in it ends the quotes, is escaped, and starts them again.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Stops the server of a source: a path, a link, or the address of its page (`http://127.0.0.1:PORT/…`, from the list
/// of the user's servers). When no server runs for it, says so and lists the servers that run.
///
/// A source that is no source (no argument in a folder that is no working tree, as the terminal where `open` ran
/// often is): the error, then the servers that run, and exit 1.
fn stop_source(input: &str) -> Result<ExitCode, Error> {
    let page = ["http://127.0.0.1:", "http://localhost:"].iter().find_map(|start| input.strip_prefix(start));
    if let Some(rest) = page {
        let port: Option<u16> = rest.split(['/', '#', '?']).next().and_then(|p| p.parse().ok());
        let running = server_file::list().into_iter().find(|s| Some(s.port) == port);
        match running {
            Some(server) => stop(Path::new(&server.repo))?,
            None => no_server(input),
        }
        return Ok(ExitCode::SUCCESS);
    }
    match source::parse(input).and_then(source_dir) {
        Ok(dir) => stop(&dir).map(|()| ExitCode::SUCCESS),
        Err(e) => {
            eprintln!("larch: {e}");
            list_running();
            Ok(ExitCode::FAILURE)
        }
    }
}

/// `s` with control characters escaped: a folder name can hold them, and they must not drive the terminal.
fn escaped(s: &str) -> String {
    s.chars().flat_map(|c| if c.is_control() { c.escape_default().collect() } else { vec![c] }).collect()
}

/// The source of a server as its user named it, escaped.
fn label(server: &server_file::Entry) -> String {
    escaped(server.source.as_deref().unwrap_or(&server.repo))
}

/// The command that stops the server of `source` at `url`. A source with a control character (a folder name can hold
/// one) is not printed: its escaped form would name another folder, so the command names the address of the page.
fn stop_command(source: &str, url: &str) -> String {
    match source.chars().any(char::is_control) {
        true => format!("larch stop {url}"),
        false => format!("larch stop {}", quoted(source)),
    }
}

/// Says that no server runs for `what`, and lists the servers that run, with the command that stops each.
fn no_server(what: &str) {
    println!("No larch server runs for {}.", escaped(what));
    list_running();
}

/// The servers that run, each with the command that stops it.
fn list_running() {
    let running = server_file::list();
    if !running.is_empty() {
        println!("These run:");
        for server in running {
            let source = server.source.as_deref().unwrap_or(&server.repo);
            println!("  {}  {}", server.url(), stop_command(source, &server.url()));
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
        no_server(&dir.display().to_string());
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

/// The snapshot of one commit. One analyser for two snapshots keeps the facts of the first in memory for the second:
/// the cache writes them later.
fn snapshot(git: &mut git::Git, commit: &str, cache: &dyn Cache, analyser: &JavaAnalyser) -> Result<Snapshot, Error> {
    let files = git.files(commit)?;
    analyser.analyse(&files, git, cache)
}

fn facts(repo: &std::path::Path, at: &str) -> Result<ExitCode, Error> {
    let mut git = git::Git::new(repo);
    let Some(commit) = git.resolve(at)? else {
        eprintln!("larch facts: {at} is not a commit in {}", repo.display());
        return Ok(ExitCode::FAILURE);
    };
    let snapshot = with_cache(|cache| snapshot(&mut git, &commit, cache, &JavaAnalyser::default()))?;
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
    // One cache and one analyser for both: the second snapshot finds the facts of the first in the memory of the
    // analyser, also before the writer of the cache has written them.
    let analyser = JavaAnalyser::default();
    let (a, b) = with_cache(|cache| {
        Ok((snapshot(&mut git, &from_commit, cache, &analyser)?, snapshot(&mut git, &to_commit, cache, &analyser)?))
    })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A source in the stop command that `open` prints goes to a shell: a `'` in a path must not end the quotes.
    #[test]
    fn a_source_is_quoted_for_a_shell() {
        assert_eq!(quoted("https://github.com/o/r/pull/1"), "'https://github.com/o/r/pull/1'");
        assert_eq!(quoted("/Users/me/it's here"), r"'/Users/me/it'\''s here'");
        let shell = std::process::Command::new("sh")
            .args(["-c", &format!("printf %s {}", quoted("a'b $(x) ;c"))])
            .output()
            .expect("sh runs");
        assert_eq!(String::from_utf8_lossy(&shell.stdout), "a'b $(x) ;c");
    }

    /// A source with a control character is not printed in a command: its escaped form would name another folder.
    #[test]
    fn a_stop_command_names_the_page_when_the_source_has_a_control_character() {
        let url = "http://127.0.0.1:5000/";
        assert_eq!(stop_command("o/r@main", url), "larch stop 'o/r@main'");
        assert_eq!(stop_command("/tmp/a\nb", url), "larch stop http://127.0.0.1:5000/");
        assert_eq!(stop_command("/tmp/a\u{1b}[31mb", url), "larch stop http://127.0.0.1:5000/");
        assert_eq!(escaped("a\u{1b}[31mb\n"), "a\\u{1b}[31mb\\n");
    }
}
