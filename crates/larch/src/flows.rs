//! Flow files on disk, and `larch flow check`. The flows of a working tree are in `<working tree>/.larch/flows/`, one
//! JSON file for each flow (the format: `docs/flows.md`).

use crate::git::Git;
use larch_core::flow::{Flow, FlowFiles, Window};
use larch_core::{Analyser, Cache, Error};
use larch_java::JavaAnalyser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The folder of the flow files, below the top of the working tree.
pub const DIR: &str = ".larch/flows";

/// The folder of the flows of the working tree at `repo`.
pub fn dir_of(repo: &Path) -> PathBuf {
    repo.join(DIR)
}

/// The JSON files in `dir`, in file name order, each read as a flow. No folder gives no files. `repo`: the working
/// tree, in which the way to `dir` must not go through a link (see [`crate::repo_file::check_folder`]).
pub fn read(repo: &Path, dir: &Path) -> Vec<(String, Result<Flow, String>)> {
    if let Err(e) = crate::repo_file::check_folder(repo, dir) {
        return vec![(DIR.to_string(), Err(e.to_string()))];
    }
    let Ok(list) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> =
        list.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            // A flow from the repository: a link, a FIFO or a very large file is an error of that flow.
            let flow = crate::repo_file::read_text(&path).and_then(|text| Ok(serde_json::from_str(&text)?));
            (name, flow.map_err(|e| e.to_string()))
        })
        .collect()
}

/// The flow files of `dir` in the working tree `repo`, with the history window `window` (None: the default window).
pub fn files(repo: &Path, dir: &Path, window: Option<Window>) -> FlowFiles {
    FlowFiles { files: read(repo, dir), window }
}

/// A flow file, read as a file from the repository: a regular file of at most 4 MiB, not a link. A FIFO or a link that
/// a pull request adds to `.larch/flows` is an error, also when the user names it.
fn load(path: &Path) -> Result<Flow, Error> {
    Ok(serde_json::from_str(&crate::repo_file::read_text(path)?)?)
}

/// `larch flow check`: prints the counts, or each problem on a line of its own. Exit 0 when there is no problem.
pub fn check(repo: &Path, file: &Path, at: &str, cache: &dyn Cache) -> Result<ExitCode, Error> {
    let flow = load(file).map_err(|e| format!("cannot read the flow file {}: {e}", file.display()))?;
    let mut git = Git::new(repo);
    let Some(commit) = git.resolve(at)? else {
        eprintln!("flow check: no commit {at} in {}", repo.display());
        return Ok(ExitCode::FAILURE);
    };
    let files = git.files(&commit)?;
    let snapshot = JavaAnalyser::default().analyse(&files, &mut git, cache)?;
    let mut problems = flow.problems(&|fqn| snapshot.types.contains_key(fqn));
    let checked = flow.checked_at.as_deref().unwrap_or("");
    if checked.is_empty() || !git.has_commit(checked) {
        problems.push(format!("checkedAt: no commit '{checked}' in {}", repo.display()));
    }
    if !problems.is_empty() {
        let name = file.file_name().map_or_else(|| file.display().to_string(), |n| n.to_string_lossy().into_owned());
        for p in &problems {
            eprintln!("{name}: {p}");
        }
        return Ok(ExitCode::FAILURE);
    }
    println!(
        "{}: {} steps, {} lanes, {} anchors resolve at {at}",
        flow.id,
        flow.steps.len(),
        flow.lanes.len(),
        flow.anchor_count()
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_json_files_come_in_file_name_order() {
        let dir = tempfile::tempdir().expect("a temp folder");
        for name in ["b.json", "a.json", "notes.txt"] {
            std::fs::write(dir.path().join(name), r#"{"id": "x"}"#).expect("a file");
        }
        std::fs::write(dir.path().join("c.json"), "{").expect("a file");
        let files = read(dir.path(), dir.path());
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a.json", "b.json", "c.json"]);
        assert!(files[0].1.is_ok() && files[2].1.is_err());
        assert!(read(dir.path(), &dir.path().join("none")).is_empty());
    }
}
