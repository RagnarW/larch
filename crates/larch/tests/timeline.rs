//! The timelines of fixture stacks, compared with their golden files. Each bundle in `tests/timeline/` holds a made-up
//! repository; each `NAME.stack.json` a stack in it, and `NAME.timeline.json` the expected timeline:
//! - `shop`: three pull requests: new, moved and removed types, uses that start, stop and move. It has a flow
//!   (`shop.flows/`), with a variant and drift, and a proposal with two versions and a note (`shop.proposals/`),
//!   bound to the head branch of the top pull request.
//! - `edge`: four pull requests: a merge commit, a pull request that is not restacked (its first position repeats a
//!   commit), one with no commits, moves between packages, modules and test code, a kind change, a path outside ASCII.
//! - `edge-top-empty`: the first three of them, so the top pull request has no commits.
//!
//! Black-box: the test clones the bundle and runs `larch index` on it, with the flows in `BUNDLE.flows/` and the
//! proposals in `BUNDLE.proposals/` (no folder: none).
//!
//! The compare first normalises both sides: type ids become FQNs, positions become SHAs, lists whose order means
//! nothing become objects, and the fields that change from run to run go. Then all values must be the same.

mod common;

use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Fields that differ between runs.
const UNSTABLE: [&str; 4] = ["generatedAt", "stats/indexMillis", "stats/filesParsed", "stats/filesFromCache"];

fn take(v: &mut Value, key: &str) -> Value {
    v.as_object_mut().and_then(|o| o.remove(key)).unwrap_or(Value::Null)
}

fn index(v: &Value) -> usize {
    v.as_u64().expect("an index") as usize
}

fn names(ids: &Value, list: &[String]) -> Value {
    let set: BTreeSet<&String> = ids.as_array().expect("a list of ids").iter().map(|i| &list[index(i)]).collect();
    json!(set)
}

/// The name of a position: its SHA, with `#1`, `#2`, ... when the SHA is at more than one position, or `end` for the
/// position after the last (the first position of a top pull request with no commits).
fn at(names: &[String], pos: usize) -> String {
    names.get(pos).cloned().unwrap_or_else(|| "end".to_string())
}

fn position_names(shas: &[String]) -> Vec<String> {
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    shas.iter()
        .map(|sha| {
            if shas.iter().filter(|s| *s == sha).count() == 1 {
                return sha.clone();
            }
            let n = seen.entry(sha).or_insert(0);
            *n += 1;
            format!("{sha}#{n}")
        })
        .collect()
}

/// Replaces `field` (a position) with its name.
fn pos(o: &mut Value, field: &str, shas: &[String]) {
    if let Some(p) = o.get(field).filter(|p| !p.is_null()) {
        o[field] = json!(at(shas, index(p)));
    }
}

fn normalise(mut d: Value) -> Value {
    for path in UNSTABLE {
        match path.split_once('/') {
            Some((parent, child)) => drop(take(&mut d[parent], child)),
            None => drop(take(&mut d, path)),
        }
    }
    let fqns: Vec<String> =
        d["types"].as_array().unwrap().iter().map(|t| t["fqn"].as_str().unwrap().to_string()).collect();
    let mut positions = take(&mut d, "positions");
    let shas: Vec<String> = position_names(
        &positions.as_array().unwrap().iter().map(|p| p["sha"].as_str().unwrap().to_string()).collect::<Vec<_>>(),
    );
    for p in positions.as_array_mut().unwrap() {
        take(p, "pos");
    }
    d["positions"] = positions;
    let modules = take(&mut d, "modules");

    let mut types = Map::new();
    for mut t in take(&mut d, "types").as_array().cloned().unwrap() {
        let fqn = take(&mut t, "fqn").as_str().unwrap().to_string();
        take(&mut t, "id");
        t["module"] = modules[index(&t["module"])].clone();
        types.insert(fqn, t);
    }
    d["types"] = Value::Object(types);

    for p in d["prs"].as_array_mut().unwrap() {
        pos(p, "firstPos", &shas);
        pos(p, "lastPos", &shas);
    }

    let mut changes = Map::new();
    for mut c in take(&mut d, "changes").as_array().cloned().unwrap() {
        let key =
            format!("{} {} {}", at(&shas, index(&c["pos"])), fqns[index(&c["type"])], c["kind"].as_str().unwrap());
        for field in ["pos", "type", "kind"] {
            take(&mut c, field);
        }
        if let Some(m) = c.get("movedFrom").filter(|m| !m.is_null()) {
            c["movedFrom"] = json!(fqns[index(m)]);
        }
        changes.insert(key, c);
    }
    d["changes"] = Value::Object(changes);

    let mut edges = Map::new();
    for mut e in take(&mut d, "edges").as_array().cloned().unwrap() {
        let key = format!("{} -> {}", fqns[index(&e["source"])], fqns[index(&e["target"])]);
        let mut intervals = take(&mut e, "intervals");
        for i in intervals.as_array_mut().unwrap() {
            pos(i, "from", &shas);
            pos(i, "to", &shas);
        }
        edges.insert(key, intervals);
    }
    d["edges"] = Value::Object(edges);

    let mut selections = Map::new();
    for (id, mut s) in take(&mut d, "selections").as_object().cloned().unwrap() {
        take(&mut s, "id");
        pos(&mut s, "from", &shas);
        pos(&mut s, "to", &shas);
        s["touched"] = names(&s["touched"], &fqns);
        let mut related = Map::new();
        for mut r in take(&mut s, "related").as_array().cloned().unwrap() {
            let fqn = fqns[index(&take(&mut r, "type"))].clone();
            r["startedBy"] = names(&r["startedBy"], &fqns);
            r["stoppedBy"] = names(&r["stoppedBy"], &fqns);
            related.insert(fqn, r);
        }
        s["related"] = Value::Object(related);
        let mut context = Map::new();
        for r in take(&mut s, "context").as_array().cloned().unwrap() {
            context.insert(fqns[index(&r["type"])].clone(), r["score"].clone());
        }
        s["context"] = Value::Object(context);
        selections.insert(selection_name(&id, &shas), s);
    }
    d["selections"] = Value::Object(selections);

    // Flows: the anchors of each step by position name, with FQNs; the touched steps by selection name.
    for f in d.get_mut("flows").and_then(Value::as_array_mut).into_iter().flatten() {
        for step in f["steps"].as_array_mut().unwrap() {
            let mut anchors = Map::new();
            for mut a in take(step, "anchors").as_array().cloned().unwrap() {
                let sha = at(&shas, index(&take(&mut a, "pos")));
                let resolved: Map<String, Value> = a["anchors"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(fqn, id)| (fqn.clone(), json!(fqns[index(id)])))
                    .collect();
                a["anchors"] = Value::Object(resolved);
                anchors.insert(sha, a);
            }
            step["anchors"] = Value::Object(anchors);
        }
        let touched: Map<String, Value> = take(f, "touched")
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, t)| (selection_name(id, &shas), t.clone()))
            .collect();
        f["touched"] = Value::Object(touched);
    }

    // The compare of the proposal: types and edges by name, each with the item that it follows from.
    if let Some(compare) = d.get_mut("proposal").and_then(|p| p.get_mut("compare")).and_then(Value::as_object_mut) {
        for c in compare.values_mut() {
            let not_planned = &mut c["notPlanned"];
            for (types, links) in [("types", "links"), ("changed", "changedLinks")] {
                let ids = take(not_planned, types);
                let ls = take(not_planned, links);
                let mut named = BTreeSet::new();
                for (i, id) in ids.as_array().unwrap().iter().enumerate() {
                    let t = &fqns[index(id)];
                    named.insert(match ls.get(i).filter(|l| !l.is_null()) {
                        None => t.clone(),
                        Some(l) => {
                            let verb = match (l["out"].as_bool().unwrap(), l["past"].as_bool().unwrap()) {
                                (true, false) => "uses",
                                (true, true) => "used",
                                (false, false) => "used by",
                                (false, true) => "was used by",
                            };
                            format!("{t} <- {} {verb} {}", l["item"].as_str().unwrap(), fqns[index(&l["type"])])
                        }
                    });
                }
                not_planned[types] = json!(named);
            }
            let edges: BTreeSet<String> = take(not_planned, "edges")
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let item = e.get("item").and_then(Value::as_str).map_or(String::new(), |i| format!(" <- {i}"));
                    format!(
                        "{} -> {} {} {}{item}",
                        fqns[index(&e["source"])],
                        fqns[index(&e["target"])],
                        e["kind"].as_str().unwrap(),
                        e["op"].as_str().unwrap()
                    )
                })
                .collect();
            not_planned["edges"] = json!(edges);
        }
    }
    d
}

/// The name of a selection: a commit selection `c:N` gets the name of position N.
fn selection_name(id: &str, shas: &[String]) -> String {
    match id.strip_prefix("c:") {
        Some(p) => format!("c:{}", at(shas, p.parse::<usize>().unwrap())),
        None => id.to_string(),
    }
}

/// One line for each leaf value: `/path/to/leaf = value`. An empty object or list is a leaf.
fn lines(v: &Value, path: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) if !o.is_empty() => o.iter().for_each(|(k, x)| lines(x, &format!("{path}/{k}"), out)),
        Value::Array(a) if !a.is_empty() => {
            a.iter().enumerate().for_each(|(i, x)| lines(x, &format!("{path}/{i}"), out))
        }
        _ => {
            out.insert(format!("{path} = {v}"));
        }
    }
}

/// The lines only in `expected` (`- `) and only in `actual` (`+ `).
fn differences(expected: &BTreeSet<String>, actual: &BTreeSet<String>) -> Vec<String> {
    let mut out: Vec<String> = expected.difference(actual).map(|l| format!("- {l}")).collect();
    out.extend(actual.difference(expected).map(|l| format!("+ {l}")));
    out.sort();
    out
}

/// Clones the bundle, indexes the stack, and gives the differences from the golden.
fn check(dir: &Path, root: &Path, bundle: &str, name: &str) -> Vec<String> {
    let repo = root.join(bundle);
    if !repo.exists() {
        let status = Command::new("git")
            .args(["clone", "-q"])
            .arg(dir.join(format!("{bundle}.bundle")))
            .arg(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("git runs");
        assert!(status.success(), "the bundle {bundle} clones");
    }
    let out = root.join(format!("{name}.json"));
    let output = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["index", "--repo"])
        .arg(&repo)
        .arg("--fixture")
        .arg(dir.join(format!("{name}.stack.json")))
        .arg("--out")
        .arg(&out)
        .arg("--flows")
        .arg(dir.join(format!("{bundle}.flows")))
        .arg("--proposals")
        .arg(dir.join(format!("{bundle}.proposals")))
        .env("LARCH_CACHE", root.join(".cache"))
        .output()
        .expect("larch runs");
    if !output.status.success() {
        return vec![format!("larch index failed: {}", String::from_utf8_lossy(&output.stderr))];
    }
    let read = |p: PathBuf| -> Value { serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap() };
    let (mut expected, mut actual) = (BTreeSet::new(), BTreeSet::new());
    lines(&normalise(read(dir.join(format!("{name}.timeline.json")))), "", &mut expected);
    lines(&normalise(read(out)), "", &mut actual);
    differences(&expected, &actual)
}

#[test]
fn fixture_stacks_match_their_goldens() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/timeline");
    let root = tempfile::tempdir().expect("a temporary folder");
    let mut failures = Vec::new();
    for (bundle, name) in [("shop", "shop"), ("edge", "edge"), ("edge", "edge-top-empty")] {
        let diff = check(&dir, root.path(), bundle, name);
        if !diff.is_empty() {
            failures.push(format!("{name}: {} differences (- golden, + index):\n{}", diff.len(), diff.join("\n")));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn the_compare_sees_kinds_scores_and_repeated_commits() {
    let base = json!({
        "types": [{"id": 0, "fqn": "p.A", "name": "A", "kind": "class", "module": 0, "test": false}],
        "modules": ["m"], "edges": [],
        "prs": [{"number": 2, "firstPos": 3, "lastPos": 2}],
        "positions": [{"pos": 0, "sha": "s0"}, {"pos": 1, "sha": "s1"}, {"pos": 2, "sha": "s0"}],
        "changes": [{"pos": 1, "type": 0, "kind": "SIG"}],
        "selections": {
            "c:1": {"id": "c:1", "from": 0, "to": 1, "touched": [0], "related": [], "context": []},
            "c:2": {"id": "c:2", "from": 1, "to": 2, "touched": [0], "related": [],
                    "context": [{"type": 0, "score": 0.1234}]}
        },
        "stats": {}
    });
    let flat = |v: Value| {
        let mut out = BTreeSet::new();
        lines(&normalise(v), "", &mut out);
        out
    };
    // A position after the last is "end"; a repeated commit has a number.
    assert!(flat(base.clone()).contains("/prs/0/firstPos = \"end\""));
    assert!(flat(base.clone()).contains("/selections/c:s0#2/to = \"s0#2\""));
    let mut kind = base.clone();
    kind["changes"][0]["kind"] = json!("BODY");
    assert_eq!(differences(&flat(base.clone()), &flat(kind)).len(), 2);
    // Scores must be the same, also in the last digit.
    let mut near = base.clone();
    near["selections"]["c:2"]["context"][0]["score"] = json!(0.1235);
    assert_eq!(differences(&flat(base.clone()), &flat(near)).len(), 2);
    // The step into the second s0 is not the step into the first.
    let mut moved = base.clone();
    moved["selections"]["c:2"]["touched"] = json!([]);
    assert_eq!(differences(&flat(base), &flat(moved)).len(), 2);
}

/// The SHA of a commit.
fn rev(dir: &Path, name: &str) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(["rev-parse", name]).output().expect("git runs");
    String::from_utf8(out.stdout).expect("UTF-8").trim().to_string()
}

fn java(dir: &Path, name: &str) {
    common::write(dir, &format!("m/src/main/java/p/{name}.java"), &format!("package p;\n\npublic class {name} {{}}\n"));
}

fn commit(dir: &Path, message: &str) -> String {
    common::git(dir, &["add", "-A"]);
    common::git(dir, &["commit", "-q", "-m", message]);
    rev(dir, "HEAD")
}

fn pr(number: u32, head: &str, head_oid: &str, base: &str, base_oid: &str) -> Value {
    json!({"number": number, "title": format!("PR {number}"), "headRefName": head, "headRefOid": head_oid,
           "baseRefName": base, "baseRefOid": base_oid, "state": "OPEN", "isCrossRepository": false, "body": ""})
}

/// Two pull requests: #1 adds A on one commit of dev, #2 (not restacked) adds A and B on another. `newer`: #2 is on
/// a commit of dev after the one of #1, else before it. Gives the index and the SHA of the commit of #2 on dev.
fn not_restacked(root: &Path, newer: bool) -> (Value, String) {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).expect("the repo folder");
    common::git(&repo, &["init", "-q", "-b", "dev"]);
    java(&repo, "Store");
    let first = commit(&repo, "Base");
    java(&repo, "Dev");
    let second = commit(&repo, "A change on dev");
    let (a_base, b_base) = if newer { (&first, &second) } else { (&second, &first) };
    common::git(&repo, &["switch", "-q", "-c", "feat/a", a_base]);
    java(&repo, "A");
    let a = commit(&repo, "Add A");
    common::git(&repo, &["switch", "-q", "-c", "feat/b", b_base]);
    java(&repo, "A");
    commit(&repo, "Add A");
    java(&repo, "B");
    let b = commit(&repo, "Add B");
    let stack = json!({"repo": "example/split", "baseOid": second,
        "prs": [pr(1, "feat/a", &a, "dev", &second), pr(2, "feat/b", &b, "feat/a", &a)]});
    let stack_file = root.join("stack.json");
    std::fs::write(&stack_file, stack.to_string()).expect("the stack is written");
    let out = root.join("out.json");
    let output = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["index", "--repo"])
        .arg(&repo)
        .arg("--fixture")
        .arg(&stack_file)
        .arg("--out")
        .arg(&out)
        .env("LARCH_CACHE", root.join(".cache"))
        .output()
        .expect("larch runs");
    assert!(output.status.success(), "larch index: {}", String::from_utf8_lossy(&output.stderr));
    (serde_json::from_str(&std::fs::read_to_string(out).unwrap()).unwrap(), b_base.clone())
}

#[test]
fn the_whole_stack_starts_where_a_pull_request_that_is_not_restacked_starts() {
    for newer in [false, true] {
        let root = tempfile::tempdir().expect("a temporary folder");
        let (d, b_base) = not_restacked(root.path(), newer);
        let whole = &d["selections"]["whole"];
        let from = index(&whole["from"]);
        assert_eq!(d["positions"][from]["sha"], b_base.as_str(), "newer: {newer}");
        let fqns: Vec<&str> = d["types"].as_array().unwrap().iter().map(|t| t["fqn"].as_str().unwrap()).collect();
        let touched: BTreeSet<&str> = whole["touched"].as_array().unwrap().iter().map(|i| fqns[index(i)]).collect();
        assert_eq!(touched, BTreeSet::from(["p.A", "p.B"]), "newer: {newer}");
        // The change events in the range of the selection: the page builds the map from these.
        let shown: BTreeSet<&str> = d["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| (from + 1..=index(&whole["to"])).contains(&index(&c["pos"])))
            .map(|c| fqns[index(&c["type"])])
            .collect();
        assert_eq!(shown, BTreeSet::from(["p.A", "p.B"]), "newer: {newer}");
    }
}
