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

#[test]
fn proposals_are_listed_compared_and_opened_on_their_own_base() {
    let root = tempfile::tempdir().expect("a temp folder");
    let work = repository(root.path());
    let cache = root.path().join("cache");
    let base = rev(&work, "main");
    let save = |name: &str, branch: &str, items: Value, note: &str| {
        let file = root.path().join(format!("{name}.json"));
        let version =
            serde_json::json!({"title": name, "base": base, "branch": branch, "summary": "S.", "items": items});
        std::fs::write(&file, version.to_string()).expect("the file is written");
        let out = larch(&cache)
            .current_dir(&work)
            .args(["proposal", "save", "--note", note, "--name", name, "--file"])
            .arg(&file)
            .output()
            .expect("larch runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    let add = serde_json::json!([{"id": "a1", "op": "add", "type": "p.Cache", "kind": "class"}]);
    save("p", "feat/x", add.clone(), "first");
    save("q", "feat/q", serde_json::json!([{"id": "r1", "op": "remove", "type": "p.Store"}]), "first");
    // A version that someone changed by hand, and a file that is no proposal.
    save("broken", "feat/b", add.clone(), "first");
    let hand =
        serde_json::json!({"title": "b", "base": base, "branch": "feat/b", "items": [{"id": "a1", "op": "add"}]});
    std::fs::write(work.join(".larch/proposals/broken/v001.json"), hand.to_string()).expect("a hand edit");
    std::fs::write(work.join(".larch/proposals/stray"), "").expect("a stray file");
    let server = start(&work, &cache);
    let port = server.port;

    // The branch timeline: p is bound and compared, q is listed; no plan position.
    let t = json(port, "/api/timeline");
    let list: Vec<(String, bool, bool)> = t["proposals"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|p| (p["name"].as_str().unwrap_or("").into(), p["bound"] == true, p["branchExists"] == true))
        .collect();
    assert_eq!(list, [("p".into(), true, true), ("q".into(), false, false)]);
    assert_eq!(t["proposal"]["name"], "p");
    assert_eq!(t["proposal"]["compare"]["whole"]["asPlanned"], serde_json::json!(["a1"]));
    assert_eq!(kinds(&t), "base,local,live");
    let warnings = t["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|w| w == "The proposal broken cannot be read: v001: item a1 (add) lacks the field type"),
        "{warnings:?}"
    );

    // A plan view: on demand, on its own base, with an ETag.
    let (status, head, body) = request(port, "GET", "/api/proposal?name=q", "localhost", "");
    assert_eq!(status, 200, "{body}");
    let etag = head.lines().find_map(|l| l.strip_prefix("etag: ")).expect("an ETag").trim().to_string();
    assert!(etag.len() == 18 && etag.starts_with('"') && etag.ends_with('"'), "{etag}");
    let q: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(kinds(&q), "base,proposal");
    assert_eq!(q["positions"][1]["body"], "S.", "the version that counts has the summary");
    assert_eq!(q["proposal"]["bound"], false);
    assert_eq!(q["proposal"]["compare"], serde_json::json!({}));
    assert!(q.get("proposals").is_none());
    let removed: Vec<&Value> =
        q["changes"].as_array().expect("changes").iter().filter(|c| c["kind"] == "REMOVED").collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(q["types"][removed[0]["type"].as_u64().expect("an id") as usize]["fqn"], "p.Store");
    let same = format!("Host: localhost\r\nIf-None-Match: {etag}\r\n");
    assert_eq!(request_with(port, "GET", "/api/proposal?name=q", &same, "").0, 304);
    for bad in ["nothing", "..%2Fq", "", "stray", "broken"] {
        assert_eq!(request(port, "GET", &format!("/api/proposal?name={bad}"), "localhost", "").0, 404, "{bad}");
    }
    assert_eq!(request(port, "POST", "/api/proposal?name=q", "localhost", "").0, 405);

    // A new version changes the ETag. A new version of the bound proposal shows on the branch timeline by itself.
    save("q", "feat/q", serde_json::json!([]), "second");
    let (status, head, body) = request_with(port, "GET", "/api/proposal?name=q", &same, "");
    assert_eq!(status, 200);
    assert!(!head.contains(&etag));
    let q: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(q["proposal"]["counted"], 2);
    let bodies: Vec<&Value> = q["positions"].as_array().expect("positions").iter().map(|p| &p["body"]).collect();
    assert_eq!(
        bodies[1..],
        [&serde_json::json!(""), &serde_json::json!("S.")],
        "only the version that counts has the summary"
    );

    // A plan that moves a type in v1 and keeps it in place in v2: the step into v2 moves it back.
    let depot = serde_json::json!([{"id": "m1", "op": "move", "type": "p.Store", "to": "p.depot.Depot"}]);
    save("m", "feat/m", depot, "first");
    save("m", "feat/m", serde_json::json!([]), "second");
    let m: Value =
        serde_json::from_str(&request(port, "GET", "/api/proposal?name=m", "localhost", "").2).expect("JSON");
    let at = |pos: u64| -> Vec<String> {
        let changes = m["changes"].as_array().expect("changes");
        let fqn =
            |id: &Value| m["types"][id.as_u64().expect("an id") as usize]["fqn"].as_str().unwrap_or("").to_string();
        changes
            .iter()
            .filter(|c| c["pos"] == pos)
            .map(|c| format!("{} {}", c["kind"].as_str().unwrap_or(""), fqn(&c["type"])))
            .collect()
    };
    assert_eq!(at(1), ["MOVED p.depot.Depot"]);
    assert_eq!(at(2), ["MOVED p.Store"], "the step into v2 moves the type back");
    // The whole plan of v1 is its step from the base: the same moves.
    let (v1, c1) = (&m["selections"]["v:1"], &m["selections"]["c:1"]);
    for field in ["touched", "related", "context"] {
        assert_eq!(v1[field], c1[field], "{field}");
    }
    save("p", "feat/x", add, "second");
    until("the new version on the timeline", || {
        Some(json(port, "/api/timeline")).filter(|t| t["proposal"]["counted"] == 2)
    });
}
