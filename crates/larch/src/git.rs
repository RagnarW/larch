//! Read-only access to a git repository through the `git` command.

use larch_core::{BlobSource, Error, SourceFile};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Git {
    repo: PathBuf,
}

impl Git {
    pub fn new(repo: &Path) -> Self {
        Self { repo: repo.to_path_buf() }
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command.arg("-C").arg(&self.repo);
        command
    }

    /// The full SHA of a commit, or `None` when `rev` is not a commit.
    pub fn resolve(&self, rev: &str) -> Result<Option<String>, Error> {
        let output =
            self.command().args(["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).output()?;
        Ok(output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    /// The URL of the remote `origin`.
    pub fn origin_url(&self) -> Result<String, Error> {
        Ok(self.run(&["remote", "get-url", "origin"])?.trim().to_string())
    }

    /// The default branch of `origin`: from `refs/remotes/origin/HEAD`, which `git clone` sets, else from `origin`
    /// itself (a clone of an empty repository, or a remote added by hand). `None` when neither knows it.
    pub fn default_branch(&self) -> Option<String> {
        let local = self.command().args(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).output().ok()?;
        let local = String::from_utf8_lossy(&local.stdout);
        if let Some(name) = local.trim().strip_prefix("refs/remotes/origin/").filter(|n| !n.is_empty()) {
            return Some(name.to_string());
        }
        let remote = self.run(&["ls-remote", "--symref", "origin", "HEAD"]).ok()?;
        remote.lines().find_map(|line| {
            let target = line.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD")?;
            (!target.is_empty()).then(|| target.to_string())
        })
    }

    /// Fetches branches from `origin`. Branch names come from GitHub: each one goes after `--` and as
    /// `refs/heads/<name>`, so git never reads a name as an option or a refspec with a `+` or a `:`.
    pub fn fetch(&self, branches: &[&str]) -> Result<(), Error> {
        let refs: Vec<String> = branches.iter().map(|b| format!("refs/heads/{b}")).collect();
        let mut args = vec!["fetch", "-q", "origin", "--"];
        args.extend(refs.iter().map(String::as_str));
        self.run(&args).map(|_| ())
    }

    /// Runs git and gives its output, or an error with its message.
    fn run(&self, args: &[&str]) -> Result<String, Error> {
        let output = self.command().args(args).output()?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git {} failed: {}", args.join(" "), message.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub fn merge_base(&self, a: &str, b: &str) -> Result<String, Error> {
        Ok(self.run(&["merge-base", a, b])?.trim().to_string())
    }

    /// Exit 0: an ancestor; exit 1: not one; else an error, for example an unknown commit.
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        let output = self.command().args(["merge-base", "--is-ancestor", ancestor, descendant]).output()?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => {
                Err(format!("git merge-base --is-ancestor failed: {}", String::from_utf8_lossy(&output.stderr).trim())
                    .into())
            }
        }
    }

    /// The commits on the first-parent chain from `from` (not included) to `to` (included), oldest first.
    pub fn first_parent_chain(&self, from: &str, to: &str) -> Result<Vec<String>, Error> {
        let out = self.run(&["rev-list", "--first-parent", "--reverse", &format!("{from}..{to}")])?;
        Ok(out.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
    }

    pub fn parents(&self, commit: &str) -> Result<Vec<String>, Error> {
        let out = self.run(&["rev-list", "--parents", "-n", "1", commit])?;
        Ok(out.split_whitespace().skip(1).map(str::to_string).collect())
    }

    /// The subject and the body of a commit message, each without white space at the ends.
    pub fn message(&self, commit: &str) -> Result<(String, String), Error> {
        let out = self.run(&["log", "-1", "--format=%s%x00%b", commit])?;
        let (subject, body) = out.split_once('\0').unwrap_or((&out, ""));
        Ok((subject.trim().to_string(), body.trim().to_string()))
    }

    /// All files of a commit.
    pub fn files(&self, commit: &str) -> Result<Vec<SourceFile>, Error> {
        let output = self.command().args(["ls-tree", "-r", "-z", "--full-tree", commit]).output()?;
        if !output.status.success() {
            return Err(format!("git ls-tree failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
        }
        let mut files = Vec::new();
        for entry in output.stdout.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let entry = String::from_utf8_lossy(entry);
            let Some((meta, path)) = entry.split_once('\t') else { continue };
            let mut fields = meta.split(' ');
            if let (Some(_mode), Some("blob"), Some(blob)) = (fields.next(), fields.next(), fields.next()) {
                files.push(SourceFile { path: path.to_string(), blob: blob.to_string() });
            }
        }
        Ok(files)
    }

    /// The Java files that git sees as renamed between two commits (`git diff -M`): old path → new path.
    pub fn renames(&self, from: &str, to: &str) -> Result<BTreeMap<String, String>, Error> {
        let output = self
            .command()
            .args(["diff", "-M", "--name-status", "--diff-filter=R", "-z", from, to, "--", "*.java"])
            .output()?;
        if !output.status.success() {
            return Err(format!("git diff failed: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
        }
        // "R<score>" NUL old NUL new NUL, for each rename.
        let fields: Vec<String> = output
            .stdout
            .split(|&b| b == 0)
            .filter(|f| !f.is_empty())
            .map(|f| String::from_utf8_lossy(f).into_owned())
            .collect();
        Ok(fields
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|[s, _, _]| s.starts_with('R'))
            .map(|[_, old, new]| (old.clone(), new.clone()))
            .collect())
    }
}

impl BlobSource for Git {
    /// Reads the blobs through one `git cat-file --batch` process. A thread writes the IDs while this one reads the
    /// content, so neither side waits on a full pipe.
    fn read_blobs(&mut self, ids: &[&str]) -> Result<HashMap<String, Vec<u8>>, Error> {
        let mut child = self
            .command()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let request: Vec<u8> = ids.iter().flat_map(|id| format!("{id}\n").into_bytes()).collect();
        let writer = std::thread::spawn(move || stdin.write_all(&request));
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut blobs = HashMap::with_capacity(ids.len());
        let mut header = String::new();
        for _ in ids {
            header.clear();
            if stdout.read_line(&mut header)? == 0 {
                break;
            }
            // "<id> blob <size>", or "<id> missing"
            let fields: Vec<&str> = header.split_whitespace().collect();
            let [id, "blob", size] = fields[..] else { continue };
            let mut content = vec![0; size.parse()?];
            stdout.read_exact(&mut content)?;
            let mut newline = [0; 1];
            stdout.read_exact(&mut newline)?;
            blobs.insert(id.to_string(), content);
        }
        writer.join().expect("the writer thread does not panic")?;
        child.wait()?;
        Ok(blobs)
    }
}
