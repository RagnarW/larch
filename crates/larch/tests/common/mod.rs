//! Helpers for the black-box tests: the path rule of the cases, git with a fixed identity, and the case files.
// Each test file compiles this module on its own and uses only some of the helpers.
#![allow(dead_code)]

pub mod server;

use std::path::{Path, PathBuf};
use std::process::Command;

/// A path without a `src/` folder goes in module `m` as main code.
pub fn case_path(path: &str) -> String {
    if path.starts_with("src/") || path.contains("/src/") {
        path.to_string()
    } else {
        format!("m/src/main/java/{path}")
    }
}

/// Runs git in `dir` with no user config and a fixed author, committer and date.
pub fn git(dir: &Path, args: &[&str]) {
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

/// Writes a file and its folders.
pub fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().expect("a file has a folder")).expect("the folder is made");
    std::fs::write(&file, text).expect("the file is written");
}

/// The `.txt` cases in a folder of the repository, sorted, with their folder.
pub fn cases(folder: &str) -> (PathBuf, Vec<String>) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(folder);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("the case folder exists")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".txt"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "{folder} has cases");
    (dir, names)
}
