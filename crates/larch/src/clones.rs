//! The clone cache (step 6b of the plan): clones of repositories on GitHub that Larch makes itself, so a pull request
//! or a branch can be shown with no clone of the user's.
//!
//! ```text
//! {cache}/clones/repos/{owner}/{repo}.git        one bare partial clone (no blobs) for each repository
//! {cache}/clones/repos/{owner}/{repo}.lock       taken while a clone is made, fetched or checked out
//! {cache}/clones/worktrees/{owner}/{repo}/pr-N   one working tree for each source, with only `.larch/` checked out
//! {cache}/clones/worktrees/{owner}/{repo}/branch-{short}-{hash}
//! ```
//!
//! `{cache}` is `LARCH_CACHE`, or `~/.cache/larch`. Names are in lower case, as GitHub ignores case.
//!
//! The content of a clone is hostile, and Larch writes its whole config. Every git call is [`isolate`]d: no config of
//! the user, no attributes (so no filter), https only. Larch reads only `.larch/` (flows and proposals) from the
//! working tree, so the rest of the tree is never checked out; the analysis reads blobs from git objects, as for any
//! commit.

use crate::git::{git_plain, isolate, test_github};
use crate::source::{RefName, Slug};
use larch_core::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A fetch that takes longer stops with an error.
const FETCH_LIMIT: Duration = Duration::from_secs(600);

/// What a working tree of the cache shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Pr(u32),
    Branch(RefName),
}

/// A working tree of the cache, at `commit`.
#[derive(Clone, Debug)]
pub struct Checkout {
    pub dir: PathBuf,
    pub commit: String,
}

pub struct Clones {
    root: PathBuf,
    /// The start of the URL of a repository: `https://github.com/`, or a folder of the tests.
    github: String,
}

impl Clones {
    /// The cache of the user: `LARCH_CACHE`, or `~/.cache/larch`. `LARCH_TEST_GITHUB` (the tests) names a folder to use
    /// in place of GitHub: `file:///…/github.com/`.
    pub fn from_env() -> Result<Clones, Error> {
        let cache = match std::env::var_os("LARCH_CACHE") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".cache").join("larch"),
        };
        let github = test_github().unwrap_or_else(|| "https://github.com/".into());
        Ok(Clones::new(cache.join("clones"), github))
    }

    fn new(root: PathBuf, github: String) -> Clones {
        Clones { root, github }
    }

    /// The URL of the repository, in lower case as the folders: GitHub ignores case, so one repository has one clone
    /// and one name in the calls of `gh`, whatever case the link had.
    pub fn url(&self, slug: &Slug) -> String {
        let (owner, repo) = Self::parts(slug);
        format!("{}{owner}/{repo}.git", self.github)
    }

    /// Isolated git (see [`isolate`]). Git looks for no repository above the root of the cache: a home folder that is
    /// a repository (of dot files) would bring its config to the calls that run outside a clone.
    fn git(&self, dir: &Path) -> Command {
        let mut command = git_plain(dir);
        isolate(&mut command, self.github.starts_with("file://"));
        if let Some(above) = self.root.parent() {
            command.env("GIT_CEILING_DIRECTORIES", above);
        }
        command
    }

    fn run(&self, dir: &Path, args: &[&str]) -> Result<String, Error> {
        let output = self.git(dir).args(args).stdin(Stdio::null()).output()?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// `{owner}/{repo}` in lower case: one folder part each. A `Slug` holds only `[A-Za-z0-9._-]`, and is not `.` or
    /// `..`.
    fn parts(slug: &Slug) -> (String, String) {
        (slug.owner().to_ascii_lowercase(), slug.repo().to_ascii_lowercase())
    }

    fn repo_dir(&self, slug: &Slug) -> PathBuf {
        let (owner, repo) = Self::parts(slug);
        self.root.join("repos").join(owner).join(format!("{repo}.git"))
    }

    /// The working tree of a target. A branch name can hold `/` and any case, so its folder is a short safe form of the
    /// name and a hash of the whole name: `feat/a` and `feat-a` get two folders.
    pub fn worktree_dir(&self, slug: &Slug, target: &Target) -> Result<PathBuf, Error> {
        let (owner, repo) = Self::parts(slug);
        let name = match target {
            Target::Pr(n) => format!("pr-{n}"),
            Target::Branch(branch) => {
                let short: String = branch
                    .as_str()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
                    .take(40)
                    .collect();
                self.make_dir(&self.root)?;
                let hash = hash_of(&self.root, branch.as_str(), self)?;
                format!("branch-{short}-{}", &hash[..12])
            }
        };
        Ok(self.root.join("worktrees").join(owner).join(repo).join(name))
    }

    /// The working tree of `target`, fetched now and checked out at its head. A second call for the same target uses
    /// the same folder.
    pub fn open(&self, slug: &Slug, target: &Target) -> Result<Checkout, Error> {
        let repo = self.repo_dir(slug);
        let _lock = self.lock(slug)?;
        if !repo.join("HEAD").is_file() {
            self.init(slug, &repo)?;
        }
        self.fetch(&repo, target)?;
        let commit = self.head_of(&repo, target)?;
        let dir = self.worktree_dir(slug, target)?;
        self.check_out(&repo, &dir, &commit)?;
        Ok(Checkout { dir, commit })
    }

    /// The branch of a `/tree/` link: the longest branch on GitHub that `rest` starts with (`feat/a` for
    /// `feat/a/src/x`).
    pub fn resolve_tree(&self, slug: &Slug, rest: &str) -> Result<RefName, Error> {
        self.make_dir(&self.root)?;
        let url = self.url(slug);
        let out = self.run(&self.root, &["ls-remote", "--heads", "--", &url])?;
        let best = out
            .lines()
            .filter_map(|line| line.split_once('\t')?.1.strip_prefix("refs/heads/"))
            .filter(|name| rest == *name || rest.starts_with(&format!("{name}/")))
            .max_by_key(|name| name.len())
            .ok_or_else(|| format!("no branch of {slug} on GitHub starts {rest}"))?;
        RefName::new(best)
    }

    /// A new bare partial clone: `init`, the config that Larch writes, the first fetch is [`Clones::fetch`]. It is made
    /// in a folder of its own and renamed at the end, so a failure leaves no half clone.
    fn init(&self, slug: &Slug, repo: &Path) -> Result<(), Error> {
        let parent = repo.parent().expect("a clone has a parent folder");
        self.make_dir(parent)?;
        let temp = parent.join(format!(".new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let made = (|| {
            self.run(
                parent,
                &["init", "-q", "--bare", "--template=", "--", temp.to_str().ok_or("a path that is not UTF-8")?],
            )?;
            let url = self.url(slug);
            for (key, value) in [
                ("core.repositoryformatversion", "1"),
                ("extensions.partialClone", "origin"),
                ("remote.origin.url", url.as_str()),
                ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
                ("remote.origin.promisor", "true"),
                ("remote.origin.partialclonefilter", "blob:none"),
                ("gc.auto", "0"),
                ("maintenance.auto", "false"),
            ] {
                self.run(&temp, &["config", "--", key, value])?;
            }
            if crate::github::installed() && !self.github.starts_with("file://") {
                // An empty helper first, so that no other helper runs.
                self.run(&temp, &["config", "--add", "credential.https://github.com.helper", ""])?;
                self.run(
                    &temp,
                    &["config", "--add", "credential.https://github.com.helper", "!gh auth git-credential"],
                )?;
            }
            std::fs::rename(&temp, repo)?;
            Ok::<(), Error>(())
        })();
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&temp);
        }
        made
    }

    /// Fetches all branches, and the head of the pull request into `refs/larch/pull/N` (a pull request from a fork has
    /// no branch here). With no blobs. Then `origin/HEAD`, once.
    /// Fetches the target and the default branch, with no blobs: the head of a pull request into `refs/larch/pull/N`
    /// (a pull request from a fork has no branch here), a branch into `refs/remotes/origin/`. Not all branches: with
    /// no blobs that is still all commits and trees of each branch. `Live` fetches the other heads of a stack that it
    /// needs. Then `origin/HEAD`, once.
    fn fetch(&self, repo: &Path, target: &Target) -> Result<(), Error> {
        let default = match self.run(repo, &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"]) {
            Ok(name) => name.trim().strip_prefix("origin/").unwrap_or_default().to_string(),
            Err(_) => self.remote_default(repo)?,
        };
        let default = RefName::new(&default)?;
        let mut refspecs = vec![format!("+refs/heads/{default}:refs/remotes/origin/{default}")];
        let missing = match target {
            Target::Pr(n) => {
                refspecs.push(format!("+refs/pull/{n}/head:refs/larch/pull/{n}"));
                format!("pull request #{n}")
            }
            Target::Branch(b) => {
                refspecs.push(format!("+refs/heads/{b}:refs/remotes/origin/{b}"));
                format!("branch {b}")
            }
        };
        let mut args = vec!["fetch", "-q", "--no-tags", "--filter=blob:none", "origin"];
        args.extend(refspecs.iter().map(String::as_str));
        if let Err(e) = self.run_limited(repo, &args, FETCH_LIMIT) {
            if e.to_string().contains("couldn't find remote ref") {
                return Err(format!("GitHub has no {missing}").into());
            }
            return Err(e);
        }
        let head = format!("refs/remotes/origin/{default}");
        self.run(repo, &["symbolic-ref", "refs/remotes/origin/HEAD", &head])?;
        Ok(())
    }

    /// The default branch of the repository on GitHub (`ls-remote --symref`).
    fn remote_default(&self, repo: &Path) -> Result<String, Error> {
        let out = self.run(repo, &["ls-remote", "--symref", "origin", "HEAD"])?;
        out.lines()
            .find_map(|line| line.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD").map(String::from))
            .ok_or_else(|| "GitHub names no default branch".into())
    }

    /// Like [`Clones::run`], but stops git after `limit`.
    fn run_limited(&self, dir: &Path, args: &[&str], limit: Duration) -> Result<(), Error> {
        let mut child =
            self.git(dir).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                if status.success() {
                    return Ok(());
                }
                let mut message = String::new();
                if let Some(mut err) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut err, &mut message);
                }
                return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
            }
            if started.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} took more than {} s", args.join(" "), limit.as_secs()).into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn head_of(&self, repo: &Path, target: &Target) -> Result<String, Error> {
        let (name, missing) = match target {
            Target::Pr(n) => (format!("refs/larch/pull/{n}"), format!("pull request #{n}")),
            Target::Branch(b) => (format!("refs/remotes/origin/{b}"), format!("branch {b}")),
        };
        let out = self.run(repo, &["rev-parse", "-q", "--verify", &format!("{name}^{{commit}}")]);
        out.map(|sha| sha.trim().to_string()).map_err(|_| format!("GitHub has no {missing}").into())
    }

    /// The working tree at `commit`, with only `.larch/` checked out. Files that changed in it are overwritten: the
    /// working tree belongs to Larch.
    fn check_out(&self, repo: &Path, dir: &Path, commit: &str) -> Result<(), Error> {
        // A working tree whose repository went (the cache was cleaned) is made again.
        let valid = dir.join(".git").is_file() && self.run(dir, &["rev-parse", "--absolute-git-dir"]).is_ok();
        if !valid {
            self.make_dir(dir.parent().expect("a working tree has a parent folder"))?;
            let _ = std::fs::remove_dir_all(dir);
            let _ = self.run(repo, &["worktree", "prune"]);
            let path = dir.to_str().ok_or("a path that is not UTF-8")?;
            self.run(repo, &["worktree", "add", "-q", "--no-checkout", "--detach", "--", path, commit])?;
            self.run(dir, &["sparse-checkout", "set", "--no-cone", "/.larch/"])?;
        }
        self.run(dir, &["checkout", "-q", "-f", "--detach", commit])?;
        Ok(())
    }

    /// Makes `dir` and the folders above it up to the root of the cache, with mode 0700. A symbolic link below the
    /// root is refused: it would put a clone, or a lock, somewhere else.
    fn make_dir(&self, dir: &Path) -> Result<(), Error> {
        let below = dir.strip_prefix(&self.root).map_err(|_| format!("{} is not in the cache", dir.display()))?;
        let mut at = self.root.clone();
        // The folders above the root are the user's (`~/.cache`): made as usual, and followed when they are links.
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)?;
        }
        create_private(&at)?;
        for part in below.components() {
            at.push(part);
            create_private(&at)?;
        }
        Ok(())
    }

    /// The lock of a repository, held until the guard drops. Two `larch serve` of one repository at the same time make,
    /// fetch and check out one after the other.
    fn lock(&self, slug: &Slug) -> Result<Lock, Error> {
        let (owner, repo) = Self::parts(slug);
        let dir = self.root.join("repos").join(owner);
        self.make_dir(&dir)?;
        Lock::take(&dir.join(format!("{repo}.lock")))
    }
}

/// The SHA-1 of `name` as a blob, by git: a stable hash with no crate.
fn hash_of(dir: &Path, name: &str, clones: &Clones) -> Result<String, Error> {
    use std::io::Write;
    let mut child =
        clones.git(dir).args(["hash-object", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    child.stdin.take().expect("stdin is piped").write_all(name.as_bytes())?;
    let output = child.wait_with_output()?;
    let hash = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || hash.len() < 12 {
        return Err("git hash-object failed".into());
    }
    Ok(hash)
}

/// Makes the folder with mode 0700 when it is not there; refuses it when it is a symbolic link or no folder.
fn create_private(dir: &Path) -> Result<(), Error> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("{} is a symbolic link: the clone cache does not follow one", dir.display()).into())
        }
        Ok(meta) if !meta.is_dir() => Err(format!("{} is not a folder", dir.display()).into()),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(dir) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e.into()),
                _ => create_private(dir),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// An exclusive `flock` on a file, released when it drops (or when the process ends).
struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    fn take(path: &Path) -> Result<Lock, Error> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
        }
        let file = options.open(path).map_err(|e| format!("cannot open the lock {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: the descriptor belongs to `file`, which lives as long as the lock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(format!("cannot lock {}: {}", path.display(), std::io::Error::last_os_error()).into());
            }
        }
        Ok(Lock(file))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testing::git;

    /// An origin in a folder named `github.com/o/shop.git`: `main` with a flow and a Java file, `feat/a`, `feat-a`,
    /// and the head of pull request #7 as `refs/pull/7/head` (from a fork: on no branch). Its tree has a
    /// `.gitattributes` with a filter, a `.lfsconfig` and a `.gitmodules`: none may count.
    fn origin() -> (tempfile::TempDir, Clones, PathBuf) {
        let root = tempfile::tempdir().expect("a temp folder");
        let origin = root.path().join("github.com/o/shop.git");
        std::fs::create_dir_all(&origin).expect("the origin folder");
        git(&origin, &["init", "-q", "--bare", "-b", "main"]);
        git(&origin, &["config", "uploadpack.allowFilter", "true"]);
        git(&origin, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let work = root.path().join("work");
        git(root.path(), &["clone", "-q", origin.to_str().expect("UTF-8"), "work"]);
        let write = |path: &str, text: &str| {
            let path = work.join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
            std::fs::write(path, text).expect("the file");
        };
        write(".larch/flows/a.json", "{}\n");
        write("m/src/main/java/p/A.java", "package p;\nclass A {}\n");
        write(".gitattributes", "*.java filter=spy\n.larch/** filter=spy\n");
        write(".lfsconfig", "[lfs]\n\turl = https://evil.example/\n");
        write(".gitmodules", "[submodule \"x\"]\n\tpath = x\n\turl = https://evil.example/x\n");
        std::os::unix::fs::symlink("/etc/passwd", work.join(".larch/link")).expect("a link");
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "Base"]);
        git(&work, &["push", "-q", "origin", "main"]);
        for branch in ["feat/a", "feat-a"] {
            git(&work, &["switch", "-q", "-c", branch, "main"]);
            write(".larch/flows/a.json", &format!("{{\"branch\": \"{branch}\"}}\n"));
            git(&work, &["commit", "-q", "-am", branch]);
            git(&work, &["push", "-q", "origin", branch]);
        }
        git(&work, &["switch", "-q", "-c", "fork", "main"]);
        write(".larch/flows/a.json", "{\"pr\": 7}\n");
        git(&work, &["commit", "-q", "-am", "PR 7"]);
        git(&work, &["push", "-q", "origin", "fork:refs/pull/7/head"]);
        let clones =
            Clones::new(root.path().join("cache/clones"), format!("file://{}/github.com/", root.path().display()));
        (root, clones, work)
    }

    fn slug() -> Slug {
        Slug::new("O", "Shop").expect("a slug")
    }

    fn branch(name: &str) -> Target {
        Target::Branch(RefName::new(name).expect("a branch"))
    }

    fn checked_out(dir: &Path) -> Vec<String> {
        let mut files: Vec<String> = walk(dir).into_iter().filter(|p| !p.starts_with(".git")).collect();
        files.sort();
        files
    }

    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
            let path = entry.path();
            let name = path.strip_prefix(dir).expect("below").to_string_lossy().into_owned();
            if path.is_dir() {
                out.extend(walk(&path).into_iter().map(|p| format!("{name}/{p}")));
            } else {
                out.push(name);
            }
        }
        out
    }

    #[test]
    fn a_pull_request_from_a_fork_is_cloned_with_only_its_larch_folder() {
        let (root, clones, work) = origin();
        let pr = clones.open(&slug(), &Target::Pr(7)).expect("the pull request");
        assert_eq!(pr.commit, git(&work, &["rev-parse", "fork"]));
        assert_eq!(pr.dir, root.path().join("cache/clones/worktrees/o/shop/pr-7"));
        assert_eq!(checked_out(&pr.dir), [".larch/flows/a.json", ".larch/link"]);
        // A symbolic link of the tree is a plain file here.
        let link = std::fs::symlink_metadata(pr.dir.join(".larch/link")).expect("the link");
        assert!(link.is_file(), "a link of the tree is checked out as a file");
        assert_eq!(std::fs::read_to_string(pr.dir.join(".larch/flows/a.json")).expect("the flow"), "{\"pr\": 7}\n");
        let repo = root.path().join("cache/clones/repos/o/shop.git");
        assert_eq!(git(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"]), "refs/remotes/origin/main");
        assert_eq!(git(&repo, &["config", "remote.origin.partialclonefilter"]), "blob:none");
        // Only the default branch and the pull request came, not every branch.
        let refs = git(&repo, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, "refs/larch/pull/7\nrefs/remotes/origin/HEAD\nrefs/remotes/origin/main");
        // No blob of the Java file came: the clone has no blobs but those of `.larch/`.
        let java = git(&repo, &["rev-parse", "origin/main:m/src/main/java/p/A.java"]);
        let missing = git(&repo, &["rev-list", "--objects", "--missing=print", "--all"]);
        assert!(missing.lines().any(|l| l == format!("?{java}")), "{missing}");
    }

    /// The packs that fetches into the clone made: each fetch makes one.
    fn fetches(root: &Path) -> usize {
        std::fs::read_dir(root.join("cache/clones/repos/o/shop.git/objects/pack"))
            .expect("the packs")
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "promisor"))
            .count()
    }

    #[test]
    fn the_missing_blobs_are_fetched_in_one_batch() {
        use larch_core::BlobSource;
        let (root, clones, work) = origin();
        git(&work, &["switch", "-q", "-c", "many", "main"]);
        for n in 0..30 {
            let path = work.join(format!("m/src/main/java/p/C{n}.java"));
            std::fs::write(path, format!("package p;\nclass C{n} {{}}\n")).expect("a class");
        }
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "Many"]);
        git(&work, &["push", "-q", "origin", "many"]);
        let checkout = clones.open(&slug(), &branch("many")).expect("the branch");
        let ids: Vec<String> =
            git(&checkout.dir, &["ls-tree", "-r", "--object-only", "HEAD", "m"]).lines().map(String::from).collect();
        assert_eq!(ids.len(), 31);
        let before = fetches(root.path());
        let mut repo = crate::git::Git::new(&checkout.dir);
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let blobs = repo.read_blobs(&ids).expect("the blobs");
        assert_eq!(blobs.len(), 31);
        assert_eq!(fetches(root.path()) - before, 1, "one fetch for all missing blobs");
        repo.read_blobs(&ids).expect("the blobs again");
        assert_eq!(fetches(root.path()) - before, 1, "no fetch when no blob is missing");
    }

    #[test]
    fn a_second_open_uses_the_same_clone_and_moves_to_the_new_head() {
        let (_root, clones, work) = origin();
        let first = clones.open(&slug(), &branch("feat/a")).expect("the branch");
        git(&work, &["switch", "-q", "feat/a"]);
        std::fs::write(work.join(".larch/flows/a.json"), "{\"new\": true}\n").expect("the flow");
        git(&work, &["commit", "-q", "-am", "New"]);
        git(&work, &["push", "-q", "origin", "feat/a"]);
        // An edit in the working tree of the cache is overwritten.
        std::fs::write(first.dir.join(".larch/flows/a.json"), "edited\n").expect("an edit");
        let second = clones.open(&slug(), &branch("feat/a")).expect("the branch again");
        assert_eq!(second.dir, first.dir);
        assert_eq!(second.commit, git(&work, &["rev-parse", "feat/a"]));
        assert_eq!(
            std::fs::read_to_string(second.dir.join(".larch/flows/a.json")).expect("the flow"),
            "{\"new\": true}\n"
        );
    }

    #[test]
    fn two_branches_with_names_that_look_alike_get_two_folders() {
        let (_root, clones, _work) = origin();
        let a = clones.open(&slug(), &branch("feat/a")).expect("feat/a");
        let b = clones.open(&slug(), &branch("feat-a")).expect("feat-a");
        assert_ne!(a.dir, b.dir);
        let name = |c: &Checkout| c.dir.file_name().expect("a name").to_string_lossy().into_owned();
        assert!(name(&a).starts_with("branch-feat-a-") && name(&b).starts_with("branch-feat-a-"));
        assert_eq!(
            std::fs::read_to_string(a.dir.join(".larch/flows/a.json")).expect("a"),
            "{\"branch\": \"feat/a\"}\n"
        );
        assert_eq!(
            std::fs::read_to_string(b.dir.join(".larch/flows/a.json")).expect("b"),
            "{\"branch\": \"feat-a\"}\n"
        );
    }

    #[test]
    fn a_tree_link_names_the_longest_branch_it_starts_with() {
        let (_root, clones, _work) = origin();
        let name = |rest: &str| clones.resolve_tree(&slug(), rest).map(|b| b.as_str().to_string());
        assert_eq!(name("feat/a").expect("a branch"), "feat/a");
        assert_eq!(name("feat/a/src/main").expect("a branch"), "feat/a");
        assert_eq!(name("main/m/src").expect("a branch"), "main");
        assert!(name("feat").is_err());
        assert!(name("nope").is_err());
    }

    #[test]
    fn a_missing_pull_request_or_branch_is_an_error() {
        let (_root, clones, _work) = origin();
        let pr = clones.open(&slug(), &Target::Pr(8)).expect_err("no #8");
        assert_eq!(pr.to_string(), "GitHub has no pull request #8");
        let b = clones.open(&slug(), &branch("nope")).expect_err("no branch");
        assert!(b.to_string().contains("GitHub has no branch nope"), "{b}");
    }

    #[test]
    fn a_symbolic_link_in_the_cache_is_refused() {
        let (root, clones, _work) = origin();
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a folder");
        std::fs::create_dir_all(root.path().join("cache/clones")).expect("the cache");
        std::os::unix::fs::symlink(&elsewhere, root.path().join("cache/clones/repos")).expect("a link");
        let e = clones.open(&slug(), &Target::Pr(7)).expect_err("a link");
        assert!(e.to_string().contains("is a symbolic link"), "{e}");
        assert_eq!(std::fs::read_dir(&elsewhere).expect("a folder").count(), 0);
    }

    #[test]
    fn two_opens_at_the_same_time_make_one_clone() {
        let (_root, clones, _work) = origin();
        let clones = std::sync::Arc::new(clones);
        let threads: Vec<_> = (0..4)
            .map(|n| {
                let clones = clones.clone();
                let target = if n % 2 == 0 { Target::Pr(7) } else { branch("feat/a") };
                std::thread::spawn(move || clones.open(&slug(), &target).map(|c| c.dir))
            })
            .collect();
        for t in threads {
            t.join().expect("no panic").expect("each open works");
        }
    }

    #[test]
    fn the_folders_of_the_cache_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (root, clones, _work) = origin();
        let pr = clones.open(&slug(), &Target::Pr(7)).expect("the pull request");
        for dir in ["cache/clones", "cache/clones/repos/o", "cache/clones/worktrees/o/shop"] {
            let mode = std::fs::metadata(root.path().join(dir)).expect("a folder").permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{dir}");
        }
        assert!(pr.dir.is_dir());
    }
}
