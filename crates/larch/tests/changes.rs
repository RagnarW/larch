//! The change corpus (`tests/changes/`, format in its README): for each case, a git repository with a commit before
//! and a commit after the change, then `larch changes` between them, and the events compared with the expected
//! events. Black-box: it runs only git and the binary.

mod common;

use common::{case_path, cases, git, write};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

struct Case {
    before: Vec<(String, String)>,
    after: Vec<(String, String)>,
    /// Sorted.
    changes: Vec<String>,
}

fn parse_case(text: &str) -> Result<Case, String> {
    let mut case = Case { before: Vec::new(), after: Vec::new(), changes: Vec::new() };
    // The open file: in before, in after, or in both.
    let mut open: Option<(bool, bool)> = None;
    let (mut in_changes, mut has_changes) = (false, false);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = line.strip_prefix("=== ") {
            let (side, path) = rest.split_once(' ').ok_or_else(|| format!("bad file line: {line}"))?;
            let (before, after) = match side {
                "before" => (true, false),
                "after" => (false, true),
                "both" => (true, true),
                _ => return Err(format!("bad file line: {line}")),
            };
            let file = (case_path(path.trim()), String::new());
            if before {
                case.before.push(file.clone());
            }
            if after {
                case.after.push(file);
            }
            open = Some((before, after));
            in_changes = false;
        } else if trimmed == "--- changes" {
            open = None;
            in_changes = true;
            has_changes = true;
        } else if let Some((before, after)) = open {
            for (on, files) in [(before, &mut case.before), (after, &mut case.after)] {
                if on {
                    let file = &mut files.last_mut().expect("a file is open").1;
                    file.push_str(line);
                    file.push('\n');
                }
            }
        } else if in_changes && !trimmed.is_empty() && !line.starts_with('#') && trimmed != "(none)" {
            case.changes.push(trimmed.to_string());
        }
    }
    if !has_changes {
        return Err("the case has no \"--- changes\" section".into());
    }
    case.changes.sort();
    Ok(case)
}

/// One event in the case format.
fn event_line(c: &Value) -> String {
    let (fqn, kind) = (c["fqn"].as_str().unwrap_or_default(), c["kind"].as_str().unwrap_or_default());
    let members: Vec<&str> =
        c["members"].as_array().map(|m| m.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    match kind {
        "MOVED" => format!("{fqn}: MOVED from {}", c["movedFrom"].as_str().unwrap_or_default()),
        "SIG" if !members.is_empty() => format!("{fqn}: SIG {}", members.join(", ")),
        _ => format!("{fqn}: {kind}"),
    }
}

fn run_case(name: &str, case: &Case, root: &Path) -> Result<(), String> {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("the case folder is made");
    git(&dir, &["init", "-q"]);
    for (path, text) in &case.before {
        write(&dir, path, text);
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "before"]);
    git(&dir, &["rm", "-rq", "--ignore-unmatch", "."]);
    for (path, text) in &case.after {
        write(&dir, path, text);
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "after"]);
    let output = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["changes", "--repo"])
        .arg(&dir)
        .args(["--from", "HEAD~1", "--to", "HEAD"])
        .env("LARCH_CACHE", root.join(".cache"))
        .output()
        .expect("larch runs");
    if !output.status.success() {
        return Err(format!("larch changes failed: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let out: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("the output is not JSON: {e}"))?;
    let mut actual: Vec<String> =
        out["changes"].as_array().expect("changes is an array").iter().map(event_line).collect();
    actual.sort();
    if actual == case.changes {
        return Ok(());
    }
    let missing: Vec<&String> = case.changes.iter().filter(|e| !actual.contains(e)).collect();
    let extra: Vec<&String> = actual.iter().filter(|e| !case.changes.contains(e)).collect();
    Err(format!("  expected {:#?}\n  actual {actual:#?}\n  missing {missing:#?}\n  extra {extra:#?}", case.changes))
}

#[test]
fn change_corpus() {
    let (dir, names) = cases("tests/changes");
    let root = tempfile::tempdir().expect("a temporary folder");
    let failures: Vec<String> = names
        .iter()
        .filter_map(|file| {
            let name = file.trim_end_matches(".txt");
            let text = std::fs::read_to_string(dir.join(file)).expect("the case is read");
            parse_case(&text).and_then(|case| run_case(name, &case, root.path())).err().map(|e| format!("{name}:\n{e}"))
        })
        .collect();
    assert!(failures.is_empty(), "{} of {} cases fail:\n\n{}", failures.len(), names.len(), failures.join("\n\n"));
}
