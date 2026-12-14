//! Helpers for the unit tests: git in a folder, and Java files.

use std::path::Path;
use std::process::Command;

/// Runs git in `dir` with a fixed identity, and gives its output without the end of line.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Writes the class `p.{name}` with `body` in the module `m`.
pub fn java(dir: &Path, name: &str, body: &str) {
    let path = dir.join(format!("m/src/main/java/p/{name}.java"));
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder is made");
    std::fs::write(path, format!("package p;\npublic class {name} {{ {body} }}\n")).expect("the file is written");
}
