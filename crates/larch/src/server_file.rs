//! The one live server of a working tree: `<git-dir>/larch/server.json` holds its port and process ID. `serve` writes
//! it when it listens and removes it when it stops. A second `serve` on the same working tree finds the running server
//! here and only opens its page. `snapshot` (and a hook that runs it) finds the port here.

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
}

impl Entry {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

#[derive(Clone, Debug)]
pub struct ServerFile {
    file: PathBuf,
}

impl ServerFile {
    pub fn of(git: &Git) -> Result<ServerFile, Error> {
        Ok(ServerFile { file: git.git_dir()?.join("larch").join("server.json") })
    }

    /// The running server, if there is one. A file left by a server that stopped counts as none.
    pub fn running(&self) -> Option<Entry> {
        let entry: Entry = serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()?;
        (alive(entry.pid) && answers(entry.port)).then_some(entry)
    }

    /// Records this process as the server on `port`.
    pub fn write(&self, port: u16, repo: &Path) -> Result<(), Error> {
        let dir = self.file.parent().expect("the file is in a folder");
        std::fs::create_dir_all(dir)?;
        let entry =
            Entry { port, pid: std::process::id(), repo: repo.display().to_string(), started: crate::clock::now() };
        let temp = dir.join(format!("server.json.tmp-{}", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec(&entry)?)?;
        std::fs::rename(&temp, &self.file)?;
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
    }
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
        let file = ServerFile { file: root.path().join("larch/server.json") };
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

        let dead = Entry { port, pid: u32::MAX - 1, repo: "x".into(), started: "y".into() };
        std::fs::write(&file.file, serde_json::to_vec(&dead).expect("JSON")).expect("written");
        assert_eq!(file.running(), None, "the process is gone");
        file.remove();
        assert!(file.file.exists(), "a file of another process stays");
        file.write(port, root.path()).expect("written");
        file.remove();
        assert!(!file.file.exists(), "the file of this process goes");
    }
}
