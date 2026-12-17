//! Black-box tests of `larch proposal`: each command with its output and exit code, bad input, and `check` on a working
//! tree that has done part of the plan, with changes that the plan does not name.
#![cfg(unix)]

mod common;

use common::{git, write};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

struct Out {
    code: i32,
    out: String,
    err: String,
}

fn larch(repo: &Path, args: &[&str]) -> Out {
    let out = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(args)
        .current_dir(repo)
        .env("LARCH_CACHE", repo.join("../cache"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("larch runs");
    Out {
        code: out.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn java(dir: &Path, module: &str, fqn: &str, body: &str) {
    let (pkg, name) = fqn.rsplit_once('.').expect("a package");
    let path = format!("{module}/src/main/java/{}/{name}.java", pkg.replace('.', "/"));
    write(dir, &path, &format!("package {pkg};\n\npublic class {name} {{ {body} }}\n"));
}

/// A repository with two modules: core (a store, a reader, a writer) and app (a service that uses the store).
fn repository(root: &Path) -> std::path::PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).expect("the repo folder");
    git(&repo, &["init", "-q", "-b", "main"]);
    java(&repo, "core", "org.example.core.Store", "Reader reader; Writer writer;");
    java(&repo, "core", "org.example.core.Reader", "Store store;");
    java(&repo, "core", "org.example.core.Writer", "");
    java(&repo, "app", "org.example.app.Service", "org.example.core.Store store;");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Base"]);
    repo
}

fn head(repo: &Path) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(["rev-parse", "HEAD"]).output().expect("git runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The groups of the `check` output: each header (up to its count) with the lines under it.
fn groups(out: &str) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("  ") {
            if let Some(g) = groups.last_mut() {
                g.1.push(rest.to_string());
            }
        } else if line.starts_with(char::is_uppercase) && line.contains(" (") {
            let header = line.split_once("):").map_or(line, |(h, _)| h);
            groups.push((format!("{header})"), Vec::new()));
        }
    }
    groups
}

#[test]
fn the_commands_save_agree_restore_note_realize_and_check() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let base = head(&repo);
    let dir = repo.join(".larch/proposals/plan");
    let add = json!({"id": "a1", "op": "add", "type": "org.example.core.Cache", "kind": "class"});
    let edge = json!({"id": "e1", "op": "edge", "from": "org.example.app.Service", "to": "org.example.core.Cache",
                      "kind": "uses"});
    let file = |name: &str, items: Value| {
        let v = json!({"title": "Plan", "base": base, "branch": "feat/plan", "summary": "A plan.", "items": items});
        write(root.path(), name, &v.to_string());
        root.path().join(name).to_string_lossy().into_owned()
    };
    let p = |args: &[&str]| {
        let mut all = vec!["proposal"];
        all.extend(args);
        all.extend(["--name", "plan"]);
        larch(&repo, &all)
    };

    let r = p(&["check"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("the proposal has no version"), "{}", r.err);
    let r = p(&["save", "--file", &file("v1.json", json!([add])), "--note", "first"]);
    assert_eq!((r.code, r.out.trim()), (0, "saved v001"), "{}", r.err);
    let r = p(&["save", "--file", &file("v2.json", json!([add, edge])), "--note", "second"]);
    assert_eq!(r.out.trim(), "saved v002");

    assert_eq!(p(&["agree"]).out.trim(), "agreed v002");
    assert_eq!(p(&["agree", "v1"]).out.trim(), "agreed v001");
    let r = p(&["agree", "v9"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("there is no version v009"), "{}", r.err);
    assert!(p(&["agree", "two"]).err.contains("not a version: two"));

    let r = p(&["restore", "v2", "--note", "back to two"]);
    assert_eq!(r.out.trim(), "saved v003", "{}", r.err);
    let read = |n: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(n)).expect("a file")).expect("JSON")
    };
    assert_eq!(read("v003.json"), read("v002.json"));
    assert!(p(&["restore", "v2"]).err.contains("missing --note"));
    assert!(p(&["restore", "--note", "n"]).err.contains("missing version"));
    let index = read("index.json");
    assert_eq!(index["agreed"], 1);
    assert_eq!(index["versions"][2]["note"], "back to two");

    // A note is for the version that counts: v001 is agreed, and it has no item e1.
    assert_eq!(p(&["note", "--item", "a1", "The", "cache", "is", "a", "map"]).code, 0);
    let r = p(&["note", "--item", "e1", "text"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("item e1 is not in version v001"), "{}", r.err);
    assert_eq!(p(&["realized", "--item", "a1", "--as", "org.example.core.OrderCache"]).code, 0);
    assert!(p(&["realized", "--item", "a1"]).err.contains("missing --as"));
    let notes: Vec<Value> = std::fs::read_to_string(dir.join("notes.jsonl"))
        .expect("the notes")
        .lines()
        .map(|l| serde_json::from_str(l).expect("JSON"))
        .collect();
    assert_eq!(notes[0]["text"], "The cache is a map");
    assert!(notes[0].get("fqn").is_none());
    assert_eq!(
        (notes[1]["kind"].as_str(), notes[1]["fqn"].as_str()),
        (Some("realized-as"), Some("org.example.core.OrderCache"))
    );
    let r = p(&["frob"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("unknown proposal command: frob"));

    // The agreed v001 plans a1, realized as OrderCache. The working tree adds it, a class that uses it, a class with no
    // link to the plan, changes the code of the writer, and changes a file that is not Java.
    java(&repo, "core", "org.example.core.OrderCache", "");
    java(&repo, "core", "org.example.core.CacheStats", "OrderCache cache;");
    java(&repo, "app", "org.example.app.Banner", "");
    java(&repo, "core", "org.example.core.Writer", "int n;");
    write(&repo, "README.md", "A readme.\n");
    let r = p(&["check"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.starts_with(&format!("proposal plan v001: {} compared with the working tree\n", &base[..10])));
    let expected = [
        ("Done as planned (1)", vec!["a1 add org.example.core.OrderCache"]),
        ("Planned, not done (0)", vec![]),
        (
            "Done, not planned (2)",
            vec![
                "type org.example.app.Banner  (not connected to the plan)",
                "type org.example.core.CacheStats  (follows from a1: uses org.example.core.OrderCache)",
            ],
        ),
        ("Changed, not planned (1)", vec!["org.example.core.Writer  (not connected to the plan)"]),
        ("Other files changed (1)", vec!["README.md"]),
    ];
    let expected: Vec<(String, Vec<String>)> =
        expected.into_iter().map(|(h, l)| (h.to_string(), l.into_iter().map(String::from).collect())).collect();
    assert_eq!(groups(&r.out), expected, "{}", r.out);
    let r = p(&["check", "--at", "nope"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("no commit nope"));
}

#[test]
fn bad_input_gives_a_message_and_writes_nothing() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let save = |items: Value| {
        write(
            root.path(),
            "bad.json",
            &json!({"title": "Bad", "base": "HEAD", "branch": "x", "items": items}).to_string(),
        );
        larch(&repo, &["proposal", "save", "--file", "../bad.json", "--note", "n", "--name", "bad"])
    };
    let add = json!({"id": "a1", "op": "add", "type": "p.A", "kind": "class"});
    for (items, message) in [
        (json!([{"op": "add", "type": "p.A", "kind": "class"}]), "an item has no id"),
        (json!([add, add]), "duplicate item id a1"),
        (json!([{"id": "x", "op": "paint"}]), "item x has an unknown op"),
        (json!([{"id": "e", "op": "edge"}]), "item e (edge) lacks the field from"),
        (
            json!([{"id": "e", "op": "edge", "from": "a", "to": "b", "kind": "likes"}]),
            "item e has an unknown edge kind: likes",
        ),
    ] {
        let r = save(items.clone());
        assert_eq!(r.code, 1, "{items}");
        assert!(r.err.contains(message), "{}", r.err);
    }
    write(root.path(), "bad.json", "[1, 2");
    let r = larch(&repo, &["proposal", "save", "--file", "../bad.json", "--note", "n", "--name", "bad"]);
    assert_eq!(r.code, 1);
    assert!(!repo.join(".larch/proposals/bad/v001.json").exists(), "a bad file writes no version");

    // An item that does not fit the base is a warning of check, not a problem of save.
    let gone = json!([{"id": "r1", "op": "remove", "type": "org.example.core.Gone"}]);
    write(root.path(), "gone.json", &json!({"title": "G", "base": "HEAD", "branch": "x", "items": gone}).to_string());
    assert_eq!(larch(&repo, &["proposal", "save", "--file", "../gone.json", "--note", "n", "--name", "gone"]).code, 0);
    let r = larch(&repo, &["proposal", "check", "--name", "gone"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.contains("\nwarning: r1 remove org.example.core.Gone: the type does not exist at the base\n"),
        "{}",
        r.out
    );

    let r = larch(&repo, &["proposal", "save", "--file", "../bad.json"]);
    assert_eq!(r.code, 2, "no --name is a usage error");
    assert!(r.err.contains("Usage:"), "{}", r.err);
    let r = larch(&repo, &["proposal", "guide"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("larch proposal save --file F --note N") && r.out.len() > 2000);
}

#[test]
fn with_a_split_each_pull_request_is_compared_with_the_slices_up_to_it() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let base = head(&repo);
    git(&repo, &["switch", "-q", "-c", "feat/a"]);
    java(&repo, "core", "org.example.core.Cache", "");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add a cache"]);
    let a = head(&repo);
    git(&repo, &["switch", "-q", "-c", "feat/b"]);
    java(&repo, "core", "org.example.core.Index", "Cache cache;");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add an index"]);
    let b = head(&repo);
    let pr = |number: u32, head_name: &str, head: &str, base_name: &str, base: &str| {
        json!({"number": number, "title": format!("PR {number}"), "headRefName": head_name, "headRefOid": head,
               "baseRefName": base_name, "baseRefOid": base, "state": "OPEN", "isCrossRepository": false})
    };
    let stack = json!({"repo": "example/split", "baseOid": base,
                       "prs": [pr(1, "feat/a", &a, "main", &base), pr(2, "feat/b", &b, "feat/a", &a)]});
    write(root.path(), "stack.json", &stack.to_string());
    // The plan is for the top branch. Slice 1 adds the cache, slice 2 the index and a third type that is not built.
    let version = json!({"title": "Split", "base": base, "branch": "feat/b", "summary": "S.", "items": [
        {"id": "a1", "op": "add", "type": "org.example.core.Cache", "kind": "class"},
        {"id": "a2", "op": "add", "type": "org.example.core.Index", "kind": "class"},
        {"id": "a3", "op": "add", "type": "org.example.core.Stats", "kind": "class"}],
        "split": [{"name": "Cache", "items": ["a1"]}, {"name": "Index", "items": ["a2", "a3"]}]});
    write(root.path(), "split.json", &version.to_string());
    let saved = larch(&repo, &["proposal", "save", "--file", "../split.json", "--note", "n", "--name", "split"]);
    assert_eq!(saved.code, 0, "{}", saved.err);
    git(&repo, &["switch", "-q", "main"]);
    let r =
        larch(&repo, &["index", "--fixture", "../stack.json", "--out", "../t.json", "--proposals", ".larch/proposals"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let t: Value = serde_json::from_str(&std::fs::read_to_string(root.path().join("t.json")).expect("the timeline"))
        .expect("JSON");
    let compare = &t["proposal"]["compare"];
    let groups = |id: &str| (compare[id]["asPlanned"].clone(), compare[id]["notDone"].clone());
    assert_eq!(groups("pr:1"), (json!(["a1"]), json!([])), "the first pull request has the first slice only");
    assert_eq!(groups("pr:2"), (json!(["a1", "a2"]), json!(["a3"])));
    assert_eq!(groups("whole"), groups("pr:2"));
    let fqn = |id: &Value| t["types"][id.as_u64().expect("an id") as usize]["fqn"].clone();
    let not_planned: Vec<Value> =
        compare["pr:1"]["notPlanned"]["types"].as_array().expect("types").iter().map(fqn).collect();
    assert!(not_planned.is_empty(), "the index of the second pull request is not in the range of the first");
}

#[test]
fn a_pull_request_below_one_that_is_not_restacked_is_compared_from_its_own_base() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let base = head(&repo);
    git(&repo, &["switch", "-q", "-c", "feat/a"]);
    java(&repo, "core", "org.example.core.Cache", "");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add a cache"]);
    let a = head(&repo);
    // Main moves on, and #2 is put on the new main with its own copy of the cache: it is not restacked on #1.
    git(&repo, &["switch", "-q", "main"]);
    java(&repo, "core", "org.example.core.Dev", "");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "A change on main"]);
    let main = head(&repo);
    git(&repo, &["switch", "-q", "-c", "feat/b"]);
    java(&repo, "core", "org.example.core.Cache", "");
    java(&repo, "core", "org.example.core.Index", "Cache cache;");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Add a cache and an index"]);
    let b = head(&repo);
    let pr = |number: u32, head_name: &str, head: &str, base_name: &str, base: &str| {
        json!({"number": number, "title": format!("PR {number}"), "headRefName": head_name, "headRefOid": head,
               "baseRefName": base_name, "baseRefOid": base, "state": "OPEN", "isCrossRepository": false})
    };
    let stack = json!({"repo": "example/split", "baseOid": main,
                       "prs": [pr(1, "feat/a", &a, "main", &main), pr(2, "feat/b", &b, "feat/a", &a)]});
    write(root.path(), "stack.json", &stack.to_string());
    let version = json!({"title": "Split", "base": base, "branch": "feat/b", "summary": "S.", "items": [
        {"id": "a1", "op": "add", "type": "org.example.core.Cache", "kind": "class"},
        {"id": "a2", "op": "add", "type": "org.example.core.Index", "kind": "class"}],
        "split": [{"name": "Cache", "items": ["a1"]}, {"name": "Index", "items": ["a2"]}]});
    write(root.path(), "split.json", &version.to_string());
    let saved = larch(&repo, &["proposal", "save", "--file", "../split.json", "--note", "n", "--name", "split"]);
    assert_eq!(saved.code, 0, "{}", saved.err);
    git(&repo, &["switch", "-q", "main"]);
    let r =
        larch(&repo, &["index", "--fixture", "../stack.json", "--out", "../t.json", "--proposals", ".larch/proposals"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let t: Value = serde_json::from_str(&std::fs::read_to_string(root.path().join("t.json")).expect("the timeline"))
        .expect("JSON");
    let compare = &t["proposal"]["compare"];
    let groups = |id: &str| (compare[id]["asPlanned"].clone(), compare[id]["notDone"].clone());
    assert_eq!(groups("pr:1"), (json!(["a1"]), json!([])));
    assert_eq!(groups("whole"), (json!(["a1", "a2"]), json!([])));
    let fqn = |id: &Value| t["types"][id.as_u64().expect("an id") as usize]["fqn"].clone();
    for id in ["pr:1", "whole"] {
        let not_planned: Vec<Value> =
            compare[id]["notPlanned"]["types"].as_array().expect("types").iter().map(fqn).collect();
        assert!(not_planned.is_empty(), "{id}: the change on main is not a change of the stack: {not_planned:?}");
    }
}

#[test]
fn commands_at_the_same_time_lose_no_version() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let v = json!({"title": "P", "base": head(&repo), "branch": "x", "summary": "S.",
                   "items": [{"id": "a1", "op": "add", "type": "org.example.core.Cache", "kind": "class"}]});
    write(root.path(), "v.json", &v.to_string());
    let args = |command: &str| -> Vec<String> {
        let mut a = vec!["proposal".to_string(), command.to_string(), "--name".into(), "p".into()];
        match command {
            "save" => a.extend(["--file", "../v.json", "--note", "n"].map(String::from)),
            "note" => a.extend(["--item", "a1", "text"].map(String::from)),
            _ => {}
        }
        a
    };
    assert_eq!(larch(&repo, &args("save").iter().map(String::as_str).collect::<Vec<_>>()).code, 0);
    let children: Vec<(String, std::process::Child)> = ["save", "agree", "note"]
        .iter()
        .cycle()
        .take(30)
        .map(|command| {
            let child = Command::new(env!("CARGO_BIN_EXE_larch"))
                .args(args(command))
                .current_dir(&repo)
                .env("LARCH_CACHE", root.path().join("cache"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("larch starts");
            (command.to_string(), child)
        })
        .collect();
    for (command, child) in children {
        let out = child.wait_with_output().expect("larch ends");
        assert!(out.status.success(), "{command}: {}", String::from_utf8_lossy(&out.stderr));
    }
    let dir = repo.join(".larch/proposals/p");
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).expect("the index")).expect("JSON");
    let files = std::fs::read_dir(&dir).expect("the folder").filter_map(|e| e.ok()).filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.starts_with('v') && name.ends_with(".json")
    });
    assert_eq!(index["versions"].as_array().expect("versions").len(), 11);
    assert_eq!(files.count(), 11, "each version file is in the index");
    assert_eq!(std::fs::read_to_string(dir.join("notes.jsonl")).expect("the notes").lines().count(), 10);
    assert_eq!(larch(&repo, &args("save").iter().map(String::as_str).collect::<Vec<_>>()).out.trim(), "saved v012");
    assert!(!repo.join(".larch/proposals/p.lock").exists(), "no lock is left");

    // A command waits while another holds the lock.
    std::fs::write(repo.join(".larch/proposals/p.lock"), "").expect("a lock");
    let waiting = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(args("save"))
        .current_dir(&repo)
        .env("LARCH_CACHE", root.path().join("cache"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("larch starts");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!dir.join("v013.json").exists(), "no version while the lock is held");
    std::fs::remove_file(repo.join(".larch/proposals/p.lock")).expect("the lock goes");
    let out = waiting.wait_with_output().expect("larch ends");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "saved v013");
}

#[test]
fn a_version_changed_by_hand_is_refused_and_a_past_use_is_named() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = repository(root.path());
    let base = head(&repo);
    let v = json!({"title": "P", "base": base, "branch": "x", "summary": "S.",
                   "items": [{"id": "r1", "op": "remove", "type": "org.example.core.Writer"}]});
    write(root.path(), "v.json", &v.to_string());
    assert_eq!(larch(&repo, &["proposal", "save", "--file", "../v.json", "--note", "n", "--name", "p"]).code, 0);

    // The store used the writer: removing both, the removal of the store follows from r1, through a past use.
    std::fs::remove_file(repo.join("core/src/main/java/org/example/core/Writer.java")).expect("the writer goes");
    std::fs::remove_file(repo.join("core/src/main/java/org/example/core/Store.java")).expect("the store goes");
    let r = larch(&repo, &["proposal", "check", "--name", "p"]);
    assert!(
        r.out.contains("  type org.example.core.Store  (follows from r1: used org.example.core.Writer)\n"),
        "{}",
        r.out
    );

    let bad = json!({"title": "P", "base": base, "branch": "x",
                     "items": [{"id": "e", "op": "edge", "from": "a", "to": "b", "kind": "likes"}]});
    std::fs::write(repo.join(".larch/proposals/p/v001.json"), bad.to_string()).expect("a hand edit");
    let r = larch(&repo, &["proposal", "check", "--name", "p"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("v001: item e has an unknown edge kind: likes"), "{}", r.err);
}
