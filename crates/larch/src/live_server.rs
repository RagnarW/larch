//! `larch serve --repo DIR`: the live server. It binds to 127.0.0.1 only. It answers only requests whose Host header
//! names this machine and whose Origin header, if there is one, is a page on this machine.
//!
//! ```text
//! GET  /api/timeline     the timeline now
//! GET  /api/status       the key, auto-refresh, stale, indexing, the last check on GitHub, the sync state, ticks
//! GET  /api/events       server-sent events: status, updated (the data changed), stale (GitHub changed). HEAD
//!                        gives the head of the stream only.
//! POST /api/refresh      build everything again now
//! POST /api/autorefresh  body `true` or `false`: build again when GitHub changes, or only mark the data stale
//! GET  /api/proposal?name=NAME  the plan view of a proposal, on its own base. ETag: a hash of the proposal files;
//!                        with the same If-None-Match, 304.
//! POST /api/snapshot     keep the working tree now as a snapshot (the button on the page, or a hook). A tick runs
//!                        first, so that the snapshot belongs to the HEAD of now.
//! GET  /*                the UI
//! ```
//!
//! One thread owns the live state: it builds the timeline, checks HEAD and the working tree at each tick, and runs
//! the commands of the requests. Requests read the last published timeline and status. Another thread checks GitHub.

use crate::cache::DirCache;
use crate::clock;
use crate::git::Git;
use crate::live::{self, Live, Options, Remote};
use crate::serve::{
    Ask, Body, Reply, embedded, file, header_of, open_browser, path_of, query_param, read_only, refuse, send, ui_build,
    warn_without_ui,
};
use crate::server_file::ServerFile;
use larch_core::progress::Progress;
use larch_core::{Cache, Error, NoCache};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub struct Settings {
    pub port: u16,
    pub open: bool,
    /// How often GitHub is checked.
    pub interval: Duration,
    /// How often HEAD and the working tree are checked.
    pub tick: Duration,
    /// Stop when no page has had an event stream open for this long. None: run until stopped. For a link, whose
    /// server can run in the background (`larch open`).
    pub idle: Option<Duration>,
    /// The source as the user named it, for the list of the user's servers (`larch ls`). None: the working tree.
    pub source: Option<String>,
    /// A wait before the first build, for the tests of the page that waits for it.
    pub start_delay: Option<Duration>,
    /// Another process (`larch open`) opened the page: a first build that fails waits for it, as when `open`.
    pub page_opened: bool,
}

/// The work that a request asks of the thread that owns the live state.
enum Command {
    Refresh,
    Snapshot(Sender<Result<bool, String>>),
    /// The plan view of a proposal, as JSON; none when there is no such proposal.
    Plan(String, Sender<Result<Option<Vec<u8>>, String>>),
}

#[derive(Default)]
struct State {
    /// Empty until the first build is done: the server answers before it, and shows its progress.
    timeline: Arc<[u8]>,
    /// The first build is done.
    built: bool,
    /// The first build failed: the error, for the page, before the process ends.
    failed: Option<String>,
    key: Value,
    sync: Value,
    auto_refresh: bool,
    stale: bool,
    indexing: bool,
    /// A refresh waits for the thread that owns the live state. One is enough.
    refresh_queued: bool,
    last_check: String,
    problem: Option<String>,
    ticks: u64,
    remote: Remote,
    /// Counts the data published: a check on GitHub that started before a build does not mark the new data stale.
    published: u64,
}

struct Shared {
    state: Mutex<State>,
    /// One sender for each open event stream.
    clients: Mutex<Vec<Sender<String>>>,
    /// The number of open event streams. Each holds a thread, so there are at most [`MAX_STREAMS`].
    streams: AtomicUsize,
    /// The port of this server, for the check of the Origin header.
    port: u16,
    commands: Sender<Command>,
    proposals_dir: PathBuf,
    /// The working tree, in which the way to the proposals must not go through a link.
    repo: PathBuf,
    quiet_seconds: u64,
    ui: Option<String>,
    /// The steps of the first build, for the page that waits for it.
    progress: Arc<Progress>,
    started: Instant,
    /// What the server shows, as the user named it.
    source: String,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn status(&self) -> Value {
        let s = self.state();
        let mut status = json!({
            "key": s.key,
            "autoRefresh": s.auto_refresh,
            "stale": s.stale,
            "indexing": s.indexing,
            "lastCheck": s.last_check,
            "quietSeconds": self.quiet_seconds,
            "ticks": s.ticks,
            "pid": std::process::id(),
            "source": self.source,
        });
        if !s.built {
            let seen = self.progress.seen();
            status["building"] = json!({
                "steps": seen.steps,
                "done": seen.done,
                "total": seen.total,
                "seconds": self.started.elapsed().as_secs(),
            });
        }
        if let Some(failed) = &s.failed {
            status["failed"] = json!(failed);
        }
        if let Some(problem) = &s.problem {
            status["problem"] = json!(problem);
        }
        if !s.sync.is_null() {
            status["sync"] = s.sync.clone();
        }
        if let Some(ui) = &self.ui {
            status["ui"] = json!(ui);
        }
        status
    }

    /// Sends an event to all open event streams, and forgets the streams that are closed.
    fn broadcast(&self, event: &str, data: &Value) {
        let message = format!("event: {event}\ndata: {data}\n\n");
        self.clients.lock().unwrap_or_else(|e| e.into_inner()).retain(|c| c.send(message.clone()).is_ok());
    }

    fn broadcast_status(&self) {
        let status = self.status();
        self.broadcast("status", &status);
    }

    /// Makes the timeline of `live` the one that requests get.
    fn publish(&self, live: &Live) -> Result<(), Error> {
        let data = live.data();
        let timeline: Arc<[u8]> = serde_json::to_vec(data)?.into();
        let key = serde_json::to_value(&data.key)?;
        let sync = serde_json::to_value(&data.sync)?;
        let mut s = self.state();
        s.timeline = timeline;
        s.key = key;
        s.sync = sync;
        s.remote = live.remote();
        s.published += 1;
        Ok(())
    }

    /// Asks for a build of everything, unless one runs or waits already.
    fn queue_refresh(&self) {
        let queue = {
            let mut s = self.state();
            // The first build runs: a refresh after it would build everything a second time.
            if !s.built {
                return;
            }
            let queue = !s.indexing && !s.refresh_queued;
            s.refresh_queued |= queue;
            queue
        };
        if queue {
            let _ = self.commands.send(Command::Refresh);
        }
    }

    /// Tells the pages that the data changed: the key, then the status.
    fn announce(&self) {
        let key = self.state().key.clone();
        self.broadcast("updated", &key);
        self.broadcast_status();
    }
}

/// True when a server for the working tree at `repo` runs already: then it prints its address, and opens its page
/// when `open`.
pub fn show_running(repo: &Path, open: bool) -> Result<bool, Error> {
    let Some(running) = ServerFile::of(&Git::new(repo))?.running() else { return Ok(false) };
    println!("larch already serves {} at {}", repo.display(), running.url());
    if open {
        open_browser(&running.url());
    }
    Ok(true)
}

/// Serves the live timeline of the working tree at `repo` until the process stops. When a server for it runs
/// already, opens its page instead.
pub fn run(repo: &Path, options: Options, settings: Settings) -> Result<(), Error> {
    if show_running(repo, settings.open)? {
        return Ok(());
    }
    let label = settings.source.clone().unwrap_or_else(|| repo.display().to_string());
    let server_file = ServerFile::of(&Git::new(repo))?.listed(label);
    let server = tiny_http::Server::http(("127.0.0.1", settings.port))
        .map_err(|e| format!("cannot listen on port {}: {e}", settings.port))?;
    let port = server.server_addr().to_ip().map_or(settings.port, |a| a.port());
    // Listen first, so that the file names this server while the first build runs.
    server_file.write(port, repo)?;
    let on_stop = server_file.clone();
    ctrlc::set_handler(move || {
        on_stop.remove();
        std::process::exit(130);
    })
    .map_err(|e| format!("cannot handle Ctrl-C: {e}"))?;
    let result = serve(server, port, repo.to_path_buf(), options, settings, server_file.clone());
    server_file.remove();
    result
}

fn serve(
    server: tiny_http::Server,
    port: u16,
    repo: PathBuf,
    mut options: Options,
    settings: Settings,
    server_file: ServerFile,
) -> Result<(), Error> {
    warn_without_ui();
    let (commands, received) = mpsc::channel();
    let progress = Arc::new(Progress::default());
    options.progress = Arc::clone(&progress);
    let shared = Arc::new(Shared {
        // A clone of the cache changes only when the user asks: a change on GitHub marks it stale.
        state: Mutex::new(State { auto_refresh: options.remote.is_none(), ..State::default() }),
        clients: Mutex::new(Vec::new()),
        streams: AtomicUsize::new(0),
        port,
        commands,
        proposals_dir: options.proposals.clone().unwrap_or_else(|| crate::proposals::dir_of(&repo)),
        repo: repo.to_path_buf(),
        quiet_seconds: options.quiet.as_secs(),
        ui: ui_build(),
        progress,
        started: Instant::now(),
        source: settings.source.clone().unwrap_or_else(|| repo.display().to_string()),
    });
    // The first build runs while the server answers: the page shows its steps, and loads the data when it is done.
    let owner = Arc::clone(&shared);
    let (tick, interval, idle, delay, open) =
        (settings.tick, settings.interval, settings.idle, settings.start_delay, settings.open || settings.page_opened);
    std::thread::spawn(move || {
        if let Some(delay) = delay {
            owner.progress.begin("Waiting (a test)");
            std::thread::sleep(delay);
        }
        let dir_cache = DirCache::from_env();
        let cache: &dyn Cache = match &dir_cache {
            Some(c) => c,
            None => &NoCache,
        };
        let built = Live::new(&repo, cache, options).and_then(|mut live| {
            live.rebuild()?;
            owner.publish(&live)?;
            Ok(live)
        });
        match built {
            Ok(mut live) => {
                owner.state().built = true;
                owner.announce();
                let checker = Arc::clone(&owner);
                std::thread::spawn(move || check_github(&checker, interval));
                if let Some(idle) = idle {
                    let watched = Arc::clone(&owner);
                    std::thread::spawn(move || stop_when_idle(&watched, idle, &server_file));
                }
                work(&mut live, &owner, received, tick);
            }
            Err(e) => {
                eprintln!("larch: {e}");
                owner.state().failed = Some(e.to_string());
                owner.broadcast_status();
                // A page that waits gets the error before the process ends. A browser that this process opened gets
                // up to 5 s to connect: a build can fail before it has.
                let started = Instant::now();
                while open && owner.streams.load(Ordering::SeqCst) == 0 && started.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                if owner.streams.load(Ordering::SeqCst) > 0 {
                    std::thread::sleep(Duration::from_secs(2));
                }
                server_file.remove();
                std::process::exit(1);
            }
        }
    });
    let url = format!("http://127.0.0.1:{port}/");
    println!("Serving {url} (auto-refresh every {} s). Stop with Ctrl-C.", settings.interval.as_secs());
    if settings.open {
        open_browser(&url);
    }
    for request in server.incoming_requests() {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || handle(request, &shared));
    }
    Ok(())
}

/// The loop of the thread that owns the live state: the commands of requests, and a check at each tick.
fn work(live: &mut Live, shared: &Shared, commands: Receiver<Command>, tick: Duration) {
    let mut next = Instant::now() + tick;
    loop {
        match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Command::Refresh) => rebuild(live, shared),
            Ok(Command::Snapshot(reply)) => {
                // First the checkout now: after a commit or a switch, the snapshot belongs to the new HEAD.
                check_work_tree(live, shared);
                let result = live.keep_snapshot().map_err(|e| e.to_string());
                if result == Ok(true) {
                    publish_or_report(live, shared);
                }
                let _ = reply.send(result);
            }
            Ok(Command::Plan(name, reply)) => {
                let result = live
                    .plan(&name)
                    .and_then(|d| d.map(|d| serde_json::to_vec(&d)).transpose().map_err(Error::from))
                    .map_err(|e| e.to_string());
                let _ = reply.send(result);
            }
            Err(RecvTimeoutError::Timeout) => {
                check_work_tree(live, shared);
                shared.state().ticks += 1;
                next = Instant::now() + tick;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Checks HEAD and the working tree. Only the new positions at the end are built.
fn check_work_tree(live: &mut Live, shared: &Shared) {
    if live.needs_rebuild() {
        // Another branch: maybe another pull request. The page shows "Indexing…", and a failure.
        println!("another branch is checked out, building again");
        rebuild(live, shared);
        return;
    }
    let started = Instant::now();
    match live.tick() {
        Ok(true) => {
            publish_or_report(live, shared);
            let data = live.data();
            let last = data.positions.last().map_or("", |p| p.subject.as_str());
            println!("local: {} positions, {last} ({} ms)", data.positions.len(), started.elapsed().as_millis());
        }
        Ok(false) => match live.proposals_changed() {
            // An open plan view asks for its plan again.
            Ok(true) => {
                publish_or_report(live, shared);
                println!("proposals changed");
            }
            Ok(false) => {}
            Err(e) => shared.state().problem = Some(e.to_string()),
        },
        Err(e) => {
            // The next tick tries again: print the same failure once.
            let problem = Some(e.to_string());
            let mut s = shared.state();
            if s.problem != problem {
                println!("local update failed: {e}");
                s.problem = problem;
            }
        }
    }
}

fn publish_or_report(live: &Live, shared: &Shared) {
    match shared.publish(live) {
        Ok(()) => shared.announce(),
        Err(e) => shared.state().problem = Some(e.to_string()),
    }
}

/// Builds everything again. The page shows "Indexing…" while it runs.
fn rebuild(live: &mut Live, shared: &Shared) {
    {
        let mut s = shared.state();
        s.indexing = true;
        s.refresh_queued = false;
    }
    shared.broadcast_status();
    match live.rebuild().and_then(|()| shared.publish(live)) {
        Ok(()) => {
            {
                let mut s = shared.state();
                s.stale = false;
                s.problem = None;
            }
            let key = shared.state().key.clone();
            shared.broadcast("updated", &key);
        }
        Err(e) => {
            println!("refresh failed: {e}");
            shared.state().problem = Some(e.to_string());
        }
    }
    shared.state().indexing = false;
    shared.broadcast_status();
}

/// Stops the process when no event stream has been open for `idle`: no page shows the data. The clock starts after the
/// first build. It stops also when the working tree went (the clone cache removed it): its server file went with it,
/// so no `larch stop` can find this process. A stop during a reload is safe: the next open makes a half-made working
/// tree again.
fn stop_when_idle(shared: &Shared, idle: Duration, server_file: &ServerFile) {
    let mut seen = Instant::now();
    loop {
        std::thread::sleep((idle / 4).min(Duration::from_secs(1)));
        if !shared.repo.join(".git").exists() {
            println!("The working tree {} went: larch stops.", shared.repo.display());
            std::process::exit(0);
        }
        if shared.streams.load(Ordering::SeqCst) > 0 {
            seen = Instant::now();
        } else if seen.elapsed() >= idle {
            println!("No page was open for {} s: larch stops.", idle.as_secs());
            server_file.remove();
            std::process::exit(0);
        }
    }
}

/// Checks GitHub at each interval. On a change: builds again when auto-refresh is on, else marks the data stale.
fn check_github(shared: &Shared, interval: Duration) {
    loop {
        std::thread::sleep(interval);
        let (remote, published) = {
            let s = shared.state();
            (s.remote.clone(), s.published)
        };
        match live::remote_changed(&remote) {
            Ok(changed) => {
                let (refresh, stale) = {
                    let mut s = shared.state();
                    // New data came while GitHub was asked: the answer is about the data before it.
                    let changed = changed && s.published == published;
                    s.last_check = clock::iso(std::time::SystemTime::now(), true);
                    s.problem = None;
                    let refresh = changed && s.auto_refresh;
                    let stale = changed && !s.auto_refresh && !s.stale;
                    if stale {
                        s.stale = true;
                    }
                    (refresh, stale)
                };
                if refresh {
                    shared.queue_refresh();
                }
                if stale {
                    let status = shared.status();
                    shared.broadcast("stale", &status);
                }
            }
            // For example: the pull request was closed, or GitHub cannot be reached. The data stays.
            Err(e) => shared.state().problem = Some(e.to_string()),
        }
        shared.broadcast_status();
    }
}

fn handle(mut request: tiny_http::Request, shared: &Shared) {
    let method = request.method().as_str().to_string();
    let path = match path_of(request.url()) {
        Ok(path) => path,
        Err(reply) => return send(request, reply),
    };
    let (host, origin) = (header_of(&request, "Host"), header_of(&request, "Origin"));
    let fetch_site = header_of(&request, "Sec-Fetch-Site");
    let ask = Ask {
        method: &method,
        url: request.url(),
        host: host.as_deref(),
        origin: origin.as_deref(),
        fetch_site: fetch_site.as_deref(),
        port: shared.port,
    };
    if let Some(reply) = refuse(&ask, &path) {
        return send(request, reply);
    }
    let get = read_only(&method);
    let post = method == "POST";
    let reply = match path.as_str() {
        "/api/events" if method == "GET" => return events(request, shared),
        // The head of a stream only: a stream does not end.
        "/api/events" if get => Reply {
            content_type: "text/event-stream",
            cache_control: Some("no-cache"),
            ..Reply::text(200, String::new())
        },
        "/api/timeline" if get => {
            let s = shared.state();
            match s.built {
                true => Reply::json(200, Body::Shared(s.timeline.clone())),
                // Not built yet: /api/status tells how far the first build is.
                false => Reply::json(503, Body::Text(r#"{"building":true}"#.into())),
            }
        }
        "/api/proposal" if get => plan(&request, shared),
        "/api/status" if get => Reply::json(200, Body::Text(shared.status().to_string())),
        "/api/events" | "/api/timeline" | "/api/status" | "/api/proposal" => Reply::wrong_method("GET, HEAD"),
        "/api/refresh" if post => {
            shared.queue_refresh();
            Reply::json(202, Body::Text(shared.status().to_string()))
        }
        "/api/autorefresh" if post => {
            let mut body = String::new();
            let _ = request.as_reader().take(64).read_to_string(&mut body);
            match body.trim() {
                "true" | "false" => {
                    shared.state().auto_refresh = body.trim() == "true";
                    shared.broadcast_status();
                    Reply::json(200, Body::Text(shared.status().to_string()))
                }
                _ => Reply::text(400, "body must be true or false".into()),
            }
        }
        "/api/snapshot" if post => {
            // A hook can send its input as the body; it is not used.
            let _ = std::io::copy(&mut request.as_reader().take(1 << 20), &mut std::io::sink());
            let (reply, answer) = mpsc::channel();
            let _ = shared.commands.send(Command::Snapshot(reply));
            match answer.recv() {
                Ok(Ok(added)) => Reply::json(200, Body::Text(json!({ "added": added }).to_string())),
                Ok(Err(e)) => Reply::text(500, e),
                Err(_) => Reply::text(500, "the live state stopped".into()),
            }
        }
        "/api/refresh" | "/api/autorefresh" | "/api/snapshot" => Reply::wrong_method("POST"),
        p if p.starts_with("/api/") => Reply::text(404, format!("not found: {p}")),
        p if get => file(p, &embedded),
        _ => Reply::wrong_method("GET, HEAD"),
    };
    send(request, reply);
}

/// The plan view of the proposal in the query, with its ETag; 304 when `If-None-Match` has the same ETag. The stamp
/// comes from the files, so a 304 needs no build.
fn plan(request: &tiny_http::Request, shared: &Shared) -> Reply {
    let name = query_param(request.url(), "name").unwrap_or_default();
    let Some(dir) = crate::proposals::folder(&shared.repo, &shared.proposals_dir, &name) else {
        return Reply::text(404, format!("no proposal {name}"));
    };
    let etag = match crate::proposals::stamp(&dir) {
        Ok(stamp) => format!("\"{stamp}\""),
        Err(e) => return Reply::text(500, e.to_string()),
    };
    if header_of(request, "If-None-Match").as_deref() == Some(etag.as_str()) {
        return Reply { etag: Some(etag), ..Reply::text(304, String::new()) };
    }
    let (reply, answer) = mpsc::channel();
    let _ = shared.commands.send(Command::Plan(name.clone(), reply));
    match answer.recv() {
        Ok(Ok(Some(json))) => Reply { etag: Some(etag), ..Reply::json(200, Body::Shared(json.into())) },
        Ok(Ok(None)) => Reply::text(404, format!("no proposal {name}")),
        Ok(Err(e)) => Reply::text(500, e),
        Err(_) => Reply::text(500, "the live state stopped".into()),
    }
}

/// The most event streams that are open at the same time. A page has one; each holds a thread.
const MAX_STREAMS: usize = 32;

/// One open event stream, counted in [`Shared::streams`] until it is dropped.
struct Stream<'a>(&'a AtomicUsize);

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// An event stream: the status first, then each event, and a comment every 15 s so that the connection stays open.
/// More than [`MAX_STREAMS`] at the same time is 503.
fn events(request: tiny_http::Request, shared: &Shared) {
    let _stream = Stream(&shared.streams);
    if shared.streams.fetch_add(1, Ordering::SeqCst) >= MAX_STREAMS {
        return send(request, Reply::text(503, format!("more than {MAX_STREAMS} event streams are open")));
    }
    let (client, messages) = mpsc::channel::<String>();
    // Join first, then read the status: an event between the two waits in the channel, and is not lost.
    shared.clients.lock().unwrap_or_else(|e| e.into_inner()).push(client);
    let first = format!("event: status\ndata: {}\n\n", shared.status());
    let mut out = request.into_writer();
    let head =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if out.write_all(head.as_bytes()).and_then(|()| out.write_all(first.as_bytes())).and_then(|()| out.flush()).is_err()
    {
        return;
    }
    loop {
        let message = match messages.recv_timeout(Duration::from_secs(15)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => ": keep-alive\n\n".to_string(),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // The page went away: the next broadcast forgets this stream.
        if out.write_all(message.as_bytes()).and_then(|()| out.flush()).is_err() {
            return;
        }
    }
}
