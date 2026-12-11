//! Black-box tests of `larch serve --timeline`: the binary on a free port, and plain HTTP over a socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
    let file = std::fs::read(timeline_file()).expect("the file reads");
    assert!(head.contains(&format!("content-length: {}", file.len())), "the length, not chunks: {head}");
    assert_eq!(body, file);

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

/// An address of this machine, outside loopback, that a server on all addresses can be reached at from here. The
/// candidates are the source addresses of routes to a test address and to the private ranges (UDP connect sends
/// nothing). A listener of the test on all addresses proves that an address can be reached; a VPN or a firewall can
/// stop that. None when no candidate can be reached.
fn reachable_outside_address() -> Option<IpAddr> {
    let control = TcpListener::bind("0.0.0.0:0").ok()?;
    let port = control.local_addr().ok()?.port();
    ["192.0.2.1:9", "10.255.255.254:9", "172.31.255.254:9", "192.168.255.254:9"]
        .iter()
        .filter_map(|target| {
            let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect(target).ok()?;
            Some(socket.local_addr().ok()?.ip())
        })
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .find(|ip| TcpStream::connect_timeout(&SocketAddr::new(*ip, port), Duration::from_secs(1)).is_ok())
}

#[test]
fn listens_on_loopback_only() {
    let Some(ip) = reachable_outside_address() else {
        eprintln!("skipped: no address outside loopback can be reached here");
        return;
    };
    let server = start(&timeline_file());
    let outside = TcpStream::connect_timeout(&SocketAddr::new(ip, server.port), Duration::from_secs(1));
    assert!(outside.is_err(), "the server answers on {ip}");
    assert_eq!(get(&server, "/api/timeline").0, 200);
}

#[test]
fn a_file_that_is_not_a_timeline_is_an_error() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "{ not json").expect("the file is written");
    let array = dir.path().join("array.json");
    std::fs::write(&array, "[1, 2]").expect("the file is written");
    let cases = [
        (bad, "is not a timeline file"),
        (array, "is not a timeline file"),
        (dir.path().join("none.json"), "cannot read"),
    ];
    for (file, message) in cases {
        // A server that starts runs until it is stopped: wait 10 s at most.
        let mut child = Command::new(env!("CARGO_BIN_EXE_larch"))
            .args(["serve", "--timeline"])
            .arg(&file)
            .args(["--port", "0", "--no-open"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("larch starts");
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("the process can be checked") {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("larch serve started with {}", file.display());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(!status.success());
        let mut err = String::new();
        child.stderr.take().expect("stderr is piped").read_to_string(&mut err).expect("stderr reads");
        assert!(err.contains(message), "{err}");
    }
}
