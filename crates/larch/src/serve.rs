//! `larch serve --timeline FILE`: a local HTTP server for a stored timeline and the UI. It binds to 127.0.0.1 only.
//!
//! ```text
//! GET /api/timeline   the timeline file, as it is
//! GET /*              the UI: the files of ui/dist, embedded in the binary at build time
//! ```
//!
//! A stored timeline has no live API: every other path is 404. Only GET and HEAD are answered, and only for a Host
//! header that names this machine. The parts that the live server shares are here too.

use larch_core::Error;
use std::path::Path;
use std::sync::Arc;

mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
}

/// One request: the method, the URL as the client sent it (path and query), and the Host and Origin headers.
pub(crate) struct Ask<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    /// The Sec-Fetch-Site header: where the browser says that the request comes from.
    pub fetch_site: Option<&'a str>,
    /// The port of this server.
    pub port: u16,
}

/// The body of a reply. The timeline and the UI files are shared, not copied for each request.
#[derive(Debug, Clone)]
pub(crate) enum Body {
    Static(&'static [u8]),
    Shared(Arc<[u8]>),
    Text(String),
}

impl AsRef<[u8]> for Body {
    fn as_ref(&self) -> &[u8] {
        match self {
            Body::Static(b) => b,
            Body::Shared(b) => b,
            Body::Text(t) => t.as_bytes(),
        }
    }
}

impl PartialEq for Body {
    fn eq(&self, other: &Body) -> bool {
        self.as_ref() == other.as_ref()
    }
}

/// The answer to one request.
#[derive(Debug, PartialEq)]
pub(crate) struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub cache_control: Option<&'static str>,
    /// The methods that the path takes, for a 405.
    pub allow: Option<&'static str>,
    /// The version of the content, for a request with `If-None-Match`.
    pub etag: Option<String>,
    pub body: Body,
}

impl Reply {
    pub fn text(status: u16, text: String) -> Reply {
        Reply {
            status,
            content_type: "text/plain; charset=utf-8",
            cache_control: None,
            allow: None,
            etag: None,
            body: Body::Text(text),
        }
    }

    pub fn json(status: u16, json: Body) -> Reply {
        Reply { status, content_type: "application/json", cache_control: None, allow: None, etag: None, body: json }
    }

    /// 405, with the methods that the path takes in `Allow`.
    pub fn wrong_method(allow: &'static str) -> Reply {
        Reply { allow: Some(allow), ..Reply::text(405, format!("{allow} only")) }
    }
}

/// The files of the UI, by their path below `ui/dist`.
pub(crate) type Files = dyn Fn(&str) -> Option<&'static [u8]> + Send + Sync;

/// The embedded UI.
pub(crate) fn embedded(path: &str) -> Option<&'static [u8]> {
    ui::FILES.iter().find(|(name, _)| *name == path).map(|(_, bytes)| *bytes)
}

/// The name of the main script of the embedded UI (`index-HASH.js`). A page with another script reloads itself.
pub(crate) fn ui_build() -> Option<String> {
    let page = String::from_utf8_lossy(embedded("index.html")?).into_owned();
    let start = page.find("assets/index-")? + "assets/".len();
    let name: String = page[start..].chars().take_while(|&c| c != '"' && c != '/' && c != '\'').collect();
    name.ends_with(".js").then_some(name)
}

/// Warns when the binary has no UI.
pub(crate) fn warn_without_ui() {
    if ui::FILES.is_empty() {
        eprintln!(
            "larch serve: this binary has no UI. Build it with `npm ci && npm run build` in ui/, then build larch."
        );
    }
}

/// Serves `timeline` until the process stops. Port 0 takes a free port. Prints the address, and opens it in the
/// browser when `open` is set.
pub fn run(timeline: &Path, port: u16, open: bool) -> Result<(), Error> {
    let json = std::fs::read(timeline).map_err(|e| format!("cannot read {}: {e}", timeline.display()))?;
    // A timeline is a JSON object. Its fields are for the page; the server does not read them.
    serde_json::from_slice::<std::collections::BTreeMap<String, serde::de::IgnoredAny>>(&json)
        .map_err(|e| format!("{} is not a timeline file: {e}", timeline.display()))?;
    let server =
        tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let port = server.server_addr().to_ip().map_or(port, |a| a.port());
    warn_without_ui();
    let url = format!("http://127.0.0.1:{port}/");
    println!("Serving {url} (a stored timeline). Stop with Ctrl-C.");
    if open {
        open_browser(&url);
    }
    let timeline: Arc<[u8]> = json.into();
    for request in server.incoming_requests() {
        let timeline = Arc::clone(&timeline);
        std::thread::spawn(move || {
            let (host, origin) = (header_of(&request, "Host"), header_of(&request, "Origin"));
            let fetch_site = header_of(&request, "Sec-Fetch-Site");
            let method = request.method().as_str().to_string();
            let ask = Ask {
                method: &method,
                url: request.url(),
                host: host.as_deref(),
                origin: origin.as_deref(),
                fetch_site: fetch_site.as_deref(),
                port,
            };
            let reply = answer(&ask, &timeline, &embedded);
            send(request, reply);
        });
    }
    Ok(())
}

/// A header of a request.
pub(crate) fn header_of(request: &tiny_http::Request, name: &'static str) -> Option<String> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_string())
}

/// Sends a reply. A 405 names the methods that the path takes.
pub(crate) fn send(request: tiny_http::Request, reply: Reply) {
    let mut headers = vec![header("Content-Type", reply.content_type)];
    if let Some(cache) = reply.cache_control {
        headers.push(header("Cache-Control", cache));
    }
    if let Some(allow) = reply.allow {
        headers.push(header("Allow", allow));
    }
    if let Some(etag) = &reply.etag {
        headers.push(header("ETag", etag));
    }
    // The length is known, so send it, not chunks. tiny_http leaves out the body for HEAD.
    let length = reply.body.as_ref().len();
    let body = std::io::Cursor::new(reply.body);
    let response = tiny_http::Response::new(reply.status.into(), headers, body, Some(length), None)
        .with_chunked_threshold(usize::MAX);
    // The browser can close the connection first; there is nothing to do then.
    let _ = request.respond(response);
}

pub(crate) fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("the header names and values are ASCII")
}

/// True for a Host header that names this machine: 127.0.0.1, localhost or [::1], with any port. A web page on another
/// site can make the browser resolve its own name to 127.0.0.1 (DNS rebinding); its requests then carry that name.
/// A request with no Host header does not come from a browser.
pub(crate) fn local_host(host: Option<&str>) -> bool {
    let Some(host) = host else { return true };
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or("", |(name, _)| name),
        None => host.split(':').next().unwrap_or(""),
    };
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost") || name == "::1"
}

/// True for no Origin header, or the origin of a page of this server: `http://`, a local host name and the port of
/// this server. A form or a script on another site sends the origin of that site, and a sandboxed page sends `null`;
/// a page of another server on this machine (another port, for example the dev server of a pull request) is another
/// origin too. The Host header of such a request can still name this machine. `npm run dev` sends the origin of this
/// server (ui/vite.config.ts).
pub(crate) fn local_origin(origin: Option<&str>, port: u16) -> bool {
    let Some(origin) = origin else { return true };
    origin
        .strip_prefix("http://")
        .filter(|host| !host.contains('/') && local_host(Some(host)))
        .is_some_and(|host| port_of(host) == Some(port))
}

/// The port of a host and port (`localhost:7000`, `[::1]:7000`); 80 when there is none.
fn port_of(host: &str) -> Option<u16> {
    let rest = match host.strip_prefix('[') {
        Some(inner) => inner.split_once(']')?.1,
        None => host.find(':').map_or("", |i| &host[i..]),
    };
    match rest.strip_prefix(':') {
        Some(port) => port.parse().ok(),
        None if rest.is_empty() => Some(80),
        None => None,
    }
}

/// A 403 for a request that a page on another site, or of another server on this machine, can make: a Host that does
/// not name this machine (see [`local_host`]), an Origin that is not a page of this server (see [`local_origin`]), or,
/// for the API, a Sec-Fetch-Site that a browser sends for a request from another origin. A GET from an `<img>`, a
/// `<script>` or a link on another page has no Origin, but the browser says `cross-site` or `same-site` for it.
/// `path`: the decoded path, so that `/%61pi/` is the API too.
pub(crate) fn refuse(ask: &Ask, path: &str) -> Option<Reply> {
    if !local_host(ask.host) {
        return Some(Reply::text(403, "not a local host name".into()));
    }
    if !local_origin(ask.origin, ask.port) {
        return Some(Reply::text(403, "not a page of this server".into()));
    }
    if path.starts_with("/api/") && ask.fetch_site.is_some_and(|site| site != "same-origin" && site != "none") {
        return Some(Reply::text(403, "not a request of a page of this server".into()));
    }
    None
}

/// The reply for one request.
fn answer(ask: &Ask, timeline: &Arc<[u8]>, files: &Files) -> Reply {
    let path = match path_of(ask.url) {
        Ok(path) => path,
        Err(reply) => return reply,
    };
    if let Some(reply) = refuse(ask, &path) {
        return reply;
    }
    if !read_only(ask.method) {
        return Reply::wrong_method("GET, HEAD");
    }
    if path == "/api/timeline" {
        return Reply::json(200, Body::Shared(Arc::clone(timeline)));
    }
    file(&path, files)
}

pub(crate) fn read_only(method: &str) -> bool {
    method == "GET" || method == "HEAD"
}

/// The decoded value of a parameter of the query of a URL (`+` is a space).
pub(crate) fn query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split('#').next()?.split_once('?')?.1;
    let value = query.split('&').find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))?;
    decode(&value.replace('+', " "))
}

/// The decoded path of a URL, without its query. A reply of 400 for a bad escape or a path with `..`.
pub(crate) fn path_of(url: &str) -> Result<String, Reply> {
    let raw = url.split(['?', '#']).next().unwrap_or("");
    match decode(raw) {
        Some(path) if !path.contains("..") => Ok(path),
        _ => Err(Reply::text(400, "bad path".into())),
    }
}

/// A file of the UI, with its type and cache rule.
pub(crate) fn file(path: &str, files: &Files) -> Reply {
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
    Reply {
        status: 200,
        content_type: content_type(name),
        cache_control,
        allow: None,
        etag: None,
        body: Body::Static(bytes),
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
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
pub(crate) fn open_browser(url: &str) {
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
            "THIRD-PARTY.txt" => Some(b"elkjs"),
            _ => None,
        }
    }

    fn ask(method: &str, url: &str, host: Option<&str>) -> Reply {
        answer(
            &Ask { method, url, host, origin: None, fetch_site: None, port: 7000 },
            &Arc::from(&b"{\"key\":1}"[..]),
            &files,
        )
    }

    fn get(url: &str) -> Reply {
        ask("GET", url, Some("127.0.0.1:7000"))
    }

    #[test]
    fn the_timeline_is_the_file_as_it_is() {
        let r = get("/api/timeline");
        assert_eq!((r.status, r.content_type, r.cache_control), (200, "application/json", None));
        assert_eq!(r.body.as_ref(), b"{\"key\":1}");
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
        assert_eq!(get("/THIRD-PARTY.txt").content_type, "text/plain; charset=utf-8");
        let svg = get("/favicon.svg");
        assert_eq!((svg.content_type, svg.cache_control), ("image/svg+xml", None));
    }

    #[test]
    fn other_paths_are_404_and_paths_with_dots_are_400() {
        assert_eq!(get("/nope.js").status, 404);
        assert_eq!(get("/api/status").status, 404);
        assert_eq!(get("/assets/../../etc/passwd").status, 400);
        assert_eq!(get("/..%2f..%2fetc/passwd").status, 400);
        assert_eq!(get("/%2e%2e/%2E%2E/etc/passwd").status, 400);
        assert_eq!(get("/%zz").status, 400);
        assert_eq!(get("/%ff").status, 400);
    }

    #[test]
    fn only_get_and_head_are_answered() {
        assert_eq!(ask("HEAD", "/", None).status, 200);
        for method in ["POST", "PUT", "DELETE", "OPTIONS"] {
            assert_eq!(ask(method, "/api/timeline", None).status, 405, "{method}");
        }
    }

    #[test]
    fn only_local_host_names_are_answered() {
        for host in ["localhost", "LOCALHOST:7000", "127.0.0.1", "127.0.0.1:7000", "[::1]", "[::1]:7000"] {
            assert_eq!(ask("GET", "/", Some(host)).status, 200, "{host}");
        }
        for host in
            ["evil.example", "evil.example:7000", "127.0.0.1.evil.example", "localhost.evil.example:7000", "[::1", ""]
        {
            assert_eq!(ask("GET", "/", Some(host)).status, 403, "{host}");
        }
        assert_eq!(ask("GET", "/", None).status, 200);
    }

    #[test]
    fn only_pages_of_this_server_are_answered() {
        for origin in ["http://localhost:7000", "http://127.0.0.1:7000", "http://[::1]:7000", "http://LOCALHOST:7000"] {
            assert!(local_origin(Some(origin), 7000), "{origin}");
        }
        assert!(local_origin(Some("http://localhost"), 80), "no port is port 80");
        for origin in [
            "http://evil.example",
            "http://evil.example:7000",
            "https://localhost:7000",
            "http://localhost.evil.example:7000",
            "http://localhost:7000/x",
            "http://localhost",
            "http://localhost:3000",
            "http://127.0.0.1:5173",
            "http://[::1]:70000",
            "http://localhost:7000x",
            "null",
            "",
        ] {
            assert!(!local_origin(Some(origin), 7000), "{origin}");
        }
        assert!(local_origin(None, 7000));
        let ask = |origin: Option<&'static str>, fetch_site: Option<&'static str>, url: &'static str| {
            let ask = Ask { method: "GET", url, host: Some("localhost:7000"), origin, fetch_site, port: 7000 };
            answer(&ask, &Arc::from(&b"{}"[..]), &files).status
        };
        assert_eq!(ask(Some("http://evil.example"), None, "/"), 403);
        assert_eq!(ask(Some("http://localhost:3000"), None, "/api/timeline"), 403, "another local server");
        // A GET from an <img> or <script> on another page has no Origin; the browser says where it comes from.
        for site in ["cross-site", "same-site"] {
            assert_eq!(ask(None, Some(site), "/api/timeline"), 403, "{site}");
            assert_eq!(ask(None, Some(site), "/%61pi/timeline"), 403, "{site}, encoded");
            assert_eq!(ask(None, Some(site), "/"), 200, "{site}: a link to the page opens it");
        }
        for site in [Some("same-origin"), Some("none"), None] {
            assert_eq!(ask(None, site, "/api/timeline"), 200, "{site:?}");
        }
    }

    #[test]
    fn query_parameters_are_decoded() {
        assert_eq!(query_param("/api/proposal?name=q", "name").as_deref(), Some("q"));
        assert_eq!(query_param("/x?a=1&name=..%2Fp#f", "name").as_deref(), Some("../p"));
        assert_eq!(query_param("/x?names=a&name=b+c", "name").as_deref(), Some("b c"));
        assert_eq!(query_param("/x?name=", "name").as_deref(), Some(""));
        assert_eq!(query_param("/x", "name"), None);
    }

    #[test]
    fn escapes_are_decoded() {
        assert_eq!(decode("/a%20b%2Fc").as_deref(), Some("/a b/c"));
        assert_eq!(decode("/caf%C3%A9").as_deref(), Some("/café"));
        assert_eq!(decode("/%4"), None);
    }
}
