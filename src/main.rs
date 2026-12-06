//! `workflowlive` — local collector + dashboard on 127.0.0.1:8765.
//!
//!   workflowlive [serve] [--project PATH]... [--projects-root PATH] [--port N]
//!   workflowlive sim --cwd PATH [--wo WO-ID] [--fast]
//!   workflowlive scan [--project PATH]... [--projects-root PATH]

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxPath, Query, State as Ax};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::broadcast;
use std::future::IntoFuture;
use tokio_stream::wrappers::{BroadcastStream, WatchStream};
use tokio_stream::StreamExt;
use workflowlive::backlog::{self, Project, WoKey};
use workflowlive::event::{valid_id, Event, Kind, Provider, TaskStatus, CONTRACT_VERSION};
use workflowlive::state::{State, WoIndex};
use workflowlive::store::Store;
use workflowlive::{client, config, now_us, registry, spool, view};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const APP_JS: &str = include_str!("../ui/app.js");
const APP_CSS: &str = include_str!("../ui/app.css");
const MAX_BODY: usize = 64 * 1024;
const LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
const SESSION_RETENTION_US: u64 = 7 * 24 * 3600 * 1_000_000;
const RESCAN_EVERY: Duration = Duration::from_secs(10);

/// What the collector monitors: the opt-in registry (WO-P3) plus any explicit `--project` /
/// `--projects-root` flags. Nothing is scanned implicitly.
#[derive(Default, Clone)]
struct Sources {
    projects: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    /// Data dir whose `projects.json` is read on every scan, so registrations show up within one rescan.
    registry: Option<PathBuf>,
}

impl Sources {
    /// `Err` only when the registry exists but can't be read: the caller keeps its last good list
    /// rather than dropping every registered project.
    fn scan(&self) -> Result<Vec<Project>, String> {
        let mut dirs = Vec::new();
        if let Some(d) = &self.registry {
            dirs.extend(registry::load(d)?.projects.into_iter().map(|e| PathBuf::from(e.path)));
        }
        dirs.extend(self.projects.iter().cloned());
        for r in &self.roots {
            dirs.extend(backlog::discover_projects(r));
        }
        let mut seen = std::collections::HashSet::new();
        Ok(dirs
            .into_iter()
            .map(|d| backlog::scan_project(&d))
            .filter(|p| seen.insert(p.repo.clone()))
            .collect())
    }
}

/// A change notification. Carries no data; it only tells one audience to refetch.
/// Project changes go only to that project's stream (isolation, WO-P4).
#[derive(Clone, Debug, PartialEq)]
enum Change {
    /// Something in this project (by `project_id`) changed.
    Project(String),
    /// The overview (set of enabled projects) changed.
    Overview,
}

struct App {
    state: Mutex<State>,
    store: Mutex<Store>,
    projects: RwLock<Arc<Vec<Project>>>,
    tx: broadcast::Sender<Change>,
    data_dir: PathBuf,
    /// Loss counters from `spool-stats.json`, reloaded after every drain.
    loss: RwLock<Arc<spool::Stats>>,
    token: String,
    port: u16,
    /// Flips to true when shutdown starts; ends open SSE streams so shutdown can't hang.
    shutdown: tokio::sync::watch::Receiver<bool>,
}

type Shared = Arc<App>;

fn parse_args(args: &[String]) -> (Sources, Option<u16>) {
    let mut s = Sources::default();
    let mut port = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--project" => s.projects.extend(it.next().map(PathBuf::from)),
            "--projects-root" => s.roots.extend(it.next().map(PathBuf::from)),
            "--port" => port = it.next().and_then(|p| p.parse().ok()),
            _ => {}
        }
    }
    s.registry = Some(config::data_dir());
    (s, port)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Bare `workflowlive` inside an enabled project opens its dashboard; elsewhere it serves.
    let default = if args.is_empty() && cwd_project().is_some() { "open" } else { "serve" };
    let cmd = args.first().map(String::as_str).unwrap_or(default);
    let rest = if matches!(args.first().map(String::as_str), Some("serve" | "sim" | "scan" | "open")) { &args[1..] } else { &args[..] };
    match cmd {
        "sim" => sim(rest),
        "open" => std::process::exit(open(rest)),
        "scan" => {
            let (src, _) = parse_args(rest);
            match src.scan() {
                Ok(p) => println!("{}", serde_json::to_string_pretty(&p).unwrap()),
                Err(e) => {
                    eprintln!("workflowlive: {e}");
                    std::process::exit(1);
                }
            }
        }
        "-h" | "--help" | "help" => {
            println!("workflowlive open [DIR]   print the dashboard link for the enabled project at DIR (default: here), starting the collector if needed\nworkflowlive [serve] [--project PATH]... [--projects-root PATH] [--port N]   (monitors registered projects plus these flags)\n  (bare `workflowlive` = open inside an enabled project, serve elsewhere)\nworkflowlive sim --cwd PATH [--wo WO-ID] [--fast]\nworkflowlive scan [--project PATH]...")
        }
        _ => {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
            if let Err(e) = rt.block_on(serve(rest)) {
                eprintln!("workflowlive: {e}");
                std::process::exit(1);
            }
        }
    }
}

/// The registry entry for the current directory's project, if it is enabled.
fn cwd_project() -> Option<registry::Entry> {
    let cwd = std::env::current_dir().ok()?;
    registry::load(&config::data_dir()).ok()?.get(&registry::canonical_root(&cwd)).cloned()
}

/// `workflowlive open [DIR]` (WO-P7): resolve the enabled project, make sure a WorkFlow Live
/// collector serves it, print its link. Never opens a browser. Returns the exit code.
fn open(args: &[String]) -> i32 {
    use workflowlive::launch::{self, Probe};
    let dir = config::data_dir();
    let port = config::port();
    let target = match args.first() {
        Some(d) => PathBuf::from(d),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let root = registry::canonical_root(&target);
    let reg = match registry::load(&dir) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("workflowlive: {e}");
            return 1;
        }
    };
    let Some(entry) = reg.get(&root).cloned() else {
        eprintln!("workflowlive: {root} is not enabled for WorkFlow Live.\nEnable it with:  wfl-hook install-claude {root} --enable-task-tools");
        return 1;
    };
    let wait = |what: &str, secs: u64, ok: &dyn Fn() -> bool| -> bool {
        let t0 = std::time::Instant::now();
        let mut said = false;
        while !ok() {
            if t0.elapsed() > Duration::from_secs(secs) {
                return false;
            }
            if !said && t0.elapsed() > Duration::from_millis(700) {
                eprintln!("workflowlive: {what}…");
                said = true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    };
    let local_up = || launch::probe(&dir, Duration::from_millis(300)) == Probe::Ours;
    match if local_up() { Probe::Ours } else { launch::probe_tcp(port, Duration::from_millis(300)) } {
        Probe::Ours => {}
        Probe::Other => {
            eprintln!("workflowlive: port {port} is used by another program, not WorkFlow Live. Stop it or set WFL_PORT.");
            return 1;
        }
        Probe::Nothing => {
            if let Ok(exe) = std::env::current_exe() {
                launch::start_detached(&exe, &dir); // throttled; a concurrent start is just awaited
            }
            if !wait("starting the collector", 5, &local_up) {
                eprintln!("workflowlive: the collector did not start. Run `workflowlive serve` to see why.");
                return 1;
            }
        }
    }
    // A just-registered project appears after the collector's next rescan (≤10 s).
    let page = format!("/p/{}", entry.id);
    let has_page = || page_status(port, &format!("{page}/state")) == Some(200);
    if !wait("waiting for the collector to load this project", 15, &has_page) {
        eprintln!("workflowlive: the collector does not list {} yet.", entry.id);
        return 1;
    }
    let name = std::path::Path::new(&entry.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    println!("WorkFlow Live — {name}\nhttp://127.0.0.1:{port}{page}");
    0
}

/// HTTP status of a GET to the local collector.
fn page_status(port: u16, path: &str) -> Option<u16> {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(1000))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = [0u8; 32];
    let n = s.read(&mut buf).ok()?;
    std::str::from_utf8(&buf[..n]).ok()?.split_whitespace().nth(1)?.parse().ok()
}

async fn serve(args: &[String]) -> std::io::Result<()> {
    let (sources, port) = parse_args(args);
    let port = port.unwrap_or_else(config::port);
    let dir = config::data_dir();
    let token = config::ensure_token()?;
    // One collector per data directory: two would both append to the log, and one's checkpoint
    // would rotate the file under the other. The OS releases the lock when the process exits.
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock"))?;
    if lock.try_lock().is_err() {
        return Err(std::io::Error::other(format!(
            "another workflowlive is already running for {} — stop it first",
            dir.display()
        )));
    }
    let (mut state, rep) = Store::replay(&dir);
    let cleared = state.clear_unchecked_codex_agents();
    if !cleared.is_empty() {
        eprintln!("workflowlive: cleared {} Codex agent process association(s) recorded before WO-P13 (history kept): {}", cleared.len(), cleared.join(", "));
    }
    let log_max = std::env::var("WFL_LOG_MAX_BYTES").ok().and_then(|v| v.parse::<u64>().ok()).map(|v| v.max(4096)).unwrap_or(LOG_MAX_BYTES);
    let store = Store::open(&dir, log_max)?;
    let projects = sources.scan().unwrap_or_else(|e| {
        eprintln!("workflowlive: {e} — monitoring only explicit --project/--projects-root flags until it is fixed");
        Sources { registry: None, ..sources.clone() }.scan().unwrap_or_default()
    });
    // Retention needs to know which WOs are active, so prune after the backlog scan.
    state.prune(now_us(), SESSION_RETENTION_US, &view::Backlog(&projects));
    if projects.is_empty() {
        eprintln!("workflowlive: no projects enabled — run `wfl-hook install-claude <project-dir>` to enable one");
    }
    eprintln!(
        "workflowlive: replayed {} events ({} unreadable lines skipped, checkpoint: {}); {} project(s), {} active initiative(s)",
        rep.applied,
        rep.skipped_lines,
        rep.from_checkpoint,
        projects.len(),
        projects.iter().flat_map(|p| &p.initiatives).filter(|i| i.active).count()
    );
    let (tx, _) = broadcast::channel(16);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let app: Shared = Arc::new(App {
        state: Mutex::new(state),
        store: Mutex::new(store),
        projects: RwLock::new(Arc::new(projects)),
        tx,
        loss: RwLock::new(Arc::new(spool::load_stats(&dir))),
        data_dir: dir.clone(),
        token,
        port,
        shutdown: shutdown_rx,
    });

    // Backlog rescan: cheap stat/read of a few dozen files; broadcast only on change.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let sigs = |ps: &[Project]| -> std::collections::BTreeMap<String, String> {
                ps.iter().map(|p| (p.id.clone(), serde_json::to_string(p).unwrap_or_default())).collect()
            };
            let mut last = sigs(&app.projects.read().unwrap());
            // `WFL_TICK_MS` (≥100) shortens the rescan/drain interval for tests.
            let every = std::env::var("WFL_TICK_MS").ok().and_then(|v| v.parse::<u64>().ok()).map(|ms| Duration::from_millis(ms.max(100))).unwrap_or(RESCAN_EVERY);
            let mut tick = tokio::time::interval(every);
            let mut n: u64 = 0;
            let mut registry_error: Option<String> = None;
            loop {
                tick.tick().await; // the first tick is immediate: drain right at startup
                n += 1;
                drain_spool(&app);
                match sources.scan() {
                    Ok(fresh) => {
                        registry_error = None;
                        let now = sigs(&fresh);
                        if now != last {
                            *app.projects.write().unwrap() = Arc::new(fresh);
                            let ids: std::collections::BTreeSet<&String> = last.keys().chain(now.keys()).collect();
                            for id in ids {
                                if last.get(id) != now.get(id) {
                                    let _ = app.tx.send(Change::Project(id.clone()));
                                }
                            }
                            if !last.keys().eq(now.keys()) {
                                let _ = app.tx.send(Change::Overview);
                            }
                            last = now;
                        }
                    }
                    // A damaged registry never unregisters everything: keep the last good list.
                    Err(e) => {
                        if registry_error.as_deref() != Some(e.as_str()) {
                            eprintln!("workflowlive: {e} — keeping the last good project list");
                            registry_error = Some(e);
                        }
                    }
                }
                if n.is_multiple_of(360) {
                    let projects = app.projects.read().unwrap().clone();
                    app.state.lock().unwrap().prune(now_us(), SESSION_RETENTION_US, &view::Backlog(&projects));
                }
                reconcile_exited(&app);
            }
        });
    }

    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(|| async { asset(APP_JS, "text/javascript; charset=utf-8") }))
        .route("/app.css", get(|| async { asset(APP_CSS, "text/css; charset=utf-8") }))
        .route("/health", get(|| async { asset(workflowlive::launch::HEALTH_BODY, "text/plain; charset=utf-8") }))
        .route("/projects", get(get_overview))
        .route("/stream", get(overview_stream))
        .route("/p/{id}", get(project_page))
        .route("/p/{id}/state", get(get_project_state))
        .route("/p/{id}/stream", get(project_stream))
        .route("/p/{id}/history", get(get_history))
        .route("/p/{id}/retention", get(get_retention))
        .route("/events", post(post_event))
        .route("/assign", post(post_assign))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(app.clone());

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("workflowlive: http://127.0.0.1:{port}");

    // Hook ingestion over a Unix socket in the data dir (security, see `post_local_event`).
    // Only this user can create files in the (0700) data dir or connect to the (0600) socket,
    // so the socket's location authenticates the collector to hooks, and hooks need no token.
    let sock = workflowlive::launch::socket_path(&dir);
    {
        use std::os::unix::fs::PermissionsExt;
        config::secure_dir(&dir)?;
        let _ = std::fs::remove_file(&sock); // stale: we hold the single-instance lock
        let ul = tokio::net::UnixListener::bind(&sock)?;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
        let local = Router::new()
            .route("/health", get(|| async { asset(workflowlive::launch::HEALTH_BODY, "text/plain; charset=utf-8") }))
            .route("/events", post(post_local_event))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .with_state(app.clone());
        let mut stop = shutdown_tx.subscribe();
        tokio::spawn(async move {
            let _ = axum::serve(ul, local).with_graceful_shutdown(async move {
                let _ = stop.wait_for(|v| *v).await;
            }).await;
        });
    }
    let mut sig_rx = shutdown_tx.subscribe();
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = sig_rx.wait_for(|v| *v).await;
        })
        .into_future();
    let signal = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending().await } } => {}
        }
    };
    tokio::pin!(server);
    tokio::select! {
        r = &mut server => r?,
        _ = signal => {
            let _ = shutdown_tx.send(true); // ends SSE streams, stops accepting
            // Bounded: never hang on a client that keeps a connection open.
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut server).await;
        }
    }
    let st = app.state.lock().unwrap();
    let _ = app.store.lock().unwrap().checkpoint(&st);
    eprintln!("workflowlive: stopped (state checkpointed)");
    let _ = std::fs::remove_file(&sock);
    drop(lock);
    Ok(())
}

/// Replay events the hooks spooled while this collector was unreachable (WO-P5).
/// Each batch is applied, made durable in the event log, and only then acknowledged, so a crash
/// at any point replays the batch; event-id dedup makes that idempotent.
fn drain_spool(app: &App) {
    let dir = &app.data_dir;
    loop {
        let batch = match spool::take(dir) {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) => {
                eprintln!("workflowlive: spool: {e}");
                break;
            }
        };
        let (mut applied, mut failed) = (0usize, false);
        for e in batch.events.iter().cloned() {
            if matches!(e.kind, Kind::Assign { .. }) {
                // Same rule as POST /events: assignments only via /assign. Counted, not applied.
                let _ = spool::record_rejected(dir, &e, now_us());
                continue;
            }
            match ingest(app, e) {
                Ok(true) => applied += 1,
                Ok(false) => {}
                Err(_) => {
                    failed = true;
                    break;
                }
            }
        }
        if failed || app.store.lock().unwrap().sync().is_err() {
            eprintln!("workflowlive: spool: could not store a batch; it stays queued");
            break;
        }
        let total = batch.events.len();
        let unreadable = batch.unreadable;
        if let Err(e) = spool::ack(dir, batch, now_us()) {
            eprintln!("workflowlive: spool: ack failed ({e}); the batch will be replayed (deduplicated)");
            break;
        }
        eprintln!("workflowlive: recovered {applied} spooled event(s) ({} duplicate, {unreadable} unreadable)", total - applied);
    }
    // Loss counters can change from hooks at any time; republish when they did.
    let fresh = spool::load_stats(dir);
    let old = app.loss.read().unwrap().clone();
    if *old != fresh {
        // Ping only projects whose own counters changed (isolation: no cross-project signal).
        let mut ids: std::collections::BTreeSet<String> = fresh
            .projects
            .keys()
            .chain(old.projects.keys())
            .filter(|id| fresh.project(id) != old.project(id) && id.as_str() != spool::UNATTRIBUTED)
            .cloned()
            .collect();
        if fresh.project(spool::UNATTRIBUTED) != old.project(spool::UNATTRIBUTED) {
            ids.extend(app.projects.read().unwrap().iter().map(|p| p.id.clone())); // shown on every page
        }
        *app.loss.write().unwrap() = Arc::new(fresh);
        for id in ids {
            let _ = app.tx.send(Change::Project(id));
        }
        let _ = app.tx.send(Change::Overview);
    }
}

/// Lost-event reconciliation: when the agent process a session ran in has exited and no
/// `SessionEnd` arrived (e.g. async hooks killed at exit), record the end — with the reason —
/// so the session stops looking active. Tasks keep their last reported status; any still
/// "in progress" render as unknown. Completion is never inferred.
fn reconcile_exited(app: &App) {
    let gone = app.state.lock().unwrap().exited_agents(workflowlive::procinfo::alive);
    for (provider, sid, pid, start) in gone {
        let ts = now_us();
        let e = Event {
            v: CONTRACT_VERSION,
            event_id: format!("reconcile:{}:{sid}:{pid}-{start}", provider.as_str()),
            ts_us: ts,
            provider,
            session_id: sid,
            cwd: None,
            wo_env: None,
            agent_pid: None,
            agent_start: None,
            agent_checked: false,
            kind: Kind::SessionEnd { reason: Some("agent process exited; no SessionEnd received".into()) },
        };
        let _ = ingest(app, e);
    }
}

// ----- Request guards --------------------------------------------------------------------

fn err(code: StatusCode, msg: &'static str) -> Response {
    (code, msg).into_response()
}

/// Reject DNS-rebinding: Host must be our loopback address.
fn host_ok(h: &HeaderMap, port: u16) -> bool {
    let Some(host) = h.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// Browsers always send Origin on cross-site POSTs; hooks send none.
fn origin_ok(h: &HeaderMap, port: u16) -> bool {
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(o) => o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}"),
    }
}

fn token_ok(h: &HeaderMap, token: &str) -> bool {
    let Some(v) = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else { return false };
    let Some(given) = v.strip_prefix("Bearer ") else { return false };
    // Constant-time comparison.
    given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn guard_write(app: &App, h: &HeaderMap) -> Option<Response> {
    if !host_ok(h, app.port) {
        return Some(err(StatusCode::MISDIRECTED_REQUEST, "bad host"));
    }
    if !origin_ok(h, app.port) {
        return Some(err(StatusCode::FORBIDDEN, "bad origin"));
    }
    if !token_ok(h, &app.token) {
        return Some(err(StatusCode::UNAUTHORIZED, "bad token"));
    }
    None
}

fn secure_headers(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    );
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn asset(body: &'static str, ctype: &'static str) -> Response {
    secure_headers(([(header::CONTENT_TYPE, ctype)], body).into_response())
}

// ----- Handlers --------------------------------------------------------------------------

async fn index(Ax(app): Ax<Shared>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    // Same-origin policy prevents other sites from reading this page (and the token in it).
    let html = INDEX_HTML.replace("__WFL_TOKEN__", &app.token);
    secure_headers(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response())
}

/// The enabled project with this id, if any. Unknown ids never reveal which ids exist.
fn find_project(app: &App, id: &str) -> Option<Project> {
    app.projects.read().unwrap().iter().find(|p| p.id == id).cloned()
}

fn not_found() -> Response {
    err(StatusCode::NOT_FOUND, "unknown project")
}

async fn project_page(Ax(app): Ax<Shared>, AxPath(id): AxPath<String>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    if find_project(&app, &id).is_none() {
        return not_found();
    }
    index(Ax(app), h).await
}

/// Names and links of the enabled projects only — no session data.
async fn get_overview(Ax(app): Ax<Shared>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    let projects = app.projects.read().unwrap().clone();
    let v = {
        let st = app.state.lock().unwrap();
        view::overview(&projects, &st, &app.loss.read().unwrap(), now_us())
    };
    secure_headers(Json(v).into_response())
}

/// One project's view, built from that project alone: other projects' sessions can't appear.
async fn get_project_state(Ax(app): Ax<Shared>, AxPath(id): AxPath<String>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    let Some(p) = find_project(&app, &id) else { return not_found() };
    let v = {
        let st = app.state.lock().unwrap();
        view::project(&p, &st, &app.loss.read().unwrap(), now_us())
    };
    secure_headers(Json(v).into_response())
}

#[derive(serde::Deserialize)]
struct HistoryQ {
    wo: String,
    before: Option<u64>,
    limit: Option<usize>,
}

/// Older sessions of one WO, paginated by `before` (exclusive `last_seen_us`). Scoped like the
/// project page: a WO of another project is rejected.
async fn get_history(Ax(app): Ax<Shared>, AxPath(id): AxPath<String>, q: Result<Query<HistoryQ>, axum::extract::rejection::QueryRejection>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    let Some(p) = find_project(&app, &id) else { return not_found() };
    let Ok(Query(q)) = q else { return err(StatusCode::BAD_REQUEST, "need wo=") };
    let page = {
        let st = app.state.lock().unwrap();
        view::history(&p, &st, &app.loss.read().unwrap(), now_us(), &q.wo, q.before.unwrap_or(u64::MAX), q.limit.unwrap_or(20))
    };
    match page {
        Some(v) => secure_headers(Json(v).into_response()),
        None => err(StatusCode::UNPROCESSABLE_ENTITY, "not an active work order in this project"),
    }
}

/// Which of this project's sessions are held and which the session cap removed (verification).
async fn get_retention(Ax(app): Ax<Shared>, AxPath(id): AxPath<String>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    let Some(p) = find_project(&app, &id) else { return not_found() };
    let v = view::retention(&p, &app.state.lock().unwrap());
    secure_headers(Json(v).into_response())
}

/// SSE of data-free "changed" pings for one audience; ended by the shutdown flag so a
/// graceful stop never waits on browsers. A lagged receiver just triggers a refetch.
fn change_stream(app: &App, want: Change) -> Response {
    let changes = BroadcastStream::new(app.tx.subscribe()).filter_map(move |c| match c {
        Ok(c) if c == want => Some(true),
        Ok(_) => None,
        Err(_) => Some(true),
    });
    let stop = WatchStream::new(app.shutdown.clone()).filter(|v| *v).map(|_| false);
    let s = changes
        .merge(stop)
        .take_while(|keep| *keep)
        .map(|_| Ok::<_, std::convert::Infallible>(SseEvent::default().event("changed").data("1")));
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(20))).into_response()
}

async fn project_stream(Ax(app): Ax<Shared>, AxPath(id): AxPath<String>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    if find_project(&app, &id).is_none() {
        return not_found();
    }
    change_stream(&app, Change::Project(id))
}

async fn overview_stream(Ax(app): Ax<Shared>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    change_stream(&app, Change::Overview)
}

fn ingest(app: &App, e: Event) -> std::io::Result<bool> {
    let (applied, repo) = {
        let mut st = app.state.lock().unwrap();
        let applied = st.apply(&e);
        if applied {
            app.store.lock().unwrap().append(&e, &st)?;
        }
        let key = format!("{}:{}", e.provider.as_str(), e.session_id);
        (applied, st.sessions.get(&key).and_then(|s| s.repo.clone()))
    };
    // The hard session cap holds between the periodic prunes too.
    if applied && app.state.lock().unwrap().sessions.len() > workflowlive::state::Limits::from_env().hard {
        let projects = app.projects.read().unwrap().clone();
        app.state.lock().unwrap().prune(now_us(), SESSION_RETENTION_US, &view::Backlog(&projects));
    }
    // Notify only the project the session's own directory belongs to (none if unknown).
    if let (true, Some(repo)) = (applied, repo) {
        let _ = app.tx.send(Change::Project(registry::project_id(&repo)));
    }
    Ok(applied)
}

async fn post_event(Ax(app): Ax<Shared>, h: HeaderMap, body: Bytes) -> Response {
    if let Some(r) = guard_write(&app, &h) {
        return r;
    }
    accept_event(&app, &body)
}

/// `POST /events` on the Unix socket: the hooks' path. No token is involved — access is limited
/// by the socket's file permissions (owner only), so no credential can reach a foreign listener.
async fn post_local_event(Ax(app): Ax<Shared>, body: Bytes) -> Response {
    accept_event(&app, &body)
}

fn accept_event(app: &App, body: &[u8]) -> Response {
    let Ok(e) = serde_json::from_slice::<Event>(&body) else { return err(StatusCode::BAD_REQUEST, "bad event") };
    let e = match e.sanitize() {
        Ok(e) => e,
        Err(m) => return err(StatusCode::UNPROCESSABLE_ENTITY, m),
    };
    if matches!(e.kind, Kind::Assign { .. }) {
        return err(StatusCode::FORBIDDEN, "assignments only via /assign");
    }
    match ingest(app, e) {
        Ok(true) => StatusCode::ACCEPTED.into_response(),
        Ok(false) => StatusCode::OK.into_response(), // duplicate
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "store"),
    }
}

#[derive(serde::Deserialize)]
struct AssignReq {
    /// The project page the request comes from. Session and WO must both belong to it.
    project: String,
    session: String,
    wo: Option<String>,
    /// Start of the execution segment being corrected (WO-P11); absent = the first segment.
    #[serde(default)]
    segment: Option<u64>,
}

async fn post_assign(Ax(app): Ax<Shared>, h: HeaderMap, body: Bytes) -> Response {
    if let Some(r) = guard_write(&app, &h) {
        return r;
    }
    let Ok(req) = serde_json::from_slice::<AssignReq>(&body) else { return err(StatusCode::BAD_REQUEST, "bad request") };
    let Some((prov, sid)) = req.session.split_once(':') else { return err(StatusCode::BAD_REQUEST, "bad session") };
    let (Some(provider), true) = (Provider::parse(prov), valid_id(sid)) else {
        return err(StatusCode::BAD_REQUEST, "bad session");
    };
    let Some(project) = find_project(&app, &req.project) else { return not_found() };
    // A session of another (or no) project is reported exactly like a missing one.
    let (in_project, has_segment) = app.state.lock().unwrap().sessions.get(&req.session).map_or((false, false), |s| {
        let starts: Vec<u64> = s.segments().iter().map(|g| g.start).collect();
        (s.repo.as_deref() == Some(project.repo.as_str()), req.segment.is_none_or(|g| starts.contains(&g)))
    });
    if !in_project {
        return err(StatusCode::NOT_FOUND, "unknown session");
    }
    if !has_segment {
        return err(StatusCode::NOT_FOUND, "unknown segment");
    }
    if let Some(w) = &req.wo {
        let ok = WoKey::parse(w).is_some_and(|k| k.repo == project.repo && view::Backlog(std::slice::from_ref(&project)).exists(&k));
        if !ok {
            return err(StatusCode::UNPROCESSABLE_ENTITY, "not an active work order in this project");
        }
    }
    let ts = now_us();
    let e = Event {
        v: CONTRACT_VERSION,
        event_id: format!("assign:{sid}:{ts}"),
        ts_us: ts,
        provider,
        session_id: sid.to_string(),
        cwd: None,
        wo_env: None,
        agent_pid: None,
        agent_start: None,
        agent_checked: false,
        kind: Kind::Assign { wo: req.wo, segment: req.segment.filter(|g| *g != 0) },
    };
    match ingest(&app, e) {
        Ok(_) => StatusCode::ACCEPTED.into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "store"),
    }
}

// ----- Simulator -------------------------------------------------------------------------

fn sim(args: &[String]) {
    let mut cwd = None;
    let mut wo = None;
    let mut fast = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cwd" => cwd = it.next().cloned(),
            "--wo" => wo = it.next().cloned(),
            "--fast" => fast = true,
            _ => {}
        }
    }
    let cwd = cwd.unwrap_or_else(|| std::env::current_dir().unwrap().to_string_lossy().into_owned());
    let cwd = backlog::canonical(std::path::Path::new(&cwd));
    let Some(token) = config::read_token() else {
        eprintln!("sim: no token yet — start `workflowlive` first");
        std::process::exit(1);
    };
    let port = config::port();
    let sid = format!("sim-{}", now_us());
    let delay = Duration::from_millis(if fast { 40 } else { 1600 });
    let send = |kind: Kind| {
        let e = Event {
            v: CONTRACT_VERSION,
            event_id: format!("sim:{sid}:{}", now_us()),
            ts_us: now_us(),
            provider: Provider::Sim,
            session_id: sid.clone(),
            cwd: Some(cwd.clone()),
            wo_env: wo.clone(),
            agent_pid: None,
            agent_start: None,
            agent_checked: false,
            kind,
        };
        let code = client::post_json(port, "/events", &token, &serde_json::to_vec(&e).unwrap(), Duration::from_millis(500));
        eprintln!("sim: {:?} -> {code:?}", e.kind);
        std::thread::sleep(delay);
    };
    let up = |id: &str, subject: Option<&str>, st: TaskStatus| Kind::TaskUpsert {
        task_id: id.into(),
        subject: subject.map(Into::into),
        status: Some(st),
    };
    send(Kind::SessionStart);
    send(Kind::PromptSubmit);
    let plan = ["Prepare SQLite projection", "Implement Rust Parquet export", "Implement and execute tests", "Smoke test and produce evidence"];
    for (i, label) in plan.iter().enumerate() {
        send(up(&(i + 1).to_string(), Some(label), TaskStatus::Pending));
    }
    for i in 1..=plan.len() {
        let id = i.to_string();
        send(up(&id, None, TaskStatus::InProgress));
        send(Kind::Activity { tool: "Bash".into(), category: None });
        if i == 2 {
            // The agent discovers extra work: an inserted block.
            send(up("5", Some("Remediate schema migration"), TaskStatus::InProgress));
            send(up("5", None, TaskStatus::Completed));
        }
        send(up(&id, None, TaskStatus::Completed));
    }
    send(Kind::Stop { summary: None });
}
