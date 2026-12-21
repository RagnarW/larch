//! Read-only access to a git repository through the `git` command.

use larch_core::{BlobSource, Error, MAX_BLOB, SourceFile};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

thread_local! {
    /// The git processes that this thread started: a test counts them, to see that an update does not start one for
    /// each commit.
    static STARTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of git processes that the current thread started through [`Git`].
#[cfg(test)]
pub fn started() -> usize {
    STARTED.with(|n| n.get())
}

pub struct Git {
    repo: PathBuf,
    /// The git folder of the working tree, asked once: the tick reads files in it, and each question is a process.
    dir: std::sync::OnceLock<PathBuf>,
    /// The answers of git for questions about commits by their SHA: a commit never changes, so the answer stays.
    answers: std::sync::Mutex<HashMap<String, String>>,
    /// At most this many answers are kept. Past it the list starts again.
    max_answers: usize,
    /// The git folder that all working trees of the repository share, asked once.
    common_dir: std::sync::OnceLock<PathBuf>,
    /// What the history looked like when the answers were kept: see [`Git::history_stamp`].
    stamp: std::sync::Mutex<String>,
    /// The promisor remote of a partial clone (the clone cache): blobs can be missing, and are fetched from it in
    /// batches. None for a full clone. Asked once.
    partial: std::sync::OnceLock<Option<String>>,
}

const MAX_ANSWERS: usize = 4096;

/// The arguments of a git command, with `--no-ext-diff` and `--no-textconv` after a `diff` or a `log`: they stop the
/// external diff and the textconv drivers of the config. The output that Larch asks for (names, a status) runs neither
/// today; the options keep it so when a call changes.
fn no_programs<'a>(args: &[&'a str]) -> Vec<&'a str> {
    match args.split_first() {
        Some((&command, rest)) if command == "diff" || command == "log" => {
            [command, "--no-ext-diff", "--no-textconv"].into_iter().chain(rest.iter().copied()).collect()
        }
        _ => args.to_vec(),
    }
}

/// Git in `dir`, with the options that every call of Larch has: see [`Git::command`]. In a process that serves a clone
/// of the cache, also [`isolate`].
pub fn git_in(dir: &Path) -> Command {
    let mut command = git_plain(dir);
    if ISOLATED.load(std::sync::atomic::Ordering::Relaxed) {
        isolate(&mut command, test_github().is_some());
    }
    command
}

/// [`git_in`] with no [`isolate`]: for a caller that isolates the command itself (`clones`).
pub fn git_plain(dir: &Path) -> Command {
    STARTED.with(|n| n.set(n.get() + 1));
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args([
        "-c",
        "core.quotePath=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "log.showSignature=false",
    ]);
    command
}

/// The folder that the tests use in place of GitHub (`LARCH_TEST_GITHUB`, `file:///…/github.com/`). Only in a debug
/// build: a release build always uses GitHub, over https.
pub fn test_github() -> Option<String> {
    if cfg!(debug_assertions) { std::env::var("LARCH_TEST_GITHUB").ok() } else { None }
}

/// Set when the process serves a clone of the cache: then every git call is [`isolate`]d.
static ISOLATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From now on, every git call of this process is [`isolate`]d. For a process that serves one clone of the cache.
pub fn isolate_process() {
    ISOLATED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The empty tree of git (SHA-1). As the source of the attributes it gives none.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Git for a clone of the cache, whose content is hostile and whose config Larch writes (see `clones`).
///
/// - No `GIT_*` variable of the environment counts but `GIT_EXEC_PATH` and `GIT_TRACE*`: `GIT_DIR` and its kin would
///   send the call to another repository (the user's, when Larch runs from a hook), `GIT_CONFIG_PARAMETERS` would bring
///   config back.
/// - No config of the user or the system: a global `url.*.insteadOf` (ssh for GitHub, common), a credential helper, a
///   proxy or a filter driver does not count.
/// - No attributes (the empty tree is their source), so no filter and no line-end change runs, also for a
///   `.gitattributes` in the tree. A checkout writes a symbolic link of the tree as a plain file.
/// - Only https, no submodules, no file system monitor, and no prompt. `allow_file`: `file://` too, for the tests.
pub fn isolate(command: &mut Command, allow_file: bool) {
    for (key, _) in std::env::vars_os() {
        if let Some(key) = key.to_str()
            && key.starts_with("GIT_")
            && key != "GIT_EXEC_PATH"
            && !key.starts_with("GIT_TRACE")
        {
            command.env_remove(key);
        }
    }
    let mut config = vec![
        ("protocol.allow", "never"),
        ("protocol.https.allow", "always"),
        ("submodule.recurse", "false"),
        ("core.fsmonitor", "false"),
        ("core.symlinks", "false"),
    ];
    if allow_file {
        config.push(("protocol.file.allow", "always"));
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_ATTR_SOURCE", EMPTY_TREE)
        .env("GIT_CONFIG_COUNT", config.len().to_string());
    for (n, (key, value)) in config.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{n}"), key).env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
}

fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Git {
    /// The working tree, as the caller named it.
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    pub fn new(repo: &Path) -> Self {
        Self {
            repo: repo.to_path_buf(),
            dir: std::sync::OnceLock::new(),
            answers: Default::default(),
            max_answers: MAX_ANSWERS,
            common_dir: std::sync::OnceLock::new(),
            stamp: Default::default(),
            partial: std::sync::OnceLock::new(),
        }
    }

    /// Git in the repository. Paths come out as they are: git quotes a path outside ASCII by default, and such a path
    /// would not match the path of the same file in other output.
    ///
    /// The config of a repository can name programs that git runs, and Larch reads repositories that someone else can
    /// have set up. So no hook runs (`fetch` and `update-ref` run `reference-transaction`, `add` runs
    /// `post-index-change`), and `log` checks no signature (that runs `gpg.program`). A `diff` or a `log` through
    /// [`Git::run`] also takes the options of [`no_programs`]. Other config of the repository (filters, `insteadOf`,
    /// ssh) still counts: the repository is the user's own clone.
    fn command(&self) -> Command {
        git_in(&self.repo)
    }

    /// The full SHA of a commit, or `None` when `rev` is not a commit.
    pub fn resolve(&self, rev: &str) -> Result<Option<String>, Error> {
        // In a partial clone, a missing commit is not fetched here (with all its trees): the caller fetches what lacks.
        let output = self
            .command()
            .args(["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
            .env("GIT_NO_LAZY_FETCH", "1")
            .output()?;
        Ok(output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    /// The URL of the remote `origin`.
    pub fn origin_url(&self) -> Result<String, Error> {
        Ok(self.run(&["remote", "get-url", "origin"])?.trim().to_string())
    }

    /// The default branch of `origin` from `refs/remotes/origin/HEAD`, which `git clone` sets. `None` when the clone
    /// lacks it.
    pub fn default_branch(&self) -> Option<String> {
        let output = self.command().args(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).output().ok()?;
        let target = String::from_utf8_lossy(&output.stdout);
        let name = target.trim().strip_prefix("refs/remotes/origin/").filter(|n| !n.is_empty())?;
        output.status.success().then(|| name.to_string())
    }

    /// Fetches refs from `origin`. Each ref is a full name (`refs/heads/<branch>`, `refs/pull/<n>/head`) and goes
    /// after `--`: as branch names come from GitHub, git never reads one as an option or a refspec with a `+` or a `:`.
    pub fn fetch(&self, refs: &[String]) -> Result<(), Error> {
        let mut args = vec!["fetch", "-q", "origin", "--"];
        args.extend(refs.iter().map(String::as_str));
        self.run(&args).map(|_| ())
    }

    /// The commit of the branch on `origin` now, asked over the network (`ls-remote`). `None` when it has no such
    /// branch.
    pub fn remote_head(&self, branch: &str) -> Result<Option<String>, Error> {
        let name = format!("refs/heads/{branch}");
        let out = self.run(&["ls-remote", "origin", "--", &name])?;
        Ok(out.lines().find_map(|l| l.split_once('\t').filter(|(_, r)| *r == name).map(|(sha, _)| sha.to_string())))
    }

    /// The top folder of the working tree that holds `dir`. `None` when `dir` is not in a working tree.
    pub fn top_level(dir: &Path) -> Option<PathBuf> {
        let output = git_in(dir).args(["rev-parse", "--show-toplevel"]).output().ok()?;
        let top = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && !top.is_empty()).then(|| PathBuf::from(top))
    }

    /// The git folder of this working tree: `.git`, or the folder of a linked working tree.
    pub fn git_dir(&self) -> Result<PathBuf, Error> {
        if let Some(dir) = self.dir.get() {
            return Ok(dir.clone());
        }
        let dir = PathBuf::from(self.run(&["rev-parse", "--absolute-git-dir"])?.trim());
        Ok(self.dir.get_or_init(|| dir).clone())
    }

    /// The path of a file in the git folder, for example `index`.
    pub fn git_path(&self, name: &str) -> Result<PathBuf, Error> {
        // The files that git keeps for each working tree are in its git folder: no process needed.
        if ["index.lock", "rebase-merge", "rebase-apply"].contains(&name) {
            return Ok(self.git_dir()?.join(name));
        }
        Ok(self.repo.join(self.run(&["rev-parse", "--git-path", name])?.trim()))
    }

    /// True when the repository has the commit.
    pub fn has_commit(&self, sha: &str) -> bool {
        self.resolve(sha).is_ok_and(|c| c.is_some())
    }

    /// HEAD as a commit SHA.
    pub fn head(&self) -> Result<String, Error> {
        Ok(self.run(&["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// The checked-out branch, or `None` when HEAD is detached.
    pub fn branch(&self) -> Option<String> {
        // HEAD of a checked-out branch is the file `ref: refs/heads/NAME`: no process needed.
        if let Ok(head) = std::fs::read_to_string(self.git_dir().ok()?.join("HEAD"))
            && let Some(name) = head.strip_prefix("ref: refs/heads/")
            && !name.trim().is_empty()
        {
            return Some(name.trim().to_string());
        }
        let output = self.command().args(["symbolic-ref", "--quiet", "--short", "HEAD"]).output().ok()?;
        let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && !name.is_empty()).then_some(name)
    }

    /// The short name of the branch that `origin/HEAD` points to, for example `origin/main`.
    pub fn origin_head(&self) -> Option<String> {
        let output =
            self.command().args(["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).output().ok()?;
        let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && !name.is_empty()).then_some(name)
    }

    /// The merge base, or `None` when the commits share no history.
    pub fn merge_base_or_none(&self, a: &str, b: &str) -> Option<String> {
        self.run(&["merge-base", a, b]).ok().map(|s| s.trim().to_string())
    }

    /// The number of commits on the first-parent chain from `from` (not included) to `to`.
    pub fn first_parent_count(&self, from: &str, to: &str) -> Result<usize, Error> {
        let range = format!("{from}..{to}");
        Ok(self.run_by_sha(&["rev-list", "--first-parent", "--count", &range], &[from, to])?.trim().parse()?)
    }

    /// The SHA, subject and body of each commit on the first-parent chain from `from` (not included) to `to`, oldest
    /// first. One git call.
    pub fn first_parent_messages(&self, from: &str, to: &str) -> Result<Vec<(String, String, String)>, Error> {
        let range = format!("{from}..{to}");
        let out = self
            .run_by_sha(&["log", "--first-parent", "--reverse", "--format=%H%x00%s%x00%b%x01", &range], &[from, to])?;
        Ok(out
            .split('\u{1}')
            .filter_map(|record| {
                let mut parts = record.trim_start().splitn(3, '\0');
                let (sha, subject, body) = (parts.next()?, parts.next()?, parts.next()?);
                (!sha.is_empty()).then(|| (sha.to_string(), subject.trim().to_string(), body.trim().to_string()))
            })
            .collect())
    }

    /// [commits only in `a`, commits only in `b`].
    pub fn ahead_behind(&self, a: &str, b: &str) -> Result<(usize, usize), Error> {
        let range = format!("{a}...{b}");
        let out = self.run_by_sha(&["rev-list", "--left-right", "--count", &range], &[a, b])?;
        let mut counts = out.split_whitespace().map(str::parse::<usize>);
        match (counts.next(), counts.next()) {
            (Some(Ok(left)), Some(Ok(right))) => Ok((left, right)),
            _ => Err(format!("git rev-list --left-right printed {out}").into()),
        }
    }

    /// The tree of a commit.
    pub fn tree(&self, commit: &str) -> Result<String, Error> {
        let spec = format!("{commit}^{{tree}}");
        Ok(self.run_by_sha(&["rev-parse", &spec], &[commit])?.trim().to_string())
    }

    /// True when the Java files of two trees are the same.
    pub fn same_java(&self, a: &str, b: &str) -> bool {
        a == b
            || self
                .command()
                .args(no_programs(&["diff", "--quiet", a, b, "--", "*.java"]))
                .status()
                .is_ok_and(|s| s.success())
    }

    /// The changed Java files between two commits, one on each line: the status letter, then the path.
    pub fn changed_java(&self, from: &str, to: &str) -> Result<String, Error> {
        Ok(self
            .run_by_sha(&["diff", "--name-status", from, to, "--", "*.java"], &[from, to])?
            .trim()
            .replace('\t', " "))
    }

    /// `git log` with the commits that changed `files`, for the log arguments `range`, newest first: for each commit a
    /// line `\x01SHA\tDATE\tSUBJECT`, then the files with their status.
    pub fn log_files(&self, files: &[&str], range: &[&str]) -> Result<String, Error> {
        let mut args = vec!["log", "--format=%x01%H%x09%cs%x09%s", "--name-status"];
        args.extend(range);
        args.push("--");
        args.extend(files);
        self.run(&args)
    }

    /// The files that differ between two commits or trees, without those in the folder `except`.
    pub fn changed_files(&self, from: &str, to: &str, except: &str) -> Result<Vec<String>, Error> {
        let exclude = format!(":!{except}");
        Ok(self.run(&["diff", "--name-only", from, to, "--", ".", &exclude])?.lines().map(String::from).collect())
    }

    /// True for a local branch, or a branch of `origin`.
    pub fn branch_exists(&self, name: &str) -> bool {
        ["refs/heads/", "refs/remotes/origin/"].iter().any(|prefix| {
            self.command()
                .args(["show-ref", "--verify", "--quiet", &format!("{prefix}{name}")])
                .status()
                .is_ok_and(|s| s.success())
        })
    }

    /// The tree of the working tree now, with the changes that are not committed and the new files. It is written
    /// through a copy of the index, so the index of the user does not change.
    pub fn work_tree_tree(&self) -> Result<String, Error> {
        let dir = self.git_dir()?.join("larch");
        std::fs::create_dir_all(&dir)?;
        let index = dir.join(format!("check-index-{}", std::process::id()));
        let user_index = self.git_path("index")?;
        if user_index.is_file() {
            std::fs::copy(&user_index, &index)?;
        }
        let tree = self
            .run_with_index(&index, &["add", "-A"])
            .and_then(|_| self.run_with_index(&index, &["write-tree"]))
            .map(|t| t.trim().to_string());
        let _ = std::fs::remove_file(&index);
        tree
    }

    /// The commit time of a commit, as an ISO time with its offset.
    pub fn commit_time(&self, commit: &str) -> Result<String, Error> {
        Ok(self.run_by_sha(&["log", "-1", "--format=%cI", commit, "--"], &[commit])?.trim().to_string())
    }

    /// Runs git with another index file, so that the user's index is never changed. It uses the file system monitor and
    /// the untracked cache of git, for these calls only: a status check on 21,000 files takes 0.05 s instead of 1 s.
    /// Side effect: git starts its `fsmonitor--daemon` for the repository. The config of the user stays as it is.
    pub fn run_with_index(&self, index: &Path, args: &[&str]) -> Result<String, Error> {
        let output = self
            .command()
            .args(["-c", "core.fsmonitor=true", "-c", "core.untrackedCache=true"])
            .env("GIT_INDEX_FILE", index)
            .args(args)
            .output()?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Stages the changes of exactly these paths in the index file, as `add -A` does for them: a changed file, a new
    /// file or folder, a deleted path. The paths are literal (no globs). Unlike `add -A` for the whole tree, it does not
    /// walk the folders that have no change: on 21,000 files, 0.02 s instead of 0.9 s.
    pub fn add_paths(&self, index: &Path, paths: &[String]) -> Result<(), Error> {
        let mut args = vec!["--literal-pathspecs", "add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.run_with_index(index, &args).map(|_| ())
    }

    /// Makes a commit of `tree` on `parent` that no branch points to, with a fixed author.
    pub fn commit_tree(&self, tree: &str, parent: &str, message: &str) -> Result<String, Error> {
        let output = self
            .command()
            .args(["commit-tree", tree, "-p", parent, "-m", message])
            .env("GIT_AUTHOR_NAME", "larch")
            .env("GIT_AUTHOR_EMAIL", "larch@localhost")
            .env("GIT_COMMITTER_NAME", "larch")
            .env("GIT_COMMITTER_EMAIL", "larch@localhost")
            .output()?;
        if !output.status.success() {
            return Err(format!("git commit-tree failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Runs git and gives its output, or an error with its message.
    fn run(&self, args: &[&str]) -> Result<String, Error> {
        let output = self.command().args(no_programs(args)).output()?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The times of the things that change the answer about a commit that stays the same: a deepened or unshallowed
    /// clone (`shallow`: other parents), and replace refs (`refs/replace`, loose or in `packed-refs`: another commit).
    fn history_stamp(&self) -> String {
        let dir = match self.common_dir.get() {
            Some(dir) => dir.clone(),
            None => {
                let Ok(out) = self.run(&["rev-parse", "--git-common-dir"]) else { return String::new() };
                self.common_dir.get_or_init(|| self.repo.join(out.trim())).clone()
            }
        };
        ["shallow", "packed-refs", "refs/replace"]
            .iter()
            .map(|name| match std::fs::metadata(dir.join(name)).and_then(|m| m.modified()) {
                Ok(time) => format!("{time:?}"),
                Err(_) => "-".to_string(),
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    /// Like [`Git::run`], for a question about the commits `shas` that `args` name. The answer is kept when every one
    /// is a full SHA (a branch name or `HEAD` can move, so a question that names one is asked each time).
    fn run_by_sha(&self, args: &[&str], shas: &[&str]) -> Result<String, Error> {
        if !shas.iter().all(|s| is_sha(s)) {
            return self.run(args);
        }
        let key = args.join("\0");
        let stamp = self.history_stamp();
        {
            // The history changed under the answers (a deepened clone, a replace ref): they are no longer true.
            let mut kept = self.stamp.lock().expect("the stamp is not poisoned");
            if *kept != stamp {
                *kept = stamp;
                self.answers.lock().expect("the answers are not poisoned").clear();
            }
        }
        if let Some(answer) = self.answers.lock().expect("the answers are not poisoned").get(&key) {
            return Ok(answer.clone());
        }
        let answer = self.run(args)?;
        let mut answers = self.answers.lock().expect("the answers are not poisoned");
        if answers.len() >= self.max_answers {
            answers.clear();
        }
        answers.insert(key, answer.clone());
        Ok(answer)
    }

    pub fn merge_base(&self, a: &str, b: &str) -> Result<String, Error> {
        Ok(self.run_by_sha(&["merge-base", a, b], &[a, b])?.trim().to_string())
    }

    /// Exit 0: an ancestor; exit 1: not one; else an error, for example an unknown commit.
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        let output = self.command().args(["merge-base", "--is-ancestor", ancestor, descendant]).output()?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => {
                Err(format!("git merge-base --is-ancestor failed: {}", String::from_utf8_lossy(&output.stderr).trim())
                    .into())
            }
        }
    }

    /// The commits on the first-parent chain from `from` (not included) to `to` (included), oldest first.
    pub fn first_parent_chain(&self, from: &str, to: &str) -> Result<Vec<String>, Error> {
        let range = format!("{from}..{to}");
        let out = self.run_by_sha(&["rev-list", "--first-parent", "--reverse", &range], &[from, to])?;
        Ok(out.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
    }

    pub fn parents(&self, commit: &str) -> Result<Vec<String>, Error> {
        let out = self.run_by_sha(&["rev-list", "--parents", "-n", "1", commit], &[commit])?;
        Ok(out.split_whitespace().skip(1).map(str::to_string).collect())
    }

    /// The subject and the body of a commit message, each without white space at the ends.
    pub fn message(&self, commit: &str) -> Result<(String, String), Error> {
        let out = self.run_by_sha(&["log", "-1", "--format=%s%x00%b", commit], &[commit])?;
        let (subject, body) = out.split_once('\0').unwrap_or((&out, ""));
        Ok((subject.trim().to_string(), body.trim().to_string()))
    }

    /// All files of a commit.
    pub fn files(&self, commit: &str) -> Result<Vec<SourceFile>, Error> {
        let output = self.command().args(["ls-tree", "-r", "-z", "--full-tree", commit]).output()?;
        if !output.status.success() {
            return Err(format!("git ls-tree failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
        }
        let mut files = Vec::new();
        for entry in output.stdout.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let entry = String::from_utf8_lossy(entry);
            let Some((meta, path)) = entry.split_once('\t') else { continue };
            let mut fields = meta.split(' ');
            if let (Some(_mode), Some("blob"), Some(blob)) = (fields.next(), fields.next(), fields.next()) {
                files.push(SourceFile { path: path.to_string(), blob: blob.to_string() });
            }
        }
        Ok(files)
    }

    /// The Java files that git sees as renamed between two commits (`git diff -M`): old path → new path.
    pub fn renames(&self, from: &str, to: &str) -> Result<BTreeMap<String, String>, Error> {
        let output = self.run_by_sha(
            &["diff", "-M", "--name-status", "--diff-filter=R", "-z", from, to, "--", "*.java"],
            &[from, to],
        )?;
        // "R<score>" NUL old NUL new NUL, for each rename.
        let fields: Vec<String> = output.split('\0').filter(|f| !f.is_empty()).map(str::to_string).collect();
        Ok(fields
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|[s, _, _]| s.starts_with('R'))
            .map(|[_, old, new]| (old.clone(), new.clone()))
            .collect())
    }
}

impl Git {
    /// In a partial clone, fetches the blobs of `ids` that are not here, in one batch. Else `cat-file --batch` would
    /// fetch each missing blob on its own: one round trip for each file of a large tree. Nothing to do in a full clone.
    fn fetch_missing_blobs(&self, ids: &[&str]) -> Result<(), Error> {
        let remote = self.partial.get_or_init(|| {
            let remote = self.run(&["config", "--get", "extensions.partialClone"]).ok()?;
            Some(remote.trim().to_string()).filter(|r| !r.is_empty())
        });
        let Some(remote) = remote else { return Ok(()) };
        if ids.is_empty() {
            return Ok(());
        }
        let request: Vec<u8> = ids.iter().flat_map(|id| format!("{id}\n").into_bytes()).collect();
        // `GIT_NO_LAZY_FETCH`: report a missing object, do not fetch it.
        let checked = self.with_input(&["cat-file", "--batch-check"], request, &[("GIT_NO_LAZY_FETCH", "1")])?;
        let missing: Vec<u8> = checked
            .lines()
            .filter_map(|line| line.strip_suffix(" missing"))
            .flat_map(|id| format!("{id}\n").into_bytes())
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        // What the lazy fetch of git does, for all of them at once.
        let args = [
            "-c",
            "fetch.negotiationAlgorithm=noop",
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            "--recurse-submodules=no",
            "--filter=blob:none",
            "--stdin",
            "--",
            remote,
        ];
        self.with_input(&args, missing, &[]).map(|_| ())
    }

    /// Runs git with `input` on its stdin, written by a thread so that neither side waits on a full pipe.
    fn with_input(&self, args: &[&str], input: Vec<u8>, env: &[(&str, &str)]) -> Result<String, Error> {
        let mut command = self.command();
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let writer = std::thread::spawn(move || stdin.write_all(&input));
        let output = child.wait_with_output()?;
        writer.join().expect("the writer thread does not panic")?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

impl BlobSource for Git {
    /// Reads the blobs through one `git cat-file --batch` process. A thread writes the IDs while this one reads the
    /// content, so neither side waits on a full pipe. In a partial clone, the missing blobs are fetched first, in one
    /// batch.
    fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error> {
        self.fetch_missing_blobs(ids)?;
        let mut child = self
            .command()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let request: Vec<u8> = ids.iter().flat_map(|id| format!("{id}\n").into_bytes()).collect();
        let writer = std::thread::spawn(move || stdin.write_all(&request));
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut blobs = HashMap::with_capacity(ids.len());
        let mut header = String::new();
        for _ in ids {
            header.clear();
            if stdout.read_line(&mut header)? == 0 {
                break;
            }
            // "<id> blob <size>", or "<id> missing"
            let fields: Vec<&str> = header.split_whitespace().collect();
            let [id, "blob", size] = fields[..] else { continue };
            // At most MAX_BLOB + 1 bytes of a blob: no analyser parses a larger one. The rest, and the newline after
            // the content, are read and dropped.
            let size: u64 = size.parse()?;
            let kept = size.min(MAX_BLOB as u64 + 1);
            let mut content = vec![0; kept as usize];
            stdout.read_exact(&mut content)?;
            let rest = size - kept + 1;
            if std::io::copy(&mut (&mut stdout).take(rest), &mut std::io::sink())? != rest {
                return Err("git cat-file --batch ended within a blob".into());
            }
            blobs.insert(id.to_string(), content);
        }
        writer.join().expect("the writer thread does not panic")?;
        child.wait()?;
        Ok(blobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{git, java};

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().expect("a temp folder");
        let repo = root.path().join("repo");
        std::fs::create_dir(&repo).expect("the repo folder");
        git(&repo, &["init", "-q", "-b", "main"]);
        java(&repo, "A", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "A"]);
        (root, repo)
    }

    /// The processes that `f` starts.
    fn processes<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let before = started();
        let value = f();
        (value, started() - before)
    }

    /// A blob above [`MAX_BLOB`] comes cut after `MAX_BLOB + 1` bytes, and the blob after it in the same batch whole.
    #[test]
    fn a_blob_larger_than_the_limit_is_cut_and_the_next_one_read_whole() {
        let (_root, repo) = repo();
        let big = repo.join("m/src/main/java/p/Big.java");
        std::fs::write(&big, vec![b'x'; MAX_BLOB + 1000]).expect("a large file");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "Big"]);
        let blob = |path: &str| git(&repo, &["rev-parse", &format!("HEAD:{path}")]);
        let (big, small) = (blob("m/src/main/java/p/Big.java"), blob("m/src/main/java/p/A.java"));
        let blobs = Git::new(&repo).read_blobs(&[&big, &small]).expect("the blobs");
        assert_eq!(blobs[&big].len(), MAX_BLOB + 1);
        assert!(String::from_utf8_lossy(&blobs[&small]).contains("class A"), "{:?}", blobs[&small]);
    }

    #[test]
    fn a_question_about_commits_by_sha_is_asked_once() {
        let (_root, repo) = repo();
        let first = git(&repo, &["rev-parse", "HEAD"]);
        java(&repo, "B", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "B message\n\nbody"]);
        let second = git(&repo, &["rev-parse", "HEAD"]);
        let g = Git::new(&repo);
        let _ = g.history_stamp(); // asks for the shared git folder, once
        let (parents, asked) = processes(|| g.parents(&second).expect("parents"));
        assert_eq!((parents.clone(), asked), (vec![first.clone()], 1));
        assert_eq!(processes(|| g.parents(&second).expect("parents")), (parents, 0), "the second time: no process");
        let (message, asked) = processes(|| g.message(&second).expect("message"));
        assert_eq!((message.0.as_str(), asked), ("B message", 1));
        assert_eq!(processes(|| g.message(&second).expect("message")).1, 0);
        assert_eq!(processes(|| g.merge_base(&first, &second).expect("merge base")).1, 1);
        assert_eq!(processes(|| g.merge_base(&first, &second).expect("merge base")).1, 0);
        assert_eq!(processes(|| g.first_parent_count(&first, &second).expect("count")), (1, 1));
        assert_eq!(processes(|| g.first_parent_count(&first, &second).expect("count")), (1, 0));
        assert_eq!(processes(|| g.first_parent_messages(&first, &second).expect("log")).1, 1);
        assert_eq!(processes(|| g.first_parent_messages(&first, &second).expect("log")).1, 0);
        assert_eq!(processes(|| g.changed_java(&first, &second).expect("changed")).1, 1);
        assert_eq!(processes(|| g.changed_java(&first, &second).expect("changed")).1, 0);
        assert_eq!(processes(|| g.renames(&first, &second).expect("renames")).1, 1);
        assert_eq!(processes(|| g.renames(&first, &second).expect("renames")).1, 0);
        assert_eq!(processes(|| g.first_parent_chain(&first, &second).expect("chain")).1, 1);
        assert_eq!(processes(|| g.first_parent_chain(&first, &second).expect("chain")).1, 0);
        assert_eq!(processes(|| g.ahead_behind(&first, &second).expect("ahead")).1, 1);
        assert_eq!(processes(|| g.ahead_behind(&first, &second).expect("ahead")).1, 0);
        assert_eq!(processes(|| g.tree(&second).expect("tree")).1, 1);
        assert_eq!(processes(|| g.tree(&second).expect("tree")).1, 0);
        assert_eq!(processes(|| g.commit_time(&second).expect("time")).1, 1);
        assert_eq!(processes(|| g.commit_time(&second).expect("time")).1, 0);
    }

    /// A branch name or HEAD can move, so a question that names one is asked each time.
    #[test]
    fn a_question_that_names_a_branch_is_asked_each_time() {
        let (_root, repo) = repo();
        let first = git(&repo, &["rev-parse", "HEAD"]);
        let g = Git::new(&repo);
        assert_eq!(g.parents("HEAD").expect("parents"), Vec::<String>::new());
        java(&repo, "B", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "B"]);
        assert_eq!(g.parents("HEAD").expect("parents"), vec![first.clone()], "HEAD moved");
        assert_eq!(g.first_parent_count("main~1", "main").expect("count"), 1);
        git(&repo, &["reset", "-q", "--hard", &first]);
        assert!(g.first_parent_count("main~1", "main").is_err(), "main moved, and main~1 does not exist now");
        assert_eq!(processes(|| g.parents("HEAD").expect("parents")).1, 1);
    }

    #[test]
    fn the_answers_start_again_after_the_limit() {
        let (_root, repo) = repo();
        let mut shas = vec![git(&repo, &["rev-parse", "HEAD"])];
        for i in 0..6 {
            git(&repo, &["commit", "-q", "--allow-empty", "-m", &format!("C{i}")]);
            shas.push(git(&repo, &["rev-parse", "HEAD"]));
        }
        let g = Git { max_answers: 3, ..Git::new(&repo) };
        for sha in &shas {
            g.message(sha).expect("message");
            assert!(g.answers.lock().expect("lock").len() <= 3, "at most 3 answers are kept");
        }
        // The first answer went when the list started again: it is asked again, then kept.
        assert_eq!(processes(|| g.message(&shas[0]).expect("message")).1, 1);
        assert_eq!(processes(|| g.message(&shas[0]).expect("message")).1, 0);
    }

    /// A deepened clone has other parents for the same commit, and a replace ref shows another commit.
    #[test]
    fn the_answers_go_when_the_clone_is_deepened_or_a_commit_is_replaced() {
        let (root, origin) = repo();
        let first = git(&origin, &["rev-parse", "HEAD"]);
        java(&origin, "B", "");
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "-q", "-m", "B"]);
        let tip = git(&origin, &["rev-parse", "HEAD"]);
        let clone = root.path().join("clone");
        git(root.path(), &["clone", "-q", "--depth=1", &format!("file://{}", origin.display()), "clone"]);
        let g = Git::new(&clone);
        assert_eq!(g.parents(&tip).expect("parents"), Vec::<String>::new(), "a shallow clone has no parent");
        assert_eq!(processes(|| g.parents(&tip).expect("parents")).1, 0, "and the answer is kept");
        git(&clone, &["fetch", "-q", "--unshallow"]);
        assert_eq!(g.parents(&tip).expect("parents"), vec![first.clone()], "after the unshallow: the parent");

        assert_eq!(g.message(&tip).expect("message").0, "B");
        git(&origin, &["commit", "-q", "--allow-empty", "-m", "Other"]);
        let other = git(&origin, &["rev-parse", "HEAD"]);
        git(&clone, &["fetch", "-q", "origin", "HEAD"]);
        git(&clone, &["replace", &tip, &other]);
        assert_eq!(g.message(&tip).expect("message").0, "Other", "a replace ref shows another commit");
        git(&clone, &["replace", "-d", &tip]);
        assert_eq!(g.message(&tip).expect("message").0, "B", "and its removal brings the commit back");
    }

    /// The key holds the order of the commits, and only a full SHA is kept.
    #[test]
    fn the_key_has_the_order_of_the_commits_and_a_name_that_looks_like_a_sha_is_not_kept() {
        let (_root, repo) = repo();
        let first = git(&repo, &["rev-parse", "HEAD"]);
        java(&repo, "B", "");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "B"]);
        let second = git(&repo, &["rev-parse", "HEAD"]);
        let g = Git::new(&repo);
        assert_eq!(g.changed_java(&first, &second).expect("changed"), "A m/src/main/java/p/B.java");
        assert_eq!(g.changed_java(&second, &first).expect("changed"), "D m/src/main/java/p/B.java");
        assert_eq!(g.ahead_behind(&first, &second).expect("ahead"), (0, 1));
        assert_eq!(g.ahead_behind(&second, &first).expect("ahead"), (1, 0));
        let short = &second[..12];
        assert_eq!(processes(|| g.parents(short).expect("parents")).1, 1);
        assert_eq!(processes(|| g.parents(short).expect("parents")).1, 1, "an abbreviated SHA is asked each time");
    }

    /// A script that adds its role to the file `ran`, so a test sees which programs git started.
    #[cfg(unix)]
    fn spy(dir: &Path, role: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(role);
        let ran = dir.join("ran");
        std::fs::write(&path, format!("#!/bin/sh\necho {role} >> '{}'\ncat > /dev/null\nexit 0\n", ran.display()))
            .expect("the script is written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("the script runs");
        path
    }

    /// The config of a repository can name programs that git runs: hooks, an external diff, a textconv driver, and the
    /// program that checks signatures. Larch reads a repository that someone else can have set up, so none of its git
    /// calls may start one. Each program runs with plain git, so the test shows that the setup is real. The calls of
    /// Larch run no external diff and no textconv also without their options (names and a status only), so this test
    /// does not see those options: `a_diff_and_a_log_take_the_options_that_stop_programs` does.
    #[cfg(unix)]
    #[test]
    fn the_config_of_the_repository_starts_no_program() {
        let (root, repo) = repo();
        let first = git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join(".gitattributes"), "*.java diff=spy\n").expect("the attributes are written");
        java(&repo, "A", "int a;");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "A changes"]);
        // A signed commit: a `gpgsig` header is enough for `log` to check it.
        let commit = git(&repo, &["cat-file", "commit", "HEAD"]);
        let (head, message) = commit.split_once("\n\n").expect("a commit has a message");
        let signed = format!(
            "{head}\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n iQ==\n -----END PGP SIGNATURE-----\n\n{message}\n"
        );
        let signed_file = root.path().join("signed");
        std::fs::write(&signed_file, signed).expect("the commit is written");
        let second = git(&repo, &["hash-object", "-t", "commit", "-w", signed_file.to_str().expect("UTF-8")]);
        git(&repo, &["update-ref", "refs/heads/main", &second]);
        let origin = root.path().join("origin.git");
        git(root.path(), &["clone", "-q", "--bare", repo.to_str().expect("UTF-8"), origin.to_str().expect("UTF-8")]);
        git(&repo, &["remote", "add", "origin", origin.to_str().expect("UTF-8")]);

        let spies = root.path().join("spies");
        let hooks = spies.join("hooks");
        std::fs::create_dir_all(&hooks).expect("the hooks folder");
        for hook in ["reference-transaction", "post-index-change"] {
            spy(&hooks, hook);
        }
        let config = [
            ("core.hooksPath", hooks.clone()),
            ("diff.external", spy(&spies, "external")),
            ("diff.spy.textconv", spy(&spies, "textconv")),
            ("gpg.program", spy(&spies, "gpg")),
        ];
        for (key, program) in &config {
            git(&repo, &["config", key, program.to_str().expect("UTF-8")]);
        }
        git(&repo, &["config", "log.showSignature", "true"]);
        let ran = || {
            std::fs::read_to_string(hooks.join("ran")).unwrap_or_default()
                + &std::fs::read_to_string(spies.join("ran")).unwrap_or_default()
        };

        let g = Git::new(&repo);
        let (tree1, tree2) = (g.tree(&first).expect("tree"), g.tree(&second).expect("tree"));
        g.message(&second).expect("message");
        g.commit_time(&second).expect("time");
        g.first_parent_messages(&first, &second).expect("messages");
        g.log_files(&["m"], &[&format!("{first}..{second}")]).expect("log");
        g.changed_java(&first, &second).expect("changed");
        g.renames(&first, &second).expect("renames");
        g.changed_files(&first, &second, ".larch").expect("changed files");
        assert!(!g.same_java(&tree1, &tree2));
        g.fetch(&["refs/heads/main".to_string()]).expect("fetch");
        Git::top_level(&repo).expect("the working tree");
        // A new file, so that `add -A` changes the index (and git starts `post-index-change`) with no monitor too.
        std::fs::write(repo.join("new.txt"), "new\n").expect("the file is written");
        g.work_tree_tree().expect("the tree of the working tree");
        assert_eq!(ran(), "", "Larch started a program of the repository");

        git(&repo, &["log", "-1"]);
        git(&repo, &["diff", &first, &second]);
        git(&repo, &["diff", "--no-ext-diff", &first, &second]);
        git(&repo, &["fetch", "-q", "origin", "refs/heads/main:refs/remotes/origin/main"]);
        let index = root.path().join("index");
        std::fs::copy(repo.join(".git/index"), &index).expect("the index is copied");
        let added = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["add", "-A"])
            .env("GIT_INDEX_FILE", &index)
            .status()
            .expect("git runs");
        assert!(added.success());
        let mut roles: Vec<String> = ran().lines().map(String::from).collect();
        roles.sort();
        roles.dedup();
        assert_eq!(
            roles,
            ["external", "gpg", "post-index-change", "reference-transaction", "textconv"],
            "plain git starts each program"
        );
    }

    #[test]
    fn a_diff_and_a_log_take_the_options_that_stop_programs() {
        assert_eq!(no_programs(&["diff", "--quiet", "a"]), ["diff", "--no-ext-diff", "--no-textconv", "--quiet", "a"]);
        assert_eq!(no_programs(&["log", "-1"]), ["log", "--no-ext-diff", "--no-textconv", "-1"]);
        assert_eq!(no_programs(&["rev-list", "diff"]), ["rev-list", "diff"]);
        assert_eq!(no_programs(&[]), Vec::<&str>::new());
    }
}
