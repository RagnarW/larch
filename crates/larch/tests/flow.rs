//! Black-box tests of flows: `larch flow check` on the `shop` bundle of `tests/timeline/` and its flow, and the flows
//! section of `larch index` on a repository with commits at fixed dates.
#![cfg(unix)]

mod common;

use common::write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Runs git in `dir` with no user config, and the author and commit date `date`. Gives the output.
fn git_at(dir: &Path, date: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Commits all changes at `date`, and gives the SHA.
fn commit(dir: &Path, date: &str, message: &str) -> String {
    git_at(dir, date, &["add", "-A"]);
    git_at(dir, date, &["commit", "-q", "-m", message]);
    git_at(dir, date, &["rev-parse", "HEAD"])
}

fn java(dir: &Path, module: &str, name: &str, body: &str) {
    write(
        dir,
        &format!("{module}/src/main/java/p/{name}.java"),
        &format!("package p;\npublic class {name} {{ {body} }}\n"),
    );
}

fn larch(repo: &Path, file: &Path, at: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["flow", "check", "--repo"])
        .arg(repo)
        .arg("--file")
        .arg(file)
        .args(["--at", at])
        .env("LARCH_CACHE", repo.join("../cache"))
        .output()
        .expect("larch runs")
}

#[test]
fn flow_check_counts_a_good_flow_and_names_each_problem_of_a_bad_one() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/timeline");
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = root.path().join("shop");
    let status = Command::new("git")
        .args(["clone", "-q"])
        .arg(dir.join("shop.bundle"))
        .arg(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(status.status.success());
    let flow = dir.join("shop.flows/place-order.json");
    let checked: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&flow).expect("the flow")).expect("JSON");
    let at = checked["checkedAt"].as_str().expect("checkedAt");

    let good = larch(&repo, &flow, at);
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    assert_eq!(
        String::from_utf8_lossy(&good.stdout).trim(),
        format!("place-order: 7 steps, 3 lanes, 12 anchors resolve at {at}")
    );

    let mut bad = checked.clone();
    bad["checkedAt"] = "0".repeat(40).into();
    bad["steps"][0]["anchors"][0]["fqn"] = "org.example.app.Gone".into();
    bad["handoffs"][0]["kind"] = "mail".into();
    write(root.path(), "bad.json", &bad.to_string());
    let out = larch(&repo, &root.path().join("bad.json"), at);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "bad.json: step 1 (route): anchor org.example.app.Gone does not resolve",
            "bad.json: hand-off route -> handle: unknown kind 'mail'",
        ]
    );
    assert!(lines[2].starts_with(&format!("bad.json: checkedAt: no commit '{}' in ", "0".repeat(40))), "{text}");

    let none = larch(&repo, &flow, "no-such-commit");
    assert_eq!(none.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&none.stderr).starts_with("flow check: no commit no-such-commit in "));
}

#[test]
fn the_history_of_a_step_is_in_its_window_on_its_files() {
    let root = tempfile::tempdir().expect("a temp folder");
    let repo = root.path().join("repo");
    std::fs::create_dir(&repo).expect("the repo folder");
    git_at(&repo, "2025-01-01T00:00:00Z", &["init", "-q", "-b", "main"]);
    // The file of the cache has a path outside ASCII: git must give it as it is.
    java(&repo, "kern", "Store", "");
    let old = commit(&repo, "2025-01-01T00:00:00Z", "Add the store");
    // This commit adds the file of the cache step, not of the store step: it is new for the cache only.
    java(&repo, "kern", "Store", "int size;");
    java(&repo, "k\u{f6}rn", "Cache", "");
    let middle = commit(&repo, "2025-10-01T00:00:00Z", "Count the store, add the cache");
    java(&repo, "k\u{f6}rn", "Cache", "Store store;");
    let base = commit(&repo, "2026-01-01T00:00:00Z", "Let the cache use the store");
    // The pull request moves the cache to another module: its file at the base is the one with a history.
    std::fs::remove_dir_all(repo.join("k\u{f6}rn")).expect("the old module goes");
    java(&repo, "other", "Cache", "Store store;");
    git_at(&repo, "2026-02-01T00:00:00Z", &["switch", "-q", "-c", "feat/move"]);
    let head = commit(&repo, "2026-02-01T00:00:00Z", "Move the cache");

    let flow = serde_json::json!({
        "id": "read", "title": "Read", "checkedAt": "0".repeat(40),
        "paths": [{"id": "main", "label": "Main", "default": true}],
        "lanes": [{"id": "core", "name": "Core", "kind": "layer"}],
        "steps": [
            {"id": "store", "number": 1, "title": "Store", "lane": "core", "kind": "step", "description": "",
             "anchors": [{"fqn": "p.Store", "role": "primary"}]},
            {"id": "cache", "number": 2, "title": "Cache", "lane": "core", "kind": "step", "description": "",
             "anchors": [{"fqn": "p.Cache", "role": "primary"}]}
        ],
        "handoffs": []
    });
    write(root.path(), "flows/read.json", &flow.to_string());
    let stack = |history: Option<serde_json::Value>| {
        let mut s = serde_json::json!({
            "repo": "example/flows", "baseOid": base,
            "prs": [{"number": 1, "title": "Move the cache", "headRefName": "feat/move", "headRefOid": head,
                     "baseRefName": "main", "baseRefOid": base, "state": "OPEN", "isCrossRepository": false}]
        });
        if let Some(h) = history {
            s["history"] = h;
        }
        write(root.path(), "stack.json", &s.to_string());
        let out = Command::new(env!("CARGO_BIN_EXE_larch"))
            .args(["index", "--repo"])
            .arg(&repo)
            .arg("--fixture")
            .arg(root.path().join("stack.json"))
            .arg("--out")
            .arg(root.path().join("t.json"))
            .arg("--flows")
            .arg(root.path().join("flows"))
            .env("LARCH_CACHE", root.path().join("cache"))
            .output()
            .expect("larch runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let t: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.path().join("t.json")).expect("the timeline"))
                .expect("JSON");
        let steps = t["flows"][0]["steps"].clone();
        assert!(steps[0].get("drift").is_none(), "checkedAt is not a commit: no drift");
        let history = |n: usize| -> Vec<(String, bool)> {
            steps[n]["history"]
                .as_array()
                .expect("a history")
                .iter()
                .map(|c| (c["sha"].as_str().expect("a SHA").to_string(), c["new"].as_bool().expect("new")))
                .collect()
        };
        (history(0), history(1))
    };
    let short = |sha: &str| sha[..10].to_string();

    // The default window: the 6 months before the base. The first commit is older.
    let (store, cache) = stack(None);
    assert_eq!(store, [(short(&middle), false)], "the file of another step does not make it new");
    assert_eq!(cache, [(short(&base), false), (short(&middle), true)]);

    // A window that the stack file pins.
    let (store, cache) = stack(Some(serde_json::json!({"since": "2024-06-01T00:00:00Z", "until": base})));
    assert_eq!(store, [(short(&middle), false), (short(&old), true)]);
    assert_eq!(cache, [(short(&base), false), (short(&middle), true)]);
}
