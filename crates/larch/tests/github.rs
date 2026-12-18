//! Black-box test of `larch index --pr`: a repository whose origin path holds `github.com/o/shop`, a fake `gh` first
//! on the PATH, and the binary. The clone lacks the heads of the two top pull requests, so the index must fetch them.
//! The top head has a name that git would read as an option. An open pull request from `main` into a release branch
//! must not join the stack, and the search stops at a protected branch. The default branch comes from gh while the
//! clone lacks `origin/HEAD`, and from `origin/HEAD` after that. A pull request from a fork is a stack of one, and its
//! head comes from `refs/pull/N/head`: its branch has the name of a branch of this repository, but is not one.
#![cfg(unix)]

mod common;

use common::server::{json, larch, serve, until};
use common::{git, write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Runs git in `dir` and gives its output.
fn out(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output().expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn java(dir: &Path, name: &str, body: &str) {
    write(dir, &format!("m/src/main/java/p/{name}.java"), &format!("package p;\n\npublic class {name} {{ {body} }}\n"));
}

/// Commits all changes on a new branch from `from`, and pushes it.
fn branch(dir: &Path, name: &str, from: &str, message: &str) {
    git(dir, &["switch", "-q", "-c", name, from]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["push", "-q", "origin", name]);
}

#[test]
fn index_pr_finds_the_stack_on_github_and_fetches_what_the_clone_lacks() {
    let root = tempfile::tempdir().expect("a temp folder");
    let origin = root.path().join("github.com/o/shop.git");
    std::fs::create_dir_all(&origin).expect("the origin folder");
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let work = root.path().join("work");
    git(root.path(), &["clone", "-q", origin.to_str().expect("UTF-8"), "work"]);
    java(&work, "Store", "");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "Base"]);
    git(&work, &["push", "-q", "origin", "main"]);
    java(&work, "Cache", "Store store;");
    branch(&work, "feat/a", "main", "Add a cache");
    // feat/b comes from another clone: the work clone never sees it.
    let other = root.path().join("other");
    git(root.path(), &["clone", "-q", "-b", "feat/a", origin.to_str().expect("UTF-8"), "other"]);
    java(&other, "Index", "Cache cache;");
    branch(&other, "feat/b", "feat/a", "Add an index");
    java(&other, "Stats", "Index index;");
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "Add stats"]);
    git(&other, &["push", "-q", "origin", "HEAD:refs/heads/--depth=1"]);
    let head = |b: &str| out(&origin, &["rev-parse", &format!("refs/heads/{b}")]);
    // The head of the fork pull request #9: GitHub keeps it as refs/pull/9/head, on no branch.
    git(&other, &["switch", "-q", "--detach", "origin/main"]);
    java(&other, "Forked", "Store store;");
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "Add a forked class"]);
    git(&other, &["push", "-q", "origin", "HEAD:refs/pull/9/head"]);
    let fork_head = out(&other, &["rev-parse", "HEAD"]);

    let pr = |number: u32, head_name: &str, base: &str, fork: bool| {
        serde_json::json!({
            "number": number, "title": format!("PR {number}"), "headRefName": head_name, "headRefOid": head(head_name),
            "baseRefName": base, "baseRefOid": head(base), "state": "OPEN", "isCrossRepository": fork,
            "body": format!("About #{number}."),
        })
    };
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).expect("the bin folder");
    let mut release = pr(4, "main", "main", false);
    release["baseRefName"] = "release".into();
    let mut fork = pr(9, "feat/a", "main", true);
    fork["headRefOid"] = fork_head.clone().into();
    let list = serde_json::json!([
        pr(3, "--depth=1", "feat/b", false),
        release,
        pr(2, "feat/b", "feat/a", false),
        fork,
        pr(1, "feat/a", "main", false)
    ]);
    std::fs::write(bin.join("prs.json"), list.to_string()).expect("the list is written");
    let mut list = list;
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\n\
         # A fake gh: the list prints prs.json, the protected branches are in protected (else none), the default\n\
         # branch is in default (else the call fails). GH_FAIL makes all calls fail.\n\
         [ -n \"$GH_FAIL\" ] && { echo 'gh: no network' >&2; exit 1; }\n\
         dir=$(dirname \"$0\")\n\
         case \"$*\" in\n\
         \"pr list -R o/shop --state open --limit 5000 --json \"*) cat \"$dir/prs.json\" ;;\n\
         \"api --paginate --jq .[].name repos/o/shop/branches?protected=true&per_page=100\") cat \"$dir/protected\" 2>/dev/null; exit 0 ;;\n\
         \"api --jq .default_branch repos/o/shop\") cat \"$dir/default\" ;;\n\
         *) echo \"fake gh: unexpected call: $*\" >&2; exit 1 ;;\n\
         esac\n",
    )
    .expect("gh is written");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("gh can run");

    let index = |number: &str, fail: bool| {
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let mut command = Command::new(env!("CARGO_BIN_EXE_larch"));
        command.args(["index", "--pr", number, "--repo"]).arg(&work).arg("--out").arg(root.path().join("t.json"));
        command.env("PATH", path).env("LARCH_CACHE", root.path().join("cache"));
        if fail {
            command.env("GH_FAIL", "1");
        }
        command.output().expect("larch runs")
    };

    let failed = index("1", true);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("gh: no network"));

    // The clone of an empty origin has no origin/HEAD: gh gives the default branch.
    std::fs::write(bin.join("default"), "main\n").expect("the default branch is written");

    let timeline = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(root.path().join("t.json")).expect("the timeline")).expect("JSON")
    };
    let fork = index("9", false);
    assert!(fork.status.success(), "{}", String::from_utf8_lossy(&fork.stderr));
    assert_eq!(timeline()["key"]["prs"], serde_json::json!([9]), "#2 is not on top of the fork's feat/a");
    assert_eq!(timeline()["key"]["headOids"], serde_json::json!([fork_head]));
    assert_eq!(out(&work, &["cat-file", "-t", &fork_head]), "commit", "the head of #9 was fetched");
    let done = index("1", false);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let t = timeline();
    assert_eq!(t["key"]["repo"], "o/shop");
    assert_eq!(t["key"]["prs"], serde_json::json!([1, 2, 3]));
    assert_eq!(t["key"]["headOids"], serde_json::json!([head("feat/a"), head("feat/b"), head("--depth=1")]));
    assert_eq!(t["warnings"], serde_json::json!([]));
    assert_eq!(t["prs"][1]["description"], "About #2.");
    assert_eq!(t["prs"][1]["url"], "https://github.com/o/shop/pull/2");
    let subjects: Vec<&str> =
        t["positions"].as_array().expect("positions").iter().map(|p| p["subject"].as_str().unwrap_or("")).collect();
    assert_eq!(subjects, ["Base", "Add a cache", "Add an index", "Add stats"]);
    assert_eq!(out(&work, &["cat-file", "-t", &head("--depth=1")]), "commit", "the head of #3 was fetched");
    assert_eq!(out(&work, &["rev-parse", "--is-shallow-repository"]), "false", "the branch name was not an option");

    // With feat/b protected, the stack of #3 is #3 alone.
    std::fs::write(bin.join("protected"), "feat/b\n").expect("the protected branches are written");
    let done = index("3", false);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(timeline()["key"]["prs"], serde_json::json!([3]));
    std::fs::remove_file(bin.join("protected")).expect("no protected branches");

    // With origin/HEAD, gh is not asked for the default branch.
    std::fs::remove_file(bin.join("default")).expect("gh has no default branch");
    git(&work, &["remote", "set-head", "origin", "main"]);
    let done = index("1", false);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(timeline()["key"]["prs"], serde_json::json!([1, 2, 3]));

    // #5 is a sibling of #2 on feat/a, listed after it: the stack of #5 is #1, #5. A check on GitHub must find the
    // stack from #5 again, not from #1 (that gives #1, #2, #3): else the server builds everything at each check.
    java(&work, "Sibling", "Cache cache;");
    branch(&work, "feat/s", "feat/a", "Add a sibling");
    list.as_array_mut().expect("a list").push(pr(5, "feat/s", "feat/a", false));
    std::fs::write(bin.join("prs.json"), list.to_string()).expect("the list is written");
    let mut command = larch(&root.path().join("cache"));
    command.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
    command.args(["serve", "--repo"]).arg(&work).args(["--port", "0", "--no-open", "--interval", "1"]);
    let server = serve(command);
    let built = json(server.port, "/api/timeline");
    assert_eq!(built["key"]["prs"], serde_json::json!([1, 5]));
    let mut last = String::new();
    for n in 0..3 {
        last = until(&format!("check {n} on GitHub"), || {
            let check = json(server.port, "/api/status")["lastCheck"].as_str().unwrap_or("").to_string();
            (!check.is_empty() && check != last).then_some(check)
        });
    }
    let status = json(server.port, "/api/status");
    assert_eq!(status["problem"], serde_json::Value::Null);
    assert_eq!(status["stale"], false);
    let now = json(server.port, "/api/timeline");
    assert_eq!(now["generatedAt"], built["generatedAt"], "no build after the checks");
}
