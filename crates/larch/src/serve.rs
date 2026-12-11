//! `larch serve --timeline FILE`: a local HTTP server for a stored timeline and the UI. It binds to 127.0.0.1 only.
//!
//! ```text
//! GET /api/timeline   the timeline file, as it is
//! GET /*              the UI: the files of ui/dist, embedded in the binary at build time
//! ```
//!
//! A stored timeline has no live API: every other path is 404.

use larch_core::Error;
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
}

/// The answer to one request.
#[derive(Debug, PartialEq)]
struct Reply {
    status: u16,
    content_type: &'static str,
    cache_control: Option<&'static str>,
    body: Cow<'static, [u8]>,
}

impl Reply {
    fn text(status: u16, text: String) -> Reply {
        Reply { status, content_type: "text/plain; charset=utf-8", cache_control: None, body: text.into_bytes().into() }
    }
}

/// The files of the UI, by their path below `ui/dist`.
type Files = dyn Fn(&str) -> Option<&'static [u8]> + Send + Sync;

/// The embedded UI.
fn embedded(path: &str) -> Option<&'static [u8]> {
    ui::FILES.iter().find(|(name, _)| *name == path).map(|(_, bytes)| *bytes)
}

/// Serves `timeline` until the process stops. Port 0 takes a free port. Prints the address, and opens it in the
/// browser when `open` is set.
pub fn run(timeline: &Path, port: u16, open: bool) -> Result<(), Error> {
    let json = std::fs::read(timeline).map_err(|e| format!("cannot read {}: {e}", timeline.display()))?;
    serde_json::from_slice::<serde::de::IgnoredAny>(&json)
        .map_err(|e| format!("{} is not a timeline file: {e}", timeline.display()))?;
    let server =
        tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let port = server.server_addr().to_ip().map_or(port, |a| a.port());
    if ui::FILES.is_empty() {
        eprintln!(
            "larch serve: this binary has no UI. Build it with `npm ci && npm run build` in ui/, then build larch."
        );
    }
    // `nolive`: a stored timeline does not change, so the page does not ask for live updates.
    let url = format!("http://127.0.0.1:{port}/#nolive");
    println!("Serving {url} (a stored timeline). Stop with Ctrl-C.");
    if open {
        open_browser(&url);
    }
    let timeline: Arc<[u8]> = json.into();
    for request in server.incoming_requests() {
        let timeline = Arc::clone(&timeline);
        std::thread::spawn(move || {
            let reply = answer(request.url(), &timeline, &embedded);
            // The length is known, so send it, not chunks.
            let mut response = tiny_http::Response::from_data(reply.body.into_owned())
                .with_status_code(reply.status)
                .with_chunked_threshold(usize::MAX);
            response.add_header(header("Content-Type", reply.content_type));
            if let Some(cache) = reply.cache_control {
                response.add_header(header("Cache-Control", cache));
            }
            // The browser can close the connection first; there is nothing to do then.
            let _ = request.respond(response);
        });
    }
    Ok(())
}

fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("the header names and values are ASCII")
}

/// The reply for a request URL (path and query, as the client sent it).
fn answer(url: &str, timeline: &Arc<[u8]>, files: &Files) -> Reply {
    let raw = url.split(['?', '#']).next().unwrap_or("");
    let Some(path) = decode(raw) else {
        return Reply::text(400, "bad path".into());
    };
    if path.contains("..") {
        return Reply::text(400, "bad path".into());
    }
    if path == "/api/timeline" {
        return Reply {
            status: 200,
            content_type: "application/json",
            cache_control: None,
            body: timeline.to_vec().into(),
        };
    }
    let name = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
    let Some(bytes) = files(name) else {
        if name == "index.html" {
            return Reply::text(404, "this larch binary has no UI: build it in ui/, then build larch again".into());
        }
        return Reply::text(404, format!("not found: {path}"));
    };
    let cache_control = if name == "index.html" {
        // Always ask: an open tab must not keep the page of an older build.
        Some("no-cache")
    } else if name.starts_with("assets/") {
        // The names of assets change with each build.
        Some("public, max-age=31536000, immutable")
    } else {
        None
    };
    Reply { status: 200, content_type: content_type(name), cache_control, body: Cow::Borrowed(bytes) }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

/// Decodes `%XX` escapes. None for a bad escape or a result that is not UTF-8.
fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Opens `url` in the default browser. A failure only prints a message: the address is printed already.
fn open_browser(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    if let Err(e) = command.arg(url).spawn() {
        eprintln!("larch serve: cannot open a browser ({e}). Open {url} yourself.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(name: &str) -> Option<&'static [u8]> {
        match name {
            "index.html" => Some(b"<html></html>"),
            "assets/index-1.js" => Some(b"let x;"),
            "assets/index-1.css" => Some(b"a{}"),
            "favicon.svg" => Some(b"<svg/>"),
            _ => None,
        }
    }

    fn get(url: &str) -> Reply {
        answer(url, &Arc::from(&b"{\"key\":1}"[..]), &files)
    }

    #[test]
    fn the_timeline_is_the_file_as_it_is() {
        let r = get("/api/timeline");
        assert_eq!((r.status, r.content_type, r.cache_control), (200, "application/json", None));
        assert_eq!(&*r.body, b"{\"key\":1}");
        assert_eq!(get("/api/timeline?x=1").status, 200);
    }

    #[test]
    fn the_page_is_checked_again_and_assets_are_kept() {
        let page = get("/");
        assert_eq!(
            (page.status, page.content_type, page.cache_control),
            (200, "text/html; charset=utf-8", Some("no-cache"))
        );
        assert_eq!(get("/index.html"), page);
        let js = get("/assets/index-1.js");
        assert_eq!(js.content_type, "text/javascript; charset=utf-8");
        assert_eq!(js.cache_control, Some("public, max-age=31536000, immutable"));
        assert_eq!(get("/assets/index-1.css").content_type, "text/css; charset=utf-8");
        let svg = get("/favicon.svg");
        assert_eq!((svg.content_type, svg.cache_control), ("image/svg+xml", None));
    }

    #[test]
    fn other_paths_are_404_and_paths_with_dots_are_400() {
        assert_eq!(get("/nope.js").status, 404);
        assert_eq!(get("/api/status").status, 404);
        assert_eq!(get("/assets/../../etc/passwd").status, 400);
        assert_eq!(get("/..%2f..%2fetc/passwd").status, 400);
        assert_eq!(get("/%zz").status, 400);
        assert_eq!(get("/%ff").status, 400);
    }

    #[test]
    fn escapes_are_decoded() {
        assert_eq!(decode("/a%20b%2Fc").as_deref(), Some("/a b/c"));
        assert_eq!(decode("/caf%C3%A9").as_deref(), Some("/café"));
        assert_eq!(decode("/%4"), None);
    }
}
