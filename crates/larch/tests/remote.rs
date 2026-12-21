//! Black-box test of `larch serve <link>` (step 6b): a pull request or a branch on GitHub, with no clone of the user's.
//! GitHub is a folder `github.com/o/shop.git` (`LARCH_TEST_GITHUB`) and a fake `gh` first on the PATH. Larch clones
//! the repository into its cache, shows the stack of the pull request, marks it stale when GitHub changes, and loads
//! the new version only when asked. The global git config of the user has a filter that the tree names, and an
//! `insteadOf` that would send the fetch elsewhere: neither may count for a clone of the cache.
#![cfg(unix)]

mod common;

use common::server::{json, larch, request_with, serve, until};
use common::{git, write};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn out(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output().expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn java(dir: &Path, name: &str, body: &str) {
    write(dir, &format!("m/src/main/java/p/{name}.java"), &format!("package p;\n\npublic class {name} {{ {body} }}\n"));
}

/// Commits all changes and pushes the branch. GitHub keeps the head of each pull request as `refs/pull/N/head` too.
fn commit_and_push(dir: &Path, branch: &str, message: &str) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["push", "-q", "origin", branch]);
    for (number, head) in [(1, "feat/a"), (2, "feat/b")] {
        if branch == head {
            git(dir, &["push", "-q", "-f", "origin", &format!("{branch}:refs/pull/{number}/head")]);
        }
    }
}

struct GitHub {
    root: tempfile::TempDir,
    origin: PathBuf,
    work: PathBuf,
    bin: PathBuf,
}

impl GitHub {
    /// `main` with `Store`; pull request #1 (`feat/a`, adds `Cache`) and #2 on it (`feat/b`, adds `Index`); a branch
    /// `spike` with no pull request.
    fn new() -> GitHub {
        let root = tempfile::tempdir().expect("a temp folder");
        let origin = root.path().join("github.com/o/shop.git");
        std::fs::create_dir_all(&origin).expect("the origin folder");
        git(&origin, &["init", "-q", "--bare", "-b", "main"]);
        git(&origin, &["config", "uploadpack.allowFilter", "true"]);
        git(&origin, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let work = root.path().join("work");
        git(root.path(), &["clone", "-q", origin.to_str().expect("UTF-8"), "work"]);
        java(&work, "Store", "");
        write(&work, ".gitattributes", "*.java filter=spy\n.larch/** filter=spy\n");
        write(&work, ".larch/flows/a.json", "{}\n");
        commit_and_push(&work, "main", "Base");
        git(&work, &["switch", "-q", "-c", "feat/a", "main"]);
        java(&work, "Cache", "Store store;");
        commit_and_push(&work, "feat/a", "Add a cache");
        git(&work, &["switch", "-q", "-c", "feat/b", "feat/a"]);
        java(&work, "Index", "Cache cache;");
        commit_and_push(&work, "feat/b", "Add an index");
        git(&work, &["switch", "-q", "-c", "spike", "main"]);
        java(&work, "Spike", "Store store;");
        commit_and_push(&work, "spike", "Try something");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).expect("the bin folder");
        let gh = bin.join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\n\
             dir=$(dirname \"$0\")\n\
             case \"$*\" in\n\
             \"pr list -R o/shop --state open --limit 5000 --json \"*) cat \"$dir/prs.json\" ;;\n\
             \"api --paginate --jq .[].name repos/o/shop/branches?protected=true&per_page=100\") exit 0 ;;\n\
             *) echo \"fake gh: unexpected call: $*\" >&2; exit 1 ;;\n\
             esac\n",
        )
        .expect("gh is written");
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("gh can run");
        let github = GitHub { root, origin, work, bin };
        github.write_prs();
        github
    }

    fn head(&self, branch: &str) -> String {
        out(&self.origin, &["rev-parse", &format!("refs/heads/{branch}")])
    }

    /// The open pull requests as `gh pr list` gives them, with the heads on the origin now.
    fn write_prs(&self) {
        let pr = |number: u32, head: &str, base: &str| {
            serde_json::json!({
                "number": number, "title": format!("PR {number}"), "headRefName": head, "headRefOid": self.head(head),
                "baseRefName": base, "baseRefOid": self.head(base), "state": "OPEN", "isCrossRepository": false,
                "body": "",
            })
        };
        let list = serde_json::json!([pr(2, "feat/b", "feat/a"), pr(1, "feat/a", "main")]);
        std::fs::write(self.bin.join("prs.json"), list.to_string()).expect("the list is written");
    }

    /// `larch serve <link>`, with this GitHub. The global git config of the user has a filter for the Java files of
    /// the tree (`spy`, which writes a file) and an `insteadOf` that sends `file://` to a host that does not exist.
    fn serve(&self, link: &str) -> Command {
        let config = self.root.path().join("user.gitconfig");
        let spy = self.root.path().join("spy");
        std::fs::write(&spy, format!("#!/bin/sh\necho ran >> '{}'\ncat\n", self.ran().display())).expect("spy");
        std::fs::set_permissions(&spy, std::fs::Permissions::from_mode(0o755)).expect("spy can run");
        std::fs::write(
            &config,
            format!(
                "[filter \"spy\"]\n\tclean = {0}\n\tsmudge = {0}\n\
                 [url \"ssh://nowhere.invalid/\"]\n\tinsteadOf = file://\n",
                spy.display()
            ),
        )
        .expect("the user config");
        let mut command = larch(&self.root.path().join("cache"));
        command
            .args(["serve", link, "--no-open", "--interval", "1"])
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("LARCH_TEST_GITHUB", format!("file://{}/github.com/", self.root.path().display()))
            .env("PATH", format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap_or_default()));
        command
    }

    /// `larch stop <link>`, with this GitHub.
    fn stop(&self, link: &str) -> std::process::Output {
        self.run(&["stop", link])
    }

    /// The binary with `args`, with this GitHub. A server that `open` starts stops 60 s after its last page.
    fn run(&self, args: &[&str]) -> std::process::Output {
        let mut command = larch(&self.root.path().join("cache"));
        command
            .args(args)
            .env("LARCH_TEST_GITHUB", format!("file://{}/github.com/", self.root.path().display()))
            .env("PATH", format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap_or_default()));
        command.output().expect("larch runs")
    }

    fn ran(&self) -> PathBuf {
        self.root.path().join("ran")
    }
}

fn prs(timeline: &Value) -> Vec<u64> {
    timeline["prs"].as_array().expect("prs").iter().filter_map(|p| p["number"].as_u64()).collect()
}

fn post(port: u16, path: &str) -> (u16, String) {
    let (status, _, body) = request_with(port, "POST", path, "Host: localhost\r\n", "");
    (status, body)
}

#[test]
fn a_pull_request_by_its_link_shows_its_stack_and_reloads_only_on_request() {
    let github = GitHub::new();
    let server = serve(github.serve("https://github.com/O/Shop/pull/1/files"));
    let timeline = json(server.port, "/api/timeline");
    assert_eq!(prs(&timeline), [1, 2]);
    assert_eq!(timeline["sync"]["state"], "remote");
    assert_eq!(timeline["sync"]["tail"], false);
    let status = json(server.port, "/api/status");
    assert_eq!(status["autoRefresh"], false, "a clone of the cache reloads only on request");
    assert_eq!(post(server.port, "/api/snapshot"), (200, r#"{"added":false}"#.to_string()), "no snapshot of a clone");
    let key = timeline["key"].clone();

    // A push to pull request #1: the data goes stale, and stays as it was until a reload.
    git(&github.work, &["switch", "-q", "feat/a"]);
    java(&github.work, "Stats", "Cache cache;");
    commit_and_push(&github.work, "feat/a", "Add stats");
    github.write_prs();
    until("the data is stale", || json(server.port, "/api/status")["stale"].as_bool().filter(|&s| s));
    assert_eq!(json(server.port, "/api/timeline")["key"], key, "the data stays until a reload");
    // A second serve of the same link finds the running server, and leaves its working tree as it is.
    let worktree = github.root.path().join("cache/clones/worktrees/o/shop/pr-1");
    let before = out(&worktree, &["rev-parse", "HEAD"]);
    let second = github.serve("github.com/o/shop/pull/1").output().expect("larch runs");
    let printed = String::from_utf8_lossy(&second.stdout);
    assert!(second.status.success(), "{printed}");
    assert!(printed.contains(&format!("http://127.0.0.1:{}/", server.port)), "{printed}");
    assert_eq!(out(&worktree, &["rev-parse", "HEAD"]), before, "the second serve changed the working tree");
    assert_eq!(post(server.port, "/api/refresh").0, 202);
    until("the new version", || (json(server.port, "/api/timeline")["key"] != key).then_some(()));
    let now = json(server.port, "/api/timeline");
    let classes: Vec<&str> = now["types"].as_array().expect("types").iter().filter_map(|t| t["fqn"].as_str()).collect();
    assert!(classes.contains(&"p.Stats"), "the new class of #1: {classes:?}");
    until("not stale", || json(server.port, "/api/status")["stale"].as_bool().filter(|&s| !s));

    // The working tree of the cache holds `.larch/` only, and the filter of the user never ran. (Two rules stop it: the
    // clone reads no config of the user, where the filter is, and it reads no attributes, which name the filter.)
    assert!(worktree.join(".larch/flows/a.json").is_file());
    assert!(!worktree.join("m").exists(), "only .larch/ is checked out");
    assert!(!github.ran().exists(), "the filter of the user ran for a clone of the cache");
    // Plain git with the same config runs it: the setup is real.
    let control = Command::new("git")
        .args(["-c", "protocol.file.allow=always", "clone", "-q"])
        .arg(&github.origin)
        .arg(github.root.path().join("control"))
        .env("GIT_CONFIG_GLOBAL", github.root.path().join("user.gitconfig"))
        .status()
        .expect("git runs");
    assert!(control.success());
    assert!(github.ran().exists(), "plain git runs the filter");
}

#[test]
fn a_branch_with_no_pull_request_goes_stale_after_a_push() {
    let github = GitHub::new();
    // Larch runs from a hook of the user's clone, with GIT_DIR set: the clone of the cache must not use it.
    let mut command = github.serve("o/shop@spike");
    command.env("GIT_DIR", github.work.join(".git")).env("GIT_WORK_TREE", &github.work);
    let server = serve(command);
    let timeline = json(server.port, "/api/timeline");
    assert!(timeline["prs"].as_array().expect("prs").iter().all(|p| p["kind"] != "pr"), "no pull request");
    assert_eq!(timeline["sync"]["state"], "remote");
    assert_eq!(timeline["sync"]["branch"], "spike");
    assert_eq!(timeline["sync"]["head"], github.head("spike"));
    git(&github.work, &["switch", "-q", "spike"]);
    java(&github.work, "Spike", "Store store; int n;");
    commit_and_push(&github.work, "spike", "Try more");
    until("the data is stale", || json(server.port, "/api/status")["stale"].as_bool().filter(|&s| s));
    let config = out(&github.work, &["config", "--list", "--local"]);
    assert!(!config.contains("partialclone"), "the user's clone was changed: {config}");
    assert_eq!(out(&github.work, &["for-each-ref", "refs/larch"]), "");
}

#[test]
fn a_link_that_is_not_one_stops_before_any_git_call() {
    let github = GitHub::new();
    for link in ["https://github.com.evil.com/o/shop/pull/1", "o/shop@--upload-pack=x", "ext::sh -c x"] {
        let output = github.serve(link).output().expect("larch runs");
        assert!(!output.status.success(), "{link}");
        assert!(!github.root.path().join("cache/clones").exists(), "{link}: the cache was touched");
    }
}

/// Opens an event stream, as a page does, and keeps it open while the value lives.
fn page(port: u16) -> std::net::TcpStream {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server accepts");
    write!(stream, "GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n").expect("the request is sent");
    let mut first = [0; 12];
    stream.read_exact(&mut first).expect("the stream starts");
    stream
}

fn exited(server: &mut common::server::Server, within: std::time::Duration) -> Option<std::process::ExitStatus> {
    let end = std::time::Instant::now() + within;
    while std::time::Instant::now() < end {
        if let Some(status) = server.child.try_wait().expect("the process") {
            return Some(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

#[test]
fn a_server_of_a_link_stops_when_no_page_is_open_and_on_larch_stop() {
    let github = GitHub::new();
    let worktree = github.root.path().join("cache/clones/worktrees/o/shop/pr-1");
    let server_file = || out(&worktree, &["rev-parse", "--absolute-git-dir"]) + "/larch/server.json";

    // No page: it stops by itself, and removes its server file.
    let mut command = github.serve("github.com/o/shop/pull/1");
    command.arg("--idle-ms").arg("1500");
    let mut server = serve(command);
    let status = exited(&mut server, std::time::Duration::from_secs(20)).expect("it stops when no page is open");
    assert!(status.success());
    assert!(!Path::new(&server_file()).exists(), "the server file goes");

    // A page is open: it runs on, until `larch stop` with the same link.
    let mut command = github.serve("https://github.com/o/shop/pull/1");
    command.arg("--idle-ms").arg("1500");
    let mut server = serve(command);
    let _page = page(server.port);
    assert!(exited(&mut server, std::time::Duration::from_secs(4)).is_none(), "it runs while a page is open");
    let stop = github.stop("https://github.com/o/shop/pull/1");
    assert!(stop.status.success(), "{}", String::from_utf8_lossy(&stop.stderr));
    assert!(String::from_utf8_lossy(&stop.stdout).contains("Stopped the larch server"));
    assert!(exited(&mut server, std::time::Duration::from_secs(10)).is_some(), "larch stop stops it");
    assert!(!Path::new(&server_file()).exists(), "the server file goes");

    // Nothing runs: `larch stop` says so, and exits 0.
    let none = github.stop("o/shop@spike");
    assert!(none.status.success());
    assert!(String::from_utf8_lossy(&none.stdout).contains("No larch server runs"), "{none:?}");
}

/// The address that `larch open` printed last.
fn opened(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
    text.lines().last().expect("an address").to_string()
}

fn listed(github: &GitHub) -> Vec<String> {
    let output = github.run(&["ls"]);
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).lines().map(String::from).collect()
}

#[test]
fn larch_open_starts_a_server_in_the_background_once_and_larch_ls_lists_it() {
    let github = GitHub::new();
    let idle = ["--no-open", "--idle-ms", "60000"];
    let link = "https://github.com/o/shop/pull/1";
    let url = opened(&github.run(&[&["open", link][..], &idle].concat()));
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let port: u16 = url.trim_end_matches('/').rsplit(':').next().and_then(|p| p.parse().ok()).expect("a port");
    assert_eq!(prs(&json(port, "/api/timeline")), [1, 2]);
    assert_eq!(listed(&github), [format!("{url}  {link}")]);

    // A second open of the same source shows the same server.
    assert_eq!(opened(&github.run(&[&["open", "github.com/o/shop/pull/1"][..], &idle].concat())), url);
    assert_eq!(listed(&github).len(), 1);

    // A source that does not start: the error of the server, and no entry.
    let missing = github.run(&[&["open", "o/shop@nope"][..], &idle].concat());
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("GitHub has no branch nope"), "{missing:?}");
    assert_eq!(listed(&github).len(), 1);

    // A folder of the user: a server of its own, listed with its path.
    let work = github.work.to_str().expect("UTF-8");
    let local = opened(&github.run(&[&["open", work][..], &idle].concat()));
    assert_ne!(local, url);
    let all = listed(&github);
    let canonical = std::fs::canonicalize(&github.work).expect("the folder");
    assert!(all.contains(&format!("{local}  {}", canonical.display())), "{all:?}");

    for source in [link, work] {
        assert!(github.run(&["stop", source]).status.success());
    }
    assert_eq!(listed(&github), Vec::<String>::new(), "a stopped server leaves the list");
}

#[test]
fn opens_at_the_same_time_start_one_server_and_ls_drops_a_killed_one() {
    use std::os::unix::fs::PermissionsExt;
    let github = GitHub::new();
    let work = github.work.to_str().expect("UTF-8").to_string();
    let link = "https://github.com/o/shop/pull/1".to_string();
    let open = |source: &str| opened(&github.run(&["open", source, "--no-open", "--idle-ms", "60000"]));
    // Two opens of each source at the same time: one server each, and both opens print its address.
    let urls: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> =
            [&work, &work, &link, &link].into_iter().map(|source| scope.spawn(move || open(source))).collect();
        threads.into_iter().map(|t| t.join().expect("no panic")).collect()
    });
    assert_eq!(urls[0], urls[1], "two opens of a folder show one server");
    assert_eq!(urls[2], urls[3], "two opens of a link show one server");
    assert_eq!(listed(&github).len(), 2, "{:?}", listed(&github));

    // The state of the user is private: folders 0700, files 0600.
    let state = github.root.path().join("cache.state");
    let mode = |path: &Path| std::fs::metadata(path).expect("the path").permissions().mode() & 0o777;
    for dir in ["servers", "logs"] {
        assert_eq!(mode(&state.join(dir)), 0o700, "{dir}");
        for file in std::fs::read_dir(state.join(dir)).expect("the folder").flatten() {
            assert_eq!(mode(&file.path()), 0o600, "{}", file.path().display());
        }
    }

    // A server killed with no time to clean up: `ls` drops its entry, and keeps the other.
    let entries: Vec<Value> = std::fs::read_dir(state.join("servers"))
        .expect("the list")
        .flatten()
        .map(|f| serde_json::from_slice(&std::fs::read(f.path()).expect("an entry")).expect("JSON"))
        .collect();
    let killed = entries.iter().find(|e| e["source"] == link).expect("the entry of the link");
    let pid = killed["pid"].as_u64().expect("a process").to_string();
    assert!(Command::new("kill").args(["-9", &pid]).status().expect("kill runs").success());
    until("the process is gone", || {
        (!Command::new("kill").args(["-0", &pid]).status().expect("kill runs").success()).then_some(())
    });
    let left = listed(&github);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(!left[0].contains(&link), "{left:?}");
    assert!(!state.join(format!("servers/{pid}.json")).exists(), "the entry of the killed server is removed");
    assert!(github.run(&["stop", &work]).status.success());
}
