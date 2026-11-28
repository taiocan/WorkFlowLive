//! WO-P4 acceptance: two registered projects, real `workflowlive` binary, real HTTP.
//! Neither project's state or SSE stream may contain the other's session ids, labels or pings,
//! and cross-project assignment is rejected server-side.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    port: u16,
    token: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), t).unwrap();
        }
    }
}

/// A git repo with the EvidenceAtlas fixture backlog (so both projects have WO-B1).
fn project(root: &Path, parent: &str) -> PathBuf {
    let d = root.join(parent).join("app"); // same basename on purpose
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/EvidenceAtlas"), &d);
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::canonicalize(d).unwrap()
}

fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (code, body)
}

fn start(data: &Path) -> Server {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = Command::new(env!("CARGO_BIN_EXE_workflowlive"))
        .env("WFL_DATA_DIR", data)
        .env("WFL_PORT", port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(10), "server did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    let token = std::fs::read_to_string(data.join("token")).unwrap().trim().to_string();
    Server { child, port, token }
}

fn post_event(srv: &Server, id: &str, sid: &str, cwd: &Path, kind: &str) {
    let body = format!(
        r#"{{"v":1,"event_id":"{id}","ts_us":{ts},"provider":"claude","session_id":"{sid}","cwd":"{cwd}","wo_env":"WO-B1",{kind}}}"#,
        ts = workflowlive::now_us(),
        cwd = cwd.display()
    );
    let auth = format!("Bearer {}", srv.token);
    let (code, _) = http(srv.port, "POST", "/events", &[("Authorization", &auth), ("Content-Type", "application/json")], &body);
    assert_eq!(code, 202, "event {id} accepted");
}

/// Open an SSE stream and report whether a `changed` ping arrives within `wait`.
fn sse_ping(port: u16, path: &str, trigger: impl FnOnce(), wait: Duration) -> bool {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let mut buf = Vec::new();
    // Wait for the response headers so the subscription exists before triggering.
    let t0 = Instant::now();
    while !String::from_utf8_lossy(&buf).contains("\r\n\r\n") && t0.elapsed() < Duration::from_secs(3) {
        let mut b = [0u8; 1024];
        if let Ok(n) = s.read(&mut b) {
            buf.extend_from_slice(&b[..n]);
        }
    }
    let head_len = buf.len();
    trigger();
    let t0 = Instant::now();
    while t0.elapsed() < wait {
        let mut b = [0u8; 1024];
        if let Ok(n) = s.read(&mut b) {
            buf.extend_from_slice(&b[..n]);
        }
        if String::from_utf8_lossy(&buf[head_len..]).contains("event: changed") {
            return true;
        }
    }
    false
}

#[test]
fn two_projects_are_isolated_end_to_end() {
    let root = std::env::temp_dir().join(format!("wfl-iso-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let a = project(&root, "one");
    let b = project(&root, "two");
    workflowlive::registry::register(&data, &a, 1).unwrap();
    workflowlive::registry::register(&data, &b, 1).unwrap();
    let ida = workflowlive::registry::project_id(&a.to_string_lossy());
    let idb = workflowlive::registry::project_id(&b.to_string_lossy());
    assert_ne!(ida, idb);
    let srv = start(&data);

    let task = |label: &str| format!(r#""kind":"task_upsert","task_id":"1","subject":"{label}","status":"in_progress""#);
    post_event(&srv, "a1", "alphasession", &a, r#""kind":"session_start""#);
    post_event(&srv, "a2", "alphasession", &a, &task("ALPHA-ONLY-LABEL"));
    post_event(&srv, "b1", "bravosession", &b, r#""kind":"session_start""#);
    post_event(&srv, "b2", "bravosession", &b, &task("BRAVO-ONLY-LABEL"));

    // 1. State: each project sees only its own session and labels, though both have WO-B1.
    let (code, sa) = http(srv.port, "GET", &format!("/p/{ida}/state"), &[], "");
    assert_eq!(code, 200);
    let (_, sb) = http(srv.port, "GET", &format!("/p/{idb}/state"), &[], "");
    assert!(sa.contains("alphases") && sa.contains("ALPHA-ONLY-LABEL"), "{sa}");
    assert!(!sa.contains("bravo") && !sa.contains("BRAVO") && !sa.contains(&idb), "A leaks B: {sa}");
    assert!(sb.contains("bravoses") && sb.contains("BRAVO-ONLY-LABEL"));
    assert!(!sb.contains("alpha") && !sb.contains("ALPHA") && !sb.contains(&ida), "B leaks A: {sb}");
    assert!(!sa.contains("unregistered_sessions"), "no cross-project counts on a project page");

    // 2. Overview: names and links only, no session data. Global /state is gone.
    let (_, ov) = http(srv.port, "GET", "/projects", &[], "");
    assert!(ov.contains(&ida) && ov.contains(&idb));
    assert!(!ov.contains("alpha") && !ov.contains("bravo") && !ov.contains("LABEL"), "{ov}");
    assert_eq!(http(srv.port, "GET", "/state", &[], "").0, 404);

    // 3. Unknown project: 404 without listing projects.
    for path in ["/p/nope-00000000", "/p/nope-00000000/state", "/p/nope-00000000/stream"] {
        let (code, body) = http(srv.port, "GET", path, &[], "");
        assert_eq!(code, 404, "{path}");
        assert!(!body.contains(&ida) && !body.contains("app"), "{body}");
    }
    assert_eq!(http(srv.port, "GET", &format!("/p/{ida}"), &[], "").0, 200);

    // 4. SSE: B's activity never pings A's stream; A's own does.
    let port = srv.port;
    let n = std::cell::Cell::new(0);
    let other = || {
        n.set(n.get() + 1);
        post_event(&srv, &format!("b-ping-{}", n.get()), "bravosession", &b, r#""kind":"stop""#)
    };
    assert!(!sse_ping(port, &format!("/p/{ida}/stream"), other, Duration::from_millis(800)), "A's stream pinged by B");
    assert!(!sse_ping(port, "/stream", other, Duration::from_millis(500)), "overview stream pinged by session activity");
    assert!(
        sse_ping(port, &format!("/p/{ida}/stream"), || post_event(&srv, "a-ping", "alphasession", &a, r#""kind":"stop""#), Duration::from_secs(3)),
        "A's own activity pings A"
    );

    // 5. Assignment is scoped to the page's project.
    let auth = format!("Bearer {}", srv.token);
    let hdr = [("Authorization", auth.as_str()), ("Content-Type", "application/json")];
    let wo_a = format!("{}::BASELINE::WO-A1", a.display());
    let wo_b = format!("{}::BASELINE::WO-A1", b.display());
    let assign = |project: &str, session: &str, wo: &str| {
        http(port, "POST", "/assign", &hdr, &format!(r#"{{"project":"{project}","session":"{session}","wo":"{wo}"}}"#)).0
    };
    assert_eq!(assign(&ida, "claude:bravosession", &wo_a), 404, "B's session via A's page");
    assert_eq!(assign(&idb, "claude:bravosession", &wo_a), 422, "B's session to A's WO");
    assert_eq!(assign("nope-00000000", "claude:bravosession", &wo_b), 404);
    let (_, before) = http(port, "GET", &format!("/p/{ida}/state"), &[], "");
    assert!(!before.contains("bravo"), "rejected assignments changed nothing");
    assert_eq!(assign(&idb, "claude:bravosession", &wo_b), 202, "own project works");
    let (_, after) = http(port, "GET", &format!("/p/{idb}/state"), &[], "");
    assert!(after.contains("\"assoc_source\":\"manual\""), "{after}");

    // 6. History is scoped the same way.
    let enc = |k: &str| k.replace('/', "%2F").replace(':', "%3A");
    let wo_b1_a = format!("{}::BASELINE::WO-B1", a.display());
    let wo_b1_b = format!("{}::BASELINE::WO-B1", b.display());
    let (code, ha) = http(port, "GET", &format!("/p/{ida}/history?wo={}", enc(&wo_b1_a)), &[], "");
    assert_eq!(code, 200, "{ha}");
    assert!(ha.contains("alphases") && !ha.contains("bravo") && !ha.contains("BRAVO"), "{ha}");
    assert_eq!(http(port, "GET", &format!("/p/{ida}/history?wo={}", enc(&wo_b1_b)), &[], "").0, 422, "B's WO via A");
    assert_eq!(http(port, "GET", &format!("/p/nope-00000000/history?wo={}", enc(&wo_b1_b)), &[], "").0, 404);
    assert_eq!(http(port, "GET", &format!("/p/{ida}/history"), &[], "").0, 400);

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}
