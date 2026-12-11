//! Black-box test of `larch serve --repo`: a clone with a branch that has a commit that is not pushed and a changed
//! working tree, and the binary. The origin is a plain folder, so the server makes no call to GitHub. The test waits
//! on what the server answers, never on fixed sleeps.
#![cfg(unix)]

mod common;

use common::{git, write};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A running `larch serve --repo`, stopped on drop.
struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn larch(cache: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_larch"));
    command.env("LARCH_CACHE", cache).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

/// Starts the server and reads the port from the address that it prints.
fn start(repo: &Path, cache: &Path) -> Server {
    let mut child = larch(cache)
        .args(["serve", "--repo"])
        .arg(repo)
        .args(["--port", "0", "--no-open", "--tick-ms", "100", "--quiet-ms", "600000"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("larch starts");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let port = loop {
        let line = lines.next().expect("larch prints the address").expect("a line");
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            break rest.split('/').next().and_then(|p| p.parse().ok()).expect("a port");
        }
    };
    // Keep reading, so that the server never waits on a full pipe.
    std::thread::spawn(move || lines.for_each(drop));
    Server { child, port }
}

/// Sends a request and returns the status, the headers (lower case) and the body.
fn request(port: u16, method: &str, path: &str, host: &str, body: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts");
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("the request is sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("the answer is read");
    let (head, body) = answer.split_once("\r\n\r\n").expect("the answer has a head");
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("a status");
    (status, head.to_lowercase(), body.to_string())
}

fn json(port: u16, path: &str) -> Value {
    let (status, _, body) = request(port, "GET", path, "localhost", "");
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

/// Calls `check` until it gives a value; fails after 30 s.
fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = check() {
            return v;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn kinds(t: &Value) -> String {
    let list = t["positions"].as_array().expect("positions");
    list.iter().map(|p| p["kind"].as_str().unwrap_or("?")).collect::<Vec<_>>().join(",")
}

fn has_type(t: &Value, fqn: &str) -> bool {
    t["types"].as_array().expect("types").iter().any(|x| x["fqn"] == fqn)
}

fn java(dir: &Path, name: &str, body: &str) {
    write(dir, &format!("m/src/main/java/p/{name}.java"), &format!("package p;\n\npublic class {name} {{ {body} }}\n"));
}

/// An origin with one commit on main, and a clone on branch feat/x with one commit that is not pushed and a new file
/// that is not committed.
fn repository(root: &Path) -> PathBuf {
    let origin = root.join("origin.git");
    std::fs::create_dir_all(&origin).expect("the origin folder");
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let seed = root.join("seed");
    std::fs::create_dir_all(&seed).expect("the seed folder");
    git(&seed, &["init", "-q", "-b", "main"]);
    java(&seed, "Store", "");
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "Base"]);
    git(&seed, &["push", "-q", origin.to_str().expect("UTF-8"), "main"]);
    git(root, &["clone", "-q", origin.to_str().expect("UTF-8"), "work"]);
    let work = root.join("work");
    git(&work, &["switch", "-q", "-c", "feat/x"]);
    java(&work, "Cache", "Store store;");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "Add a cache"]);
    java(&work, "Writer", "Cache cache;");
    work
}

#[test]
fn the_live_timeline_follows_edits_snapshots_and_commits() {
    let root = tempfile::tempdir().expect("a temp folder");
    let work = repository(root.path());
    let cache = root.path().join("cache");
    let mut server = start(&work, &cache);
    let port = server.port;

    // The first build: the commit that is not pushed, then the working tree.
    let status = json(port, "/api/status");
    assert_eq!(status["autoRefresh"], true);
    assert_eq!(status["stale"], false);
    assert_eq!(status["sync"]["branch"], "feat/x");
    assert_eq!(status["sync"]["state"], "no-pr");
    let t = json(port, "/api/timeline");
    assert_eq!(status["key"], t["key"]);
    assert_eq!(kinds(&t), "base,local,live");
    let segments: Vec<&Value> = t["prs"].as_array().expect("prs").iter().map(|p| &p["kind"]).collect();
    assert_eq!(segments, ["local", "worktree"]);
    for id in ["whole", "pr:0", "pr:-1", "c:1", "c:2"] {
        assert!(t["selections"].get(id).is_some(), "the selection {id}");
    }
    assert!(has_type(&t, "p.Writer"), "the file that is not committed is on the timeline");
    let file: Value =
        serde_json::from_slice(&std::fs::read(work.join(".git/larch/server.json")).expect("the server file"))
            .expect("JSON");
    assert_eq!(file["port"], port);

    // The rules of the API.
    let (status, head, _) = request(port, "GET", "/api/snapshot", "localhost", "");
    assert_eq!(status, 405);
    assert!(head.contains("allow: post"), "{head}");
    assert_eq!(request(port, "POST", "/api/autorefresh", "localhost", "maybe").0, 400);
    assert_eq!(request(port, "GET", "/api/status", &format!("evil.example:{port}"), "").0, 403);
    assert_eq!(request(port, "POST", "/api/timeline", "localhost", "").0, 405);
    assert_eq!(request(port, "GET", "/api/nothing", "localhost", "").0, 404);
    let (status, _, body) = request(port, "POST", "/api/autorefresh", "localhost", "false");
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).expect("JSON")["autoRefresh"], false);

    // An event stream starts with the status, and sends updated after a change.
    let mut events = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts");
    events.set_read_timeout(Some(Duration::from_secs(30))).expect("a timeout");
    write!(events, "GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n").expect("the request is sent");
    let mut stream = BufReader::new(events);
    let mut next_event = || {
        let mut block = String::new();
        loop {
            let mut line = String::new();
            assert!(stream.read_line(&mut line).expect("a line") > 0, "the stream ended");
            if line == "\n" && block.contains("event: ") {
                return block;
            }
            if line != "\n" {
                block.push_str(&line);
            }
        }
    };
    let first = next_event();
    assert!(first.contains("text/event-stream"), "{first}");
    assert!(first.contains("event: status\ndata: {"), "{first}");

    // An edit shows as the live step.
    java(&work, "Index", "Store store;");
    let t = until("the edit", || Some(json(port, "/api/timeline")).filter(|t| has_type(t, "p.Index")));
    assert_eq!(kinds(&t), "base,local,live");
    until("the event of the edit", || Some(next_event()).filter(|e| e.starts_with("event: updated")));

    // The snapshot command finds the server through its file.
    let out = larch(&cache).args(["snapshot", "--repo"]).arg(&work).output().expect("larch runs");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r#"{"added":true}"#);
    let t =
        until("the kept snapshot", || Some(json(port, "/api/timeline")).filter(|t| kinds(t) == "base,local,snapshot"));
    assert!(t["positions"][2]["subject"].as_str().expect("a subject").starts_with("Snapshot 1 · "));

    // A commit becomes a local step, and the snapshot goes.
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "Add the writer and the index"]);
    let t = until("the commit", || Some(json(port, "/api/timeline")).filter(|t| kinds(t) == "base,local,local"));
    assert_eq!(t["positions"][2]["subject"], "Add the writer and the index");

    // A second serve opens the page of the first.
    let out = larch(&cache).args(["serve", "--no-open", "--repo"]).arg(&work).output().expect("larch runs");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    // The path is the one that git gives: on macOS the temp folder is a link.
    assert!(text.starts_with("larch already serves /"), "{text}");
    assert!(text.trim_end().ends_with(&format!("/work at http://127.0.0.1:{port}/")), "{text}");

    // On SIGTERM the server removes its file.
    let killed = Command::new("kill").args(["-TERM", &server.child.id().to_string()]).status().expect("kill runs");
    assert!(killed.success());
    server.child.wait().expect("the server stops");
    assert!(!work.join(".git/larch/server.json").exists(), "the server file is gone");
    let out = larch(&cache).args(["snapshot", "--repo"]).arg(&work).output().expect("larch runs");
    assert!(out.status.success(), "no server is no error");
    assert!(String::from_utf8_lossy(&out.stderr).contains("no larch server runs for"));
}

#[test]
fn a_branch_at_its_base_has_one_position_and_a_whole_selection() {
    let root = tempfile::tempdir().expect("a temp folder");
    let work = repository(root.path());
    git(&work, &["switch", "-q", "-f", "main"]);
    std::fs::remove_file(work.join("m/src/main/java/p/Writer.java")).expect("the new file goes");
    let server = start(&work, &root.path().join("cache"));
    let t = json(server.port, "/api/timeline");
    assert_eq!(kinds(&t), "base");
    assert_eq!(t["selections"]["whole"]["label"], "Whole branch");
    assert_eq!(t["sync"]["note"], "Branch main has no open PR. Compared with origin/main.");
}
