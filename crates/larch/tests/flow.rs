//! Black-box test of `larch flow check` on the `shop` bundle of `tests/timeline/` and its flow.
#![cfg(unix)]

mod common;

use common::write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
