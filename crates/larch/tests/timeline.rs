//! The timeline of a fixture stack, compared with its golden file. `tests/timeline/shop.bundle` holds a made-up
//! repository with a stack of three pull requests (`shop.stack.json`); `shop.timeline.json` is the expected timeline.
//! Black-box: the test clones the bundle and runs `larch index` on it.
//!
//! The compare first normalises both sides: type ids become FQNs, positions become SHAs, lists whose order means
//! nothing become objects, and the fields that change from run to run go. Scores may differ in the last digit.

use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

/// Fields that differ between runs.
const UNSTABLE: [&str; 4] = ["generatedAt", "stats/indexMillis", "stats/filesParsed", "stats/filesFromCache"];
/// Relative tolerance for scores: they have 4 significant digits.
const TOLERANCE: f64 = 1e-3;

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

/// Replaces `field` (a position) with its SHA.
fn pos(o: &mut Value, field: &str, shas: &[String]) {
    if let Some(p) = o.get(field).filter(|p| !p.is_null()) {
        o[field] = json!(shas[index(p)]);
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
    let shas: Vec<String> =
        positions.as_array().unwrap().iter().map(|p| p["sha"].as_str().unwrap().to_string()).collect();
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
        let key = format!("{} {} {}", shas[index(&c["pos"])], fqns[index(&c["type"])], c["kind"].as_str().unwrap());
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
        let name = match id.strip_prefix("c:") {
            Some(p) => format!("c:{}", shas[p.parse::<usize>().unwrap()]),
            None => id,
        };
        selections.insert(name, s);
    }
    d["selections"] = Value::Object(selections);
    d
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

fn is_score(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    matches!(parts.as_slice(), ["", "selections", _, "context", _] | ["", "selections", _, "related", _, "score"])
}

/// The lines only in `expected` (`- `) and only in `actual` (`+ `). Two scores at the same path within the tolerance
/// are not a difference.
fn differences(expected: &BTreeSet<String>, actual: &BTreeSet<String>) -> Vec<String> {
    let split = |l: &str| l.rsplit_once(" = ").map(|(p, v)| (p.to_string(), v.to_string())).unwrap();
    let only_expected: Vec<&String> = expected.difference(actual).collect();
    let mut out = Vec::new();
    let mut matched = BTreeSet::new();
    for line in actual.difference(expected) {
        let (path, value) = split(line);
        let twin = only_expected.iter().find(|e| split(e).0 == path).filter(|_| is_score(&path));
        let close = twin.is_some_and(|t| {
            let (x, y): (f64, f64) = (split(t).1.parse().unwrap(), value.parse().unwrap());
            (x - y).abs() <= TOLERANCE * x.abs().max(y.abs())
        });
        if close {
            matched.insert(twin.unwrap().to_string());
        } else {
            out.push(format!("+ {line}"));
        }
    }
    out.extend(only_expected.into_iter().filter(|e| !matched.contains(*e)).map(|e| format!("- {e}")));
    out.sort();
    out
}

#[test]
fn shop_stack_matches_its_golden() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/timeline");
    let root = tempfile::tempdir().expect("a temporary folder");
    let repo = root.path().join("shop");
    let status = Command::new("git")
        .args(["clone", "-q"])
        .arg(dir.join("shop.bundle"))
        .arg(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("git runs");
    assert!(status.success(), "the bundle clones");
    let out = root.path().join("timeline.json");
    let output = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["index", "--repo"])
        .arg(&repo)
        .arg("--fixture")
        .arg(dir.join("shop.stack.json"))
        .arg("--out")
        .arg(&out)
        .env("LARCH_CACHE", root.path().join(".cache"))
        .output()
        .expect("larch runs");
    assert!(output.status.success(), "larch index failed: {}", String::from_utf8_lossy(&output.stderr));
    let read = |p: PathBuf| -> Value { serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap() };
    let (mut expected, mut actual) = (BTreeSet::new(), BTreeSet::new());
    lines(&normalise(read(dir.join("shop.timeline.json"))), "", &mut expected);
    lines(&normalise(read(out)), "", &mut actual);
    let diff = differences(&expected, &actual);
    assert!(diff.is_empty(), "{} differences (- golden, + index):\n{}", diff.len(), diff.join("\n"));
}

#[test]
fn the_compare_sees_a_changed_kind_and_a_far_score() {
    let base = json!({
        "types": [{"id": 0, "fqn": "p.A", "name": "A", "kind": "class", "module": 0, "test": false}],
        "modules": ["m"], "prs": [], "edges": [],
        "positions": [{"pos": 0, "sha": "s0"}, {"pos": 1, "sha": "s1"}],
        "changes": [{"pos": 1, "type": 0, "kind": "SIG"}],
        "selections": {"whole": {"id": "whole", "from": 0, "to": 1, "touched": [0], "related": [],
                                 "context": [{"type": 0, "score": 0.1234}]}},
        "stats": {}
    });
    let flat = |v: Value| {
        let mut out = BTreeSet::new();
        lines(&normalise(v), "", &mut out);
        out
    };
    let mut kind = base.clone();
    kind["changes"][0]["kind"] = json!("BODY");
    assert_eq!(differences(&flat(base.clone()), &flat(kind)).len(), 2);
    let mut near = base.clone();
    near["selections"]["whole"]["context"][0]["score"] = json!(0.12345);
    assert!(differences(&flat(base.clone()), &flat(near)).is_empty());
    let mut far = base.clone();
    far["selections"]["whole"]["context"][0]["score"] = json!(0.13);
    assert_eq!(differences(&flat(base), &flat(far)).len(), 2);
}
