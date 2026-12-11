//! Black-box tests of `larch serve --timeline`: the binary on a free port, and plain HTTP over a socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// A running `larch serve`, stopped on drop.
struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn timeline_file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/timeline/shop.timeline.json")
}

/// Starts the binary with port 0 and reads the port from the address that it prints.
fn start(timeline: &Path) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_larch"))
        .args(["serve", "--timeline"])
        .arg(timeline)
        .args(["--port", "0", "--no-open"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("larch starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout is piped")).read_line(&mut line).expect("larch prints a line");
    let port = line
        .split("http://127.0.0.1:")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no address in {line:?}"));
    Server { child, port }
}

/// Sends a GET as written and returns the status, the headers (lower case) and the body.
fn get(server: &Server, path: &str) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", server.port)).expect("the server accepts");
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").expect("the request is sent");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("the answer is read");
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").expect("the answer has a head");
    let head = String::from_utf8_lossy(&answer[..end]).to_lowercase();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("a status");
    (status, head, answer[end + 4..].to_vec())
}

#[test]
fn serves_the_timeline_and_the_page() {
    let server = start(&timeline_file());
    let (status, head, body) = get(&server, "/api/timeline");
    assert_eq!(status, 200);
    assert!(head.contains("content-type: application/json"), "{head}");
    assert_eq!(body, std::fs::read(timeline_file()).expect("the file reads"));

    // The UI is embedded when ui/dist exists at build time.
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui/dist/index.html").exists();
    let (status, head, body) = get(&server, "/");
    if built {
        assert_eq!(status, 200);
        assert!(head.contains("cache-control: no-cache"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("<svg id=\"canvas\""));
    } else {
        assert_eq!(status, 404);
    }
    assert_eq!(get(&server, "/api/status").0, 404);
    assert_eq!(get(&server, "/assets/../../Cargo.toml").0, 400);
}

#[test]
fn a_file_that_is_not_a_timeline_is_an_error() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "{ not json").expect("the file is written");
    for (file, message) in [(bad, "is not a timeline file"), (dir.path().join("none.json"), "cannot read")] {
        let out = Command::new(env!("CARGO_BIN_EXE_larch"))
            .args(["serve", "--timeline"])
            .arg(&file)
            .arg("--no-open")
            .output()
            .expect("larch runs");
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(message), "{err}");
    }
}
