//! The one live server of a working tree: `<git-dir>/larch/server.json` holds its port and process ID. `serve` writes
//! it when it listens and removes it when it stops. A second `serve` on the same working tree finds the running server
//! here and only opens its page. `snapshot` (and a hook that runs it) finds the port here.
//!
//! A server that names its source ([`ServerFile::listed`]) is also in the list of the user's servers,
//! `~/.local/state/larch/servers/{pid}.json` (`LARCH_STATE`, or `$XDG_STATE_HOME/larch`): `larch ls` reads it.

use crate::git::Git;
use larch_core::Error;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub port: u16,
    pub pid: u32,
    pub repo: String,
    pub started: String,
    /// What the server shows, as the user named it: a link, or the working tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl Entry {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Its process lives and its port answers.
    pub fn answers(&self) -> bool {
        alive(self.pid) && answers(self.port)
    }
}

#[derive(Clone, Debug)]
pub struct ServerFile {
    file: PathBuf,
    /// The source, when the server is in the list of the user's servers.
    source: Option<String>,
}

impl ServerFile {
    pub fn of(git: &Git) -> Result<ServerFile, Error> {
        Ok(ServerFile { file: git.git_dir()?.join("larch").join("server.json"), source: None })
    }

    /// The same file, and an entry with `source` in the list of the user's servers while the server runs.
    pub fn listed(self, source: String) -> ServerFile {
        ServerFile { source: Some(source), ..self }
    }

    /// The running server, if there is one. A file left by a server that stopped counts as none.
    pub fn running(&self) -> Option<Entry> {
        let entry: Entry = serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()?;
        entry.answers().then_some(entry)
    }

    /// Records this process as the server on `port`.
    pub fn write(&self, port: u16, repo: &Path) -> Result<(), Error> {
        let dir = self.file.parent().expect("the file is in a folder");
        std::fs::create_dir_all(dir)?;
        let entry = Entry {
            port,
            pid: std::process::id(),
            repo: repo.display().to_string(),
            started: crate::clock::now(),
            source: self.source.clone(),
        };
        let temp = dir.join(format!("server.json.tmp-{}", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec(&entry)?)?;
        std::fs::rename(&temp, &self.file)?;
        if self.source.is_some()
            && let Some(list) = list_dir()
        {
            let file = list.join(format!("{}.json", std::process::id()));
            if let Err(e) = write_private(&list, &file, &serde_json::to_vec(&entry)?) {
                eprintln!("larch: cannot add this server to {}: {e}", list.display());
            }
        }
        Ok(())
    }

    /// Removes the file when it names this process. Another server may have taken it.
    pub fn remove(&self) {
        let ours = std::fs::read(&self.file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Entry>(&b).ok())
            .is_some_and(|e| e.pid == std::process::id());
        if ours {
            let _ = std::fs::remove_file(&self.file);
        }
        if self.source.is_some()
            && let Some(list) = list_dir()
        {
            let _ = std::fs::remove_file(list.join(format!("{}.json", std::process::id())));
        }
    }
}

/// The folder of the list of the user's servers. None when there is no home folder. A relative or empty folder in a
/// variable does not count (as the XDG rules say): the list would depend on the current folder.
fn list_dir() -> Option<PathBuf> {
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let state = match (absolute("LARCH_STATE"), absolute("XDG_STATE_HOME")) {
        (Some(dir), _) => dir,
        (None, Some(dir)) => dir.join("larch"),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".local/state/larch"),
    };
    Some(state.join("servers"))
}

/// Writes a file of mode 0600 in the folder `dir` of mode 0700, through a file of its own and a rename.
fn write_private(dir: &Path, file: &Path, bytes: &[u8]) -> Result<(), Error> {
    private_dir(dir)?;
    let temp = dir.join(format!(".tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temp)?.write_all(bytes)?;
    std::fs::rename(&temp, file)?;
    Ok(())
}

/// Makes the folder `dir` with mode 0700 when it is not there. A symbolic link there is an error.
fn private_dir(dir: &Path) -> Result<(), Error> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Err(format!("{} is a symbolic link", dir.display()).into());
    }
    // Another user could make the folder first, in a shared place, and put entries in it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no side effects.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(format!("{} is not a private folder of this user (mode 0700)", dir.display()).into());
        }
    }
    Ok(())
}

/// A new file (mode 0600) for the output of a server that `larch open` starts: `logs/` of the state folder, named by
/// the end of the source, the time and this process, so two opens never share one.
pub fn log_file(source: &str) -> Result<(PathBuf, std::fs::File), Error> {
    let list = list_dir().ok_or("there is no home folder for the logs")?;
    let dir = list.parent().expect("the list is in the state folder").join("logs");
    private_dir(&dir)?;
    let name: String = source.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>();
    let name = name.trim_matches('-');
    let name = name[name.len().saturating_sub(60)..].trim_start_matches('-');
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let path = dir.join(format!("{name}-{time}-{}.log", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&path)?;
    Ok((path, file))
}

/// The servers of the user that run, from the list; the entries of the ones that stopped are removed.
pub fn list() -> Vec<Entry> {
    let Some(dir) = list_dir() else { return Vec::new() };
    let Ok(files) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut running = Vec::new();
    for path in files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|x| x == "json")) {
        let entry = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Entry>(&b).ok());
        match entry {
            Some(entry) if alive(entry.pid) && answers(entry.port) => running.push(entry),
            _ => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    running.sort_by(|a, b| a.started.cmp(&b.started));
    running
}

/// Asks the process with this ID to stop (SIGTERM). A server removes its server file when it stops.
pub fn terminate(pid: u32) -> Result<(), Error> {
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid).map_err(|_| format!("not a process ID: {pid}"))?;
        // SAFETY: kill with a process ID and a signal number has no memory effects.
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            return Err(format!("cannot stop process {pid}: {}", std::io::Error::last_os_error()).into());
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Err(format!("cannot stop process {pid} here").into())
    }
}

/// True when a process with this ID runs.
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY: signal 0 sends nothing; kill only checks that the process exists.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return true;
        }
        // The process exists, but belongs to another user.
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

fn address(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// True when something listens on the port.
fn answers(port: u16) -> bool {
    TcpStream::connect_timeout(&address(port), Duration::from_millis(500)).is_ok()
}

/// Sends a POST with no body to a server on this machine. Gives the status code and the body of the answer.
pub fn post(port: u16, path: &str) -> Result<(u16, String), Error> {
    request(port, "POST", path)
}

/// Sends a GET to the server on `port`, and returns the status code and the body.
pub fn get(port: u16, path: &str) -> Result<(u16, String), Error> {
    request(port, "GET", path)
}

fn request(port: u16, method: &str, path: &str) -> Result<(u16, String), Error> {
    let mut stream = TcpStream::connect_timeout(&address(port), Duration::from_secs(5))?;
    // A snapshot of a large working tree can take a while.
    stream.set_read_timeout(Some(Duration::from_secs(300)))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    let mut answer = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        answer.extend_from_slice(&buffer[..n]);
        if let Some((status, body)) = complete(&answer) {
            return Ok((status, body));
        }
    }
    complete(&answer).ok_or_else(|| format!("no complete answer from port {port}").into())
}

/// The status code and the body of an HTTP answer, when all of it is there (by its Content-Length).
fn complete(answer: &[u8]) -> Option<(u16, String)> {
    let text = String::from_utf8_lossy(answer);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let length = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("content-length")))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok());
    match length {
        Some(n) if body.len() < n => None,
        Some(n) => Some((status, body[..n].to_string())),
        None => Some((status, body.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_complete_when_its_body_has_the_sent_length() {
        assert_eq!(complete(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nab"), None);
        assert_eq!(complete(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nabcd"), Some((200, "abcd".into())));
        assert_eq!(complete(b"HTTP/1.1 500 X\r\n\r\nboom"), Some((500, "boom".into())));
        assert_eq!(complete(b"HTTP/1.1 200 OK\r\n"), None);
    }

    #[test]
    fn a_file_of_a_process_that_stopped_is_no_server() {
        let root = tempfile::tempdir().expect("a temp folder");
        let file = ServerFile { file: root.path().join("larch/server.json"), source: None };
        assert_eq!(file.running(), None, "no file");
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
        let port = listener.local_addr().expect("an address").port();
        file.write(port, root.path()).expect("written");
        assert_eq!(file.running().map(|e| (e.port, e.pid)), Some((port, std::process::id())));
        drop(listener);
        // A git process that another test starts at this moment can hold the socket for a short time: on macOS a new
        // socket is marked close-on-exec only after it is made.
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while file.running().is_some() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(file.running(), None, "nothing listens on the port");

        let dead = Entry { port, pid: u32::MAX - 1, repo: "x".into(), started: "y".into(), source: None };
        std::fs::write(&file.file, serde_json::to_vec(&dead).expect("JSON")).expect("written");
        assert_eq!(file.running(), None, "the process is gone");
        file.remove();
        assert!(file.file.exists(), "a file of another process stays");
        file.write(port, root.path()).expect("written");
        file.remove();
        assert!(!file.file.exists(), "the file of this process goes");
    }
}
