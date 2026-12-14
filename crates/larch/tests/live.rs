//! Black-box test of `larch serve --repo`: a clone with a branch that has a commit that is not pushed and a changed
//! working tree, and the binary. The origin is a plain folder, so the server makes no call to GitHub. The test waits
//! on what the server answers, never on fixed sleeps.
#![cfg(unix)]

mod common;

use common::server::{Server, json, larch, request, request_with, serve, until};
use common::{git, write};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Starts the server with a check of the working tree every 100 ms.
fn start(repo: &Path, cache: &Path) -> Server {
    start_with(repo, cache, "100")
}

/// Starts the server with a check of the working tree every `tick_ms`.
fn start_with(repo: &Path, cache: &Path, tick_ms: &str) -> Server {
    let mut command = larch(cache);
    command.args(["serve", "--repo"]).arg(repo);
    command.args(["--port", "0", "--no-open", "--tick-ms", tick_ms, "--quiet-ms", "600000"]);
    serve(command)
}

/// The SHA of a commit.
fn rev(dir: &Path, name: &str) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(["rev-parse", name]).output().expect("git runs");
    String::from_utf8(out.stdout).expect("UTF-8").trim().to_string()
}

/// A flow with two steps: the store, then the cache, which keeps what it reads from the store.
fn cache_flow(checked_at: &str) -> String {
    serde_json::json!({
        "id": "cache", "title": "Read through the cache", "checkedAt": checked_at,
        "paths": [{"id": "main", "label": "Main", "default": true}],
        "lanes": [{"id": "core", "name": "Core", "kind": "layer"}],
        "steps": [
            {"id": "store", "number": 1, "title": "Read the store", "lane": "core", "kind": "step",
             "description": "The store reads the record.", "anchors": [{"fqn": "p.Store", "role": "primary"}]},
            {"id": "keep", "number": 2, "title": "Keep the record", "lane": "core", "kind": "step",
             "description": "The cache keeps it.",
             "anchors": [{"fqn": "p.Cache", "role": "primary"}, {"fqn": "p.Store", "role": "secondary"}]}
        ],
        "handoffs": [{"from": "store", "to": "keep", "kind": "direct", "carries": "a record"}]
    })
    .to_string()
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
    let base = rev(&work, "main");
    write(&work, ".larch/flows/cache.json", &cache_flow(&base));
    write(&work, ".larch/flows/broken.json", "{");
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

    // The flows of the working tree: one that can be read, and a warning for the other.
    let flows = t["flows"].as_array().expect("flows");
    assert_eq!(flows.len(), 1);
    assert_eq!(flows[0]["flow"]["id"], "cache");
    let store = &flows[0]["steps"][0];
    assert_eq!(store["history"][0]["subject"], "Base");
    assert_eq!(store["history"][0]["new"], true, "the commit added the file");
    assert_eq!(store["drift"], 0);
    // The cache is not at the base, and the store is only a secondary anchor of this step: no history.
    assert_eq!(flows[0]["steps"][1]["history"], serde_json::json!([]));
    let fqn = |id: &Value| t["types"][id.as_u64().expect("an id") as usize]["fqn"].clone();
    assert_eq!(fqn(&store["anchors"][0]["anchors"]["p.Store"]), "p.Store");
    assert_eq!(flows[0]["touched"]["pr:0"], serde_json::json!(["keep"]), "the local commit adds the cache");
    let warnings = t["warnings"].as_array().expect("warnings");
    assert!(warnings.iter().any(|w| w.as_str().unwrap_or("").starts_with("The flow file broken.json cannot be read")));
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
    // A form on another site can post here: the browser sends its origin.
    let evil = "Host: localhost\r\nOrigin: http://evil.example\r\n";
    assert_eq!(request_with(port, "POST", "/api/refresh", evil, "").0, 403);
    assert_eq!(request_with(port, "POST", "/api/snapshot", "Host: localhost\r\nOrigin: null\r\n", "").0, 403);
    let page = format!("Host: localhost:{port}\r\nOrigin: http://localhost:{port}\r\n");
    assert_eq!(request_with(port, "GET", "/api/status", &page, "").0, 200);
    // HEAD on the event stream gives its head, and ends.
    let (status, head, body) = request(port, "HEAD", "/api/events", "localhost", "");
    assert_eq!((status, body.as_str()), (200, ""));
    assert!(head.contains("content-type: text/event-stream"), "{head}");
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

    // An edit shows as the live step. The flows are read again at each update.
    write(&work, ".larch/flows/cache.json", &cache_flow(&base).replace("Read through the cache", "Read again"));
    java(&work, "Index", "Store store;");
    let t = until("the edit", || Some(json(port, "/api/timeline")).filter(|t| has_type(t, "p.Index")));
    assert_eq!(t["flows"][0]["flow"]["title"], "Read again");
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
    assert_eq!(t["selections"]["pr:0"]["to"], 2, "the selection of the local commits ends at the new one");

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

#[test]
fn a_snapshot_right_after_a_switch_belongs_to_the_new_branch() {
    let root = tempfile::tempdir().expect("a temp folder");
    let work = repository(root.path());
    let cache = root.path().join("cache");
    // No tick runs during the test: the snapshot request must see the switch itself.
    let server = start_with(&work, &cache, "600000");
    assert_eq!(json(server.port, "/api/status")["sync"]["branch"], "feat/x");
    // The new file that is not committed stays in the working tree.
    git(&work, &["switch", "-q", "main"]);
    let out = larch(&cache).args(["snapshot", "--repo"]).arg(&work).output().expect("larch runs");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r#"{"added":true}"#);
    let t = json(server.port, "/api/timeline");
    assert_eq!(t["sync"]["branch"], "main");
    assert_eq!(kinds(&t), "base,snapshot");
    let snapshot = t["positions"][1]["sha"].as_str().expect("a SHA");
    let parent = Command::new("git").arg("-C").arg(&work).args(["rev-parse", &format!("{snapshot}^"), "main"]).output();
    let lines = String::from_utf8(parent.expect("git runs").stdout).expect("UTF-8");
    let (parent, main) = lines.trim().split_once('\n').expect("two lines");
    assert_eq!(parent, main, "the parent of the snapshot is the head of main");
}
