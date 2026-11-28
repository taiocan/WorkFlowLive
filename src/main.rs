//! `workflowlive` — local collector + dashboard on 127.0.0.1:8765.
//!
//!   workflowlive [serve] [--project PATH]... [--projects-root PATH] [--port N]
//!   workflowlive sim --cwd PATH [--wo WO-ID] [--fast]
//!   workflowlive scan [--project PATH]... [--projects-root PATH]

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State as Ax};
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
use workflowlive::{client, config, now_us, registry, view};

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

struct App {
    state: Mutex<State>,
    store: Mutex<Store>,
    projects: RwLock<Arc<Vec<Project>>>,
    tx: broadcast::Sender<()>,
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
    let cmd = args.first().map(String::as_str).unwrap_or("serve");
    let rest = if matches!(args.first().map(String::as_str), Some("serve" | "sim" | "scan")) { &args[1..] } else { &args[..] };
    match cmd {
        "sim" => sim(rest),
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
            println!("workflowlive [serve] [--project PATH]... [--projects-root PATH] [--port N]   (monitors registered projects plus these flags)\nworkflowlive sim --cwd PATH [--wo WO-ID] [--fast]\nworkflowlive scan [--project PATH]...")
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
    state.prune(now_us(), SESSION_RETENTION_US);
    let store = Store::open(&dir, LOG_MAX_BYTES)?;
    let projects = sources.scan().unwrap_or_else(|e| {
        eprintln!("workflowlive: {e} — monitoring only explicit --project/--projects-root flags until it is fixed");
        Sources { registry: None, ..sources.clone() }.scan().unwrap_or_default()
    });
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
        token,
        port,
        shutdown: shutdown_rx,
    });

    // Backlog rescan: cheap stat/read of a few dozen files; broadcast only on change.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let mut last = serde_json::to_string(&**app.projects.read().unwrap()).unwrap_or_default();
            let mut tick = tokio::time::interval(RESCAN_EVERY);
            let mut n: u64 = 0;
            let mut registry_error: Option<String> = None;
            loop {
                tick.tick().await;
                n += 1;
                match sources.scan() {
                    Ok(fresh) => {
                        registry_error = None;
                        let sig = serde_json::to_string(&fresh).unwrap_or_default();
                        if sig != last {
                            last = sig;
                            *app.projects.write().unwrap() = Arc::new(fresh);
                            let _ = app.tx.send(());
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
                    app.state.lock().unwrap().prune(now_us(), SESSION_RETENTION_US);
                }
                reconcile_exited(&app);
            }
        });
    }

    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(|| async { asset(APP_JS, "text/javascript; charset=utf-8") }))
        .route("/app.css", get(|| async { asset(APP_CSS, "text/css; charset=utf-8") }))
        .route("/state", get(get_state))
        .route("/stream", get(stream))
        .route("/events", post(post_event))
        .route("/assign", post(post_assign))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(app.clone());

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("workflowlive: http://127.0.0.1:{port}");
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
    drop(lock);
    Ok(())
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

async fn get_state(Ax(app): Ax<Shared>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    let projects = app.projects.read().unwrap().clone();
    let v = {
        let st = app.state.lock().unwrap();
        view::build(&projects, &st, now_us())
    };
    secure_headers(Json(v).into_response())
}

async fn stream(Ax(app): Ax<Shared>, h: HeaderMap) -> Response {
    if !host_ok(&h, app.port) {
        return err(StatusCode::MISDIRECTED_REQUEST, "bad host");
    }
    // Change notifications, ended by the shutdown flag so a graceful stop never waits on browsers.
    let changes = BroadcastStream::new(app.tx.subscribe()).map(|_| true);
    let stop = WatchStream::new(app.shutdown.clone()).filter(|v| *v).map(|_| false);
    let s = changes
        .merge(stop)
        .take_while(|keep| *keep)
        .map(|_| Ok::<_, std::convert::Infallible>(SseEvent::default().event("changed").data("1")));
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(20))).into_response()
}

fn ingest(app: &App, e: Event) -> std::io::Result<bool> {
    let applied = {
        let mut st = app.state.lock().unwrap();
        let applied = st.apply(&e);
        if applied {
            app.store.lock().unwrap().append(&e, &st)?;
        }
        applied
    };
    if applied {
        let _ = app.tx.send(());
    }
    Ok(applied)
}

async fn post_event(Ax(app): Ax<Shared>, h: HeaderMap, body: Bytes) -> Response {
    if let Some(r) = guard_write(&app, &h) {
        return r;
    }
    let Ok(e) = serde_json::from_slice::<Event>(&body) else { return err(StatusCode::BAD_REQUEST, "bad event") };
    let e = match e.sanitize() {
        Ok(e) => e,
        Err(m) => return err(StatusCode::UNPROCESSABLE_ENTITY, m),
    };
    if matches!(e.kind, Kind::Assign { .. }) {
        return err(StatusCode::FORBIDDEN, "assignments only via /assign");
    }
    match ingest(&app, e) {
        Ok(true) => StatusCode::ACCEPTED.into_response(),
        Ok(false) => StatusCode::OK.into_response(), // duplicate
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "store"),
    }
}

#[derive(serde::Deserialize)]
struct AssignReq {
    session: String,
    wo: Option<String>,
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
    if !app.state.lock().unwrap().sessions.contains_key(&req.session) {
        return err(StatusCode::NOT_FOUND, "unknown session");
    }
    if let Some(w) = &req.wo {
        let projects = app.projects.read().unwrap().clone();
        let ok = WoKey::parse(w).is_some_and(|k| view::Backlog(&projects).exists(&k));
        if !ok {
            return err(StatusCode::UNPROCESSABLE_ENTITY, "not an active work order");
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
        kind: Kind::Assign { wo: req.wo },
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
        send(Kind::Activity { tool: "Bash".into() });
        if i == 2 {
            // The agent discovers extra work: an inserted block.
            send(up("5", Some("Remediate schema migration"), TaskStatus::InProgress));
            send(up("5", None, TaskStatus::Completed));
        }
        send(up(&id, None, TaskStatus::Completed));
    }
    send(Kind::Stop);
}
