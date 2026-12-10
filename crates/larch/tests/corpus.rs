//! The Java corpus (`tests/corpus/`, format in its README): for each case, a git repository with its files, then
//! `larch facts` on it, and the result compared with the expected types, edges and files that must not parse.
//! Black-box: it runs only git and the binary.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const KINDS: [&str; 6] = ["extends", "implements", "field", "signature", "body", "creates"];

#[derive(Default)]
struct Case {
    files: Vec<(String, String)>,
    types: Option<BTreeSet<String>>,
    errors: BTreeSet<String>,
    edges: BTreeSet<String>,
}

/// A path without a `src/` folder goes in module `m` as main code.
fn case_path(path: &str) -> String {
    if path.starts_with("src/") || path.contains("/src/") {
        path.to_string()
    } else {
        format!("m/src/main/java/{path}")
    }
}

fn parse_case(text: &str) -> Case {
    let mut case = Case::default();
    let mut section = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(path) = line.strip_prefix("=== ") {
            case.files.push((case_path(path.trim()), String::new()));
            section = "file";
        } else if let Some(name) = trimmed.strip_prefix("--- ").filter(|n| matches!(*n, "types" | "errors" | "edges")) {
            section = name;
            if name == "types" {
                case.types.get_or_insert_with(BTreeSet::new);
            }
        } else if section == "file" {
            let file = &mut case.files.last_mut().expect("a file is open").1;
            file.push_str(line);
            file.push('\n');
        } else if !section.is_empty() && !trimmed.is_empty() && !line.starts_with('#') && trimmed != "(none)" {
            match section {
                "types" => case.types.as_mut().expect("types is open").insert(trimmed.to_string()),
                "errors" => case.errors.insert(case_path(trimmed)),
                _ => case.edges.insert(trimmed.to_string()),
            };
        }
    }
    case
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} in {}", dir.display());
}

/// The lines only in `expected` and the lines only in `actual`, or `None` when they are the same.
fn compare(what: &str, expected: &BTreeSet<String>, actual: &BTreeSet<String>) -> Option<String> {
    let missing: Vec<&String> = expected.difference(actual).collect();
    let extra: Vec<&String> = actual.difference(expected).collect();
    (!missing.is_empty() || !extra.is_empty()).then(|| format!("  {what}: missing {missing:#?}, extra {extra:#?}"))
}

fn run_case(name: &str, case: &Case, root: &Path) -> Result<(), String> {
    let Some(types) = &case.types else { return Err("the case has no --- types section".into()) };
    let dir = root.join(name);
    for (path, text) in &case.files {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().expect("a file has a folder")).expect("the folder is made");
        std::fs::write(&file, text).expect("the file is written");
    }
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "case"]);
    let output = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["facts", "--repo"])
        .arg(&dir)
        .args(["--at", "HEAD"])
        .env("LARCH_CACHE", root.join(".cache"))
        .output()
        .expect("larch runs");
    if !output.status.success() {
        return Err(format!("larch facts failed: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let facts: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("the output is not JSON: {e}"))?;
    let failed: BTreeSet<String> = facts["files"]
        .as_object()
        .expect("files is an object")
        .iter()
        .filter(|(_, f)| !f["error"].is_null())
        .map(|(path, _)| path.clone())
        .collect();
    let actual_types: BTreeSet<String> = facts["types"]
        .as_array()
        .expect("types is an array")
        .iter()
        .map(|t| {
            let scope = if t["test"].as_bool().expect("test is a boolean") { "test" } else { "main" };
            format!(
                "{}: {}, {}, {scope}",
                t["fqn"].as_str().unwrap(),
                t["kind"].as_str().unwrap(),
                t["module"].as_str().unwrap()
            )
        })
        .collect();
    let mut problems: Vec<String> = Vec::new();
    let mut actual_edges = BTreeSet::new();
    for e in facts["edges"].as_array().expect("edges is an array") {
        let kinds: Vec<&str> = e["kinds"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
        let in_order: Vec<&str> = KINDS.iter().copied().filter(|k| kinds.contains(k)).collect();
        let edge =
            format!("{} -> {}: {}", e["source"].as_str().unwrap(), e["target"].as_str().unwrap(), kinds.join(", "));
        if kinds != in_order {
            problems.push(format!("  kinds not in order: {edge}"));
        }
        actual_edges.insert(edge);
    }
    problems.extend(compare("files that do not parse", &case.errors, &failed));
    problems.extend(compare("types", types, &actual_types));
    problems.extend(compare("edges", &case.edges, &actual_edges));
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

#[test]
fn corpus() {
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut names: Vec<String> = std::fs::read_dir(&corpus)
        .expect("the corpus folder exists")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".txt"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "the corpus has cases");
    let root = tempfile::tempdir().expect("a temporary folder");
    let failures: Vec<String> = names
        .iter()
        .filter_map(|file| {
            let name = file.trim_end_matches(".txt");
            let case = parse_case(&std::fs::read_to_string(corpus.join(file)).expect("the case is read"));
            run_case(name, &case, root.path()).err().map(|e| format!("{name}:\n{e}"))
        })
        .collect();
    assert!(failures.is_empty(), "{} of {} cases fail:\n\n{}", failures.len(), names.len(), failures.join("\n\n"));
}
