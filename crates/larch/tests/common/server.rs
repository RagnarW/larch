//! Helpers for the black-box tests of `larch serve`: start it, send requests, wait for an answer.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A running `larch serve`, stopped on drop.
pub struct Server {
    pub child: Child,
    pub port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The binary, with the cache in `cache`, the list of servers in `cache-state`, and no git config of the user.
pub fn larch(cache: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_larch"));
    command
        .env("LARCH_CACHE", cache)
        .env("LARCH_STATE", cache.with_extension("state"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

/// Starts a `serve` command, reads the port from the address that it prints, and waits for the first build.
pub fn serve(mut command: Command) -> Server {
    let mut child = command.stdout(Stdio::piped()).spawn().expect("larch starts");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let port = loop {
        let line = lines.next().expect("larch prints the address").expect("a line");
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            break rest.split('/').next().and_then(|p| p.parse().ok()).expect("a port");
        }
    };
    // Keep reading, so that the server never waits on a full pipe.
    std::thread::spawn(move || lines.for_each(drop));
    let mut server = Server { child, port };
    // The server answers during its first build: wait until it is done, or the process ends (a failed build).
    until("the first build", || {
        if server.child.try_wait().expect("the process").is_some() {
            return Some(());
        }
        let (status, _, body) = request(port, "GET", "/api/status", "localhost", "");
        (status == 200 && serde_json::from_str::<Value>(&body).is_ok_and(|s| s.get("building").is_none())).then_some(())
    });
    server
}

/// Sends a request and returns the status, the headers (lower case) and the body.
pub fn request(port: u16, method: &str, path: &str, host: &str, body: &str) -> (u16, String, String) {
    request_with(port, method, path, &format!("Host: {host}\r\n"), body)
}

/// Sends a request with `headers` (each line ends with CR LF).
pub fn request_with(port: u16, method: &str, path: &str, headers: &str, body: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts");
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("the request is sent");
    // Read to the end, within 30 s: an answer that does not end (an event stream) fails the test.
    let end = Instant::now() + Duration::from_secs(30);
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        stream
            .set_read_timeout(Some(end.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))))
            .expect("a timeout");
        let n = stream.read(&mut chunk).expect("the answer ends within 30 s");
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        assert!(Instant::now() < end, "the answer did not end within 30 s");
    }
    let answer = String::from_utf8(bytes).expect("UTF-8");
    let (head, body) = answer.split_once("\r\n\r\n").expect("the answer has a head");
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("a status");
    (status, head.to_lowercase(), body.to_string())
}

/// GET `path` as JSON.
pub fn json(port: u16, path: &str) -> Value {
    let (status, _, body) = request(port, "GET", path, "localhost", "");
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

/// Calls `check` until it gives a value; fails after 30 s.
pub fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = check() {
            return v;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
