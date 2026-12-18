//! Proposal files on disk, and the `larch proposal` commands. The proposals of a working tree are in
//! `<working tree>/.larch/proposals/<name>/` (the format: `docs/proposals.md`):
//!
//! - `v001.json`, `v002.json`, ...: one file for each version. No command changes or deletes one: `save` writes the
//!   text of its input, `restore` copies the bytes of an old version.
//! - `index.json`: the number, date and note of each version, and the number of the agreed version.
//! - `notes.jsonl`: one note on a line: a reason why the code differs from an item, or the real name of an item.

use crate::clock;
use crate::git::Git;
use crate::repo_file;
use larch_core::changes::diff;
use larch_core::proposal::{self, Groups, Index, Item, Loaded, Note, VersionFile, pad};
use larch_core::timeline::Proposals;
use larch_core::{Analyser, Cache, Error};
use larch_java::JavaAnalyser;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The folder of the proposals, below the top of the working tree.
pub const DIR: &str = ".larch/proposals";

/// The folder of the proposals of the working tree at `repo`.
pub fn dir_of(repo: &Path) -> PathBuf {
    repo.join(DIR)
}

/// The files of one proposal.
struct Store {
    dir: PathBuf,
}

/// An error unless `name` can be the folder of a proposal, and only that folder: not empty, not first a `.` (so not
/// `.` or `..`), no `/`, `\` or control character, and not the name of the lock file of another proposal.
fn check_name(name: &str) -> Result<(), Error> {
    let bad = name.is_empty()
        || name.starts_with('.')
        || name.ends_with(".lock")
        || name.chars().any(|c| c == '/' || c == '\\' || c.is_control());
    if bad {
        return Err(format!(
            "not a proposal name: {name:?} (it names one folder: no '/' or '\\', not first a '.', not last '.lock')"
        )
        .into());
    }
    Ok(())
}

/// An error when the way to the proposals folder `dir` goes through a symbolic link in the working tree `repo`, such
/// as `.larch` or `.larch/proposals` (see [`repo_file::check_folder`]): a proposal from a pull request could then read
/// or write outside the repository.
fn check_dir(repo: &Path, dir: &Path) -> Result<(), Error> {
    repo_file::check_folder(repo, dir)
}

impl Store {
    /// The proposal `name` of the working tree at `repo`, after the checks of the name and the folders.
    fn of(repo: &Path, name: &str) -> Result<Store, Error> {
        check_name(name)?;
        let dir = dir_of(repo);
        check_dir(repo, &dir)?;
        let store = Store { dir: dir.join(name) };
        repo_file::no_link(&store.dir)?;
        Ok(store)
    }

    fn index(&self) -> Result<Index, Error> {
        let file = self.dir.join("index.json");
        if !repo_file::exists(&file) {
            return Ok(Index::default());
        }
        Ok(serde_json::from_str(&repo_file::read_text(&file)?)?)
    }

    /// Writes `index.json` through a file of its own and a rename, so that a reader never sees half of it.
    fn write_index(&self, index: &Index) -> Result<(), Error> {
        std::fs::create_dir_all(&self.dir)?;
        write_whole(&self.dir.join("index.json"), serde_json::to_string_pretty(index)?.as_bytes())
    }

    /// Waits for the other commands on this proposal, then holds it until the lock is dropped. The lock is the file
    /// `<proposals>/<name>.lock`, next to the folder, so that it is no file of the proposal.
    fn lock(&self) -> Result<Lock, Error> {
        let parent = self.dir.parent().ok_or("a proposal folder has a parent")?;
        std::fs::create_dir_all(parent)?;
        let name = self.dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let path = parent.join(format!("{name}.lock"));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Lock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && std::time::Instant::now() < end => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(format!(
                        "another command changes the proposal: {} exists. When no command runs, delete it.",
                        path.display()
                    )
                    .into());
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn version_file(&self, number: usize) -> PathBuf {
        self.dir.join(format!("v{}.json", pad(number)))
    }

    /// Version `number`, read and checked. An error when the index has no such version, or the file is not a good
    /// version (someone changed it by hand).
    fn version(&self, index: &Index, number: usize) -> Result<VersionFile, Error> {
        if number < 1 || number > index.versions.len() {
            return Err(format!("there is no version v{}", pad(number)).into());
        }
        let version: VersionFile = parse(&repo_file::read_text(&self.version_file(number))?)?;
        proposal::validate(&version).map_err(|e| format!("v{}: {e}", pad(number)))?;
        Ok(version)
    }

    /// Writes `content` as the next version, with its note. Gives the new number. The caller holds the lock. A version
    /// file that the index does not name (a command that stopped half way) is not a version: the new one replaces it.
    fn append(&self, content: &[u8], note: &str) -> Result<usize, Error> {
        let mut index = self.index()?;
        let number = index.versions.len() + 1;
        std::fs::create_dir_all(&self.dir)?;
        write_whole(&self.version_file(number), content)?;
        index.versions.push(proposal::Entry { number, date: Some(clock::now()), note: Some(note.to_string()) });
        self.write_index(&index)?;
        Ok(number)
    }

    /// Adds a note for an item of the version that counts.
    fn log(&self, item: &str, kind: &str, text: &str, fqn: Option<&str>) -> Result<(), Error> {
        let index = self.index()?;
        let number = index.counted();
        let version = self.version(&index, number)?;
        if !version.items.iter().flatten().any(|i| i.id.as_deref() == Some(item)) {
            return Err(format!("item {item} is not in version v{}", pad(number)).into());
        }
        let note = Note {
            date: Some(clock::now()),
            item: Some(item.to_string()),
            kind: Some(kind.to_string()),
            text: Some(text.to_string()),
            fqn: fqn.map(String::from),
        };
        repo_file::append_line(&self.dir.join("notes.jsonl"), &serde_json::to_string(&note)?)
    }

    /// The index, every version and the notes.
    fn load(&self) -> Result<Loaded, Error> {
        let index = self.index()?;
        let notes_file = self.dir.join("notes.jsonl");
        let mut notes = Vec::new();
        if repo_file::exists(&notes_file) {
            for line in repo_file::read_text(&notes_file)?.lines().filter(|l| !l.trim().is_empty()) {
                notes.push(serde_json::from_str(line)?);
            }
        }
        let mut files = Vec::new();
        for n in 1..=index.versions.len() {
            files.push(self.version(&index, n)?);
        }
        let name = self.dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        Ok(Loaded::new(&name, &index, files, notes)?)
    }
}

/// The lock of one proposal: the file goes when the lock is dropped.
struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Writes a file through a new file of its own in the same folder and a rename. The rename replaces a link at `path`,
/// and does not write through it.
fn write_whole(path: &Path, content: &[u8]) -> Result<(), Error> {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let temp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    // A temp file that a command left (it stopped half way) is ours to replace; a link with its name is not followed.
    if std::fs::symlink_metadata(&temp).is_ok_and(|m| m.is_file()) {
        std::fs::remove_file(&temp)?;
    }
    repo_file::create_new(&temp, content)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

/// A JSON object of type `T`.
fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    match serde_json::from_str::<serde_json::Value>(text)? {
        serde_json::Value::Object(_) => Ok(serde_json::from_str(text)?),
        _ => Err("not a JSON object".into()),
    }
}

/// All proposals in `dir`, in name order, with the warnings for those that cannot be read. `branch_exists` comes
/// from `git`.
pub fn load_all(dir: &Path, git: &Git) -> (Vec<Loaded>, Vec<String>) {
    let (mut all, mut warnings) = (Vec::new(), Vec::new());
    if let Err(e) = check_dir(git.repo(), dir) {
        warnings.push(format!("The proposals cannot be read: {e}"));
        return (all, warnings);
    }
    let Ok(list) = std::fs::read_dir(dir) else { return (all, warnings) };
    // The type of an entry does not follow a link: a link to a folder is not a proposal.
    let mut dirs: Vec<PathBuf> =
        list.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        match (Store { dir: d.clone() }).load() {
            Ok(mut p) => {
                p.branch_exists = p.version.branch.as_deref().is_some_and(|b| git.branch_exists(b));
                all.push(p);
            }
            Err(e) => warnings.push(format!(
                "The proposal {} cannot be read: {e}",
                d.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            )),
        }
    }
    (all, warnings)
}

/// The proposals of `dir` for a timeline. `top_pr`: with a folder that the user names, a proposal also binds to the
/// head branch of the top pull request.
pub fn read(dir: &Path, git: &Git, top_pr: bool) -> Proposals {
    let (all, warnings) = load_all(dir, git);
    Proposals { all, warnings, checked_out: git.branch(), top_pr }
}

/// One proposal by its folder name, or none when `dir` has no such folder (a name with `/` or `..` is never one).
pub fn folder(repo: &Path, dir: &Path, name: &str) -> Option<PathBuf> {
    check_dir(repo, dir).ok()?;
    let list = std::fs::read_dir(dir).ok()?;
    list.filter_map(|e| e.ok())
        .find(|e| e.file_name() == name && e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
}

/// One proposal by its folder name, read. None when there is no such proposal, or it cannot be read (the timeline
/// warns about it).
pub fn load(dir: &Path, name: &str, git: &Git) -> Option<Loaded> {
    let mut p = (Store { dir: folder(git.repo(), dir, name)? }).load().ok()?;
    p.branch_exists = p.version.branch.as_deref().is_some_and(|b| git.branch_exists(b));
    Some(p)
}

/// The names, sizes and change times of all proposal files. It reads no file, so a tick can check it: a save, an
/// agree or a note changes it.
pub fn files_stamp(repo: &Path, dir: &Path) -> String {
    let mut lines = Vec::new();
    // A link as .larch or .larch/proposals is not read (the timeline warns): no walk below it at each tick.
    if check_dir(repo, dir).is_err() {
        return String::new();
    }
    let Ok(list) = std::fs::read_dir(dir) else { return String::new() };
    for d in list.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let Ok(files) = std::fs::read_dir(d.path()) else { continue };
        for f in files.filter_map(|e| e.ok()) {
            if let Some(meta) = f.metadata().ok().filter(|m| m.is_file()) {
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                lines.push(format!("{} {} {:?}", f.path().display(), meta.len(), modified));
            }
        }
    }
    lines.sort();
    lines.join("\n")
}

/// 16 hex digits over the names and the bytes of the files of one proposal: the ETag of its plan view. A new
/// version, an agree or a note changes it.
pub fn stamp(proposal_dir: &Path) -> Result<String, Error> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(proposal_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    files.sort();
    // FNV-1a, 64 bits.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for f in files {
        add(f.file_name().map_or_else(Default::default, |n| n.to_string_lossy().into_owned()).as_bytes());
        add(&[0]);
        add(&repo_file::read(&f)?);
    }
    Ok(format!("{hash:016x}"))
}

// ---------------------------------------------------------------- the commands

/// The options of `larch proposal`.
pub struct Args {
    pub file: Option<PathBuf>,
    pub note: Option<String>,
    pub item: Option<String>,
    pub fqn: Option<String>,
    pub at: Option<String>,
}

fn require<'a, T>(value: &'a Option<T>, name: &str) -> Result<&'a T, Error> {
    value.as_ref().ok_or_else(|| format!("missing --{name}").into())
}

/// `v002` or `2` → 2.
fn version_number(text: &str) -> Result<usize, Error> {
    text.strip_prefix('v').unwrap_or(text).parse().map_err(|_| format!("not a version: {text}").into())
}

/// Runs `larch proposal COMMAND REST...` for the proposal `name` of the working tree at `repo`. Prints the result, or
/// `proposal COMMAND: PROBLEM` and exit 1.
pub fn run(repo: &Path, name: &str, command: &str, rest: &[String], args: &Args, cache: &dyn Cache) -> ExitCode {
    let result = (|| -> Result<(), Error> {
        let store = Store::of(repo, name)?;
        // The commands that change files wait for each other: two at the same time could lose a version.
        let _lock = if command == "check" { None } else { Some(store.lock()?) };
        match command {
            "check" => check(repo, &store, args.at.as_deref(), cache),
            "save" => {
                let file = require(&args.file, "file")?;
                let note = require(&args.note, "note")?;
                let text = std::fs::read_to_string(file)?;
                proposal::validate(&parse(&text)?)?;
                println!("saved v{}", pad(store.append(text.as_bytes(), note)?));
                Ok(())
            }
            "agree" => {
                let mut index = store.index()?;
                let number = match rest.first() {
                    Some(v) => version_number(v)?,
                    None => index.versions.len(),
                };
                store.version(&index, number)?;
                index.agreed = Some(number);
                store.write_index(&index)?;
                println!("agreed v{}", pad(number));
                Ok(())
            }
            "restore" => {
                let Some(v) = rest.first() else { return Err("missing version".into()) };
                let number = version_number(v)?;
                let note = require(&args.note, "note")?;
                store.version(&store.index()?, number)?;
                let content = repo_file::read(&store.version_file(number))?;
                println!("saved v{}", pad(store.append(&content, note)?));
                Ok(())
            }
            "note" => store.log(require(&args.item, "item")?, "note", &rest.join(" "), None),
            "realized" => {
                let fqn = require(&args.fqn, "as")?;
                store.log(require(&args.item, "item")?, "realized-as", &format!("Realized as {fqn}"), Some(fqn))
            }
            _ => Err(format!("unknown proposal command: {command}").into()),
        }
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("proposal {command}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The agent guide and the format, as `larch proposal guide` prints them.
pub fn guide() -> String {
    format!("{}\n{}", include_str!("../../../docs/proposal-guide.md"), include_str!("../../../docs/proposals.md"))
}

/// `proposal check`: compares the version that counts with commit `at`, or with the working tree (with the changes
/// that are not committed and the new files). Prints the items that do not fit the base, then the three groups,
/// the changed types that no item names, and the other files that changed.
fn check(repo: &Path, store: &Store, at: Option<&str>, cache: &dyn Cache) -> Result<(), Error> {
    let p = store.load()?;
    let mut git = Git::new(repo);
    let base_name = p.version.base.clone().unwrap_or_default();
    let base = git
        .resolve(&base_name)?
        .ok_or_else(|| format!("the base {base_name} is not a commit of {}", repo.display()))?;
    let end = match at {
        None => git.work_tree_tree()?,
        Some(at) => git.resolve(at)?.ok_or_else(|| format!("no commit {at} in {}", repo.display()))?,
    };
    let analyser = JavaAnalyser::default();
    let start_files = git.files(&base)?;
    let start = analyser.analyse(&start_files, &mut git, cache)?;
    let end_files = git.files(&end)?;
    let now = analyser.analyse(&end_files, &mut git, cache)?;
    let items = p.items();
    let mut misfits = Vec::new();
    proposal::apply(&start, items, &mut BTreeMap::new(), &mut misfits);
    let changes = diff(&start, &now, &git.renames(&base, &end)?);
    let g = proposal::compare(items, &start, &now, &changes);
    let other: Vec<String> =
        git.changed_files(&base, &end, ".larch")?.into_iter().filter(|f| !f.ends_with(".java")).collect();
    print!("{}", report(&p, &base, at, &misfits, items, &g, &other));
    Ok(())
}

/// The text of `proposal check`.
fn report(
    p: &Loaded,
    base: &str,
    at: Option<&str>,
    misfits: &[String],
    items: &[Item],
    g: &Groups,
    other: &[String],
) -> String {
    let by_id: HashMap<&str, &Item> = items.iter().map(|i| (i.id.as_deref().unwrap_or(""), i)).collect();
    let describe = |id: &String| by_id.get(id.as_str()).map_or_else(|| id.clone(), |i| proposal::describe(i));
    let mut out = String::new();
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    line(format!(
        "proposal {} v{}: {} compared with {}",
        p.name,
        pad(p.counted),
        &base[..base.len().min(10)],
        at.unwrap_or("the working tree")
    ));
    for m in misfits {
        line(format!("warning: {m} at the base"));
    }
    line(format!("Done as planned ({}):", g.as_planned.len()));
    g.as_planned.iter().for_each(|id| line(format!("  {}", describe(id))));
    line(format!("Planned, not done ({}):", g.not_done.len()));
    g.not_done.iter().for_each(|id| line(format!("  {}", describe(id))));
    line(format!("Done, not planned ({}):", g.types.len() + g.edges.len()));
    for t in &g.types {
        let how = match g.type_links.get(t) {
            None => "(not connected to the plan)".to_string(),
            Some(l) => {
                let verb = match (l.out, l.past) {
                    (true, false) => "uses",
                    (true, true) => "used",
                    (false, false) => "used by",
                    (false, true) => "was used by",
                };
                format!("(follows from {}: {verb} {})", l.item, l.ty)
            }
        };
        line(format!("  type {t}  {how}"));
    }
    for e in &g.edges {
        let how = match g.edge_items.get(e) {
            Some(item) => format!("(follows from {item})"),
            None => "(not connected to the plan)".to_string(),
        };
        line(format!("  {} {} -> {} {}  {how}", e.op, e.from, e.to, e.kind));
    }
    // The changes that are not connected to the plan by name, the others as a count for each item.
    let loose: Vec<&String> = g.changed.iter().filter(|t| !g.type_links.contains_key(*t)).collect();
    let mut by_item: BTreeMap<&str, usize> = BTreeMap::new();
    for l in g.changed.iter().filter_map(|t| g.type_links.get(t)) {
        *by_item.entry(&l.item).or_default() += 1;
    }
    line(format!("Changed, not planned ({}): signature or body changes in types that no item names", g.changed.len()));
    loose.iter().for_each(|t| line(format!("  {t}  (not connected to the plan)")));
    if !by_item.is_empty() {
        let counts: Vec<String> = by_item.iter().map(|(i, n)| format!("{i} {n}")).collect();
        line(format!("  {} more follow from the plan: {}", g.changed.len() - loose.len(), counts.join(", ")));
    }
    // The map sees only Java. Config, docs and API files hold much of what a plan must say outside the code.
    line(format!("Other files changed ({}): not on the map; check that the plan covers them", other.len()));
    other.iter().take(40).for_each(|f| line(format!("  {f}")));
    if other.len() > 40 {
        line(format!("  ... {} more", other.len() - 40));
    }
    line("A planned edge that is not done can be a resolver miss: the resolver finds about 90 % of the edges.".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn the_stamps_see_a_change_of_time_and_of_content() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let proposal = dir.path().join("p");
        std::fs::create_dir(&proposal).expect("the folder");
        let file = proposal.join("index.json");
        std::fs::write(&file, "aaaa").expect("a file");
        let set_time = |secs: u64| {
            let f = std::fs::File::options().write(true).open(&file).expect("the file");
            f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).expect("a time");
        };
        set_time(1_000_000);
        let (files, etag) = (files_stamp(dir.path(), dir.path()), stamp(&proposal).expect("a stamp"));
        set_time(2_000_000);
        assert_ne!(files_stamp(dir.path(), dir.path()), files, "the same size, another time");
        std::fs::write(&file, "bbbb").expect("a file");
        assert_ne!(stamp(&proposal).expect("a stamp"), etag, "the same name and size, other bytes");
    }

    #[cfg(unix)]
    #[test]
    fn the_stamp_does_not_walk_below_a_linked_proposals_folder() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let elsewhere = dir.path().join("home");
        std::fs::create_dir_all(elsewhere.join("plan")).expect("a folder");
        std::fs::write(elsewhere.join("plan/index.json"), "{}").expect("a file");
        let larch = dir.path().join("repo/.larch");
        std::fs::create_dir_all(&larch).expect("a folder");
        std::os::unix::fs::symlink(&elsewhere, larch.join("proposals")).expect("a link");
        assert_eq!(files_stamp(&dir.path().join("repo"), &larch.join("proposals")), "");
    }
}
