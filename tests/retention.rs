//! WO-P9 remediation, end to end with the real binary: the session cap, kill -9 restarts and
//! log rotation never make a session silently disappear. Every session sent is either retained
//! or has an eviction record, and the project's counter matches.

mod common;
use common::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn start_limited(data: &Path, port: u16) -> Server {
    let child = Command::new(env!("CARGO_BIN_EXE_workflowlive"))
        .env("WFL_DATA_DIR", data)
        .env("WFL_PORT", port.to_string())
        .env("WFL_AUTOSTART", "0")
        .env("WFL_MAX_SESSIONS", "3")
        .env("WFL_HARD_MAX_SESSIONS", "4")
        .env("WFL_RECENT_PROTECTION_S", "3600")
        .env("WFL_LOG_MAX_BYTES", "4096")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(10), "server did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    let token = std::fs::read_to_string(data.join("token")).unwrap().trim().to_string();
    Server { child, port, token }
}

fn post(srv: &Server, id: &str, sid: &str, cwd: &Path, wo: Option<&str>, kind: &str) {
    let wo = wo.map(|w| format!(r#""wo_env":"{w}","#)).unwrap_or_default();
    let body = format!(
        r#"{{"v":1,"event_id":"{id}","ts_us":{ts},"provider":"claude","session_id":"{sid}","cwd":"{cwd}",{wo}{kind}}}"#,
        ts = workflowlive::now_us(),
        cwd = cwd.display()
    );
    let auth = format!("Bearer {}", srv.token);
    let (code, b) = http(srv.port, "POST", "/events", &[("Authorization", &auth), ("Content-Type", "application/json")], &body);
    assert!(code == 202 || code == 200, "event {id}: {code} {b}");
}

fn retention(srv: &Server, id: &str) -> serde_json::Value {
    let (code, body) = http(srv.port, "GET", &format!("/p/{id}/retention"), &[], "");
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// (retained, evicted) session ids; panics on a session that is neither.
fn classify(r: &serde_json::Value, sent: &[&str]) -> (Vec<String>, Vec<String>) {
    let keys = |v: &serde_json::Value, f: &str| -> Vec<String> {
        v.as_array().unwrap().iter().map(|e| (if f.is_empty() { e } else { &e[f] }).as_str().unwrap().trim_start_matches("claude:").to_string()).collect()
    };
    let retained = keys(&r["retained"], "");
    let evicted = keys(&r["evictions"], "key");
    for s in sent {
        assert!(retained.iter().any(|k| k == s) || evicted.iter().any(|k| k == s), "{s} is missing without explanation: {r}");
    }
    (retained, evicted)
}

#[test]
fn cap_restart_and_rotation_never_lose_a_session_silently() {
    let root = std::env::temp_dir().join(format!("wfl-ret-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let a = project(&root, "one");
    let b = project(&root, "two");
    workflowlive::registry::register(&data, &a, 1).unwrap();
    workflowlive::registry::register(&data, &b, 1).unwrap();
    let ida = workflowlive::registry::project_id(&a.to_string_lossy());
    let idb = workflowlive::registry::project_id(&b.to_string_lossy());
    let port = free_port();
    let mut srv = start_limited(&data, port);

    // Oldest first: one unassigned session, then three linked ones; all recent. With the other
    // project's session that is 6 > hard cap 4 (the cap is global) → the two oldest go at once
    // (the ingest path), each recorded and counted where it belongs.
    let sent = ["unlinked0", "linked1", "linked2", "linked3", "unlinked4"];
    for (i, sid) in sent.iter().enumerate() {
        let wo = sid.starts_with("linked").then_some("WO-B1");
        post(&srv, &format!("{sid}-start"), sid, &a, wo, r#""kind":"session_start""#);
        if i == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    post(&srv, "other-start", "otherproject", &b, None, r#""kind":"session_start""#);
    let r = retention(&srv, &ida);
    let (retained, evicted) = classify(&r, &sent);
    assert_eq!((retained.len(), evicted.clone()), (3, vec!["unlinked0".to_string(), "linked1".to_string()]), "{r}");
    assert_eq!(r["unassigned_removed"], 1);
    let (_, page) = http(port, "GET", &format!("/p/{ida}/state"), &[], "");
    assert!(page.contains(r#""unassigned_removed":1"#), "shown on the project page");
    assert!(page.contains(r#""removed_by_limit":1"#), "and the linked one on its WO");

    // Rotate the log (4 KiB) with more events, then kill -9 and restart: same evidence, counted once.
    for i in 0..40 {
        post(&srv, &format!("stop-{i}"), "linked3", &a, Some("WO-B1"), r#""kind":"stop""#);
    }
    assert!(data.join("events.prev.jsonl").exists(), "the log rotated");
    post(&srv, "end4", "unlinked4", &a, None, r#""kind":"session_end""#);
    srv.child.kill().unwrap(); // SIGKILL
    srv.child.wait().unwrap();
    drop(srv);
    let srv = start_limited(&data, port);
    let r2 = retention(&srv, &ida);
    let (retained2, evicted2) = classify(&r2, &sent);
    assert_eq!((retained2.len(), evicted2), (3, evicted), "{r2}");
    assert_eq!(r2["unassigned_removed"], 1, "durable and not double-counted: {r2}");
    assert!(retained2.iter().any(|k| k == "unlinked4"), "the just-ended session survives the restart");
    // Isolation: the other project's session is in neither list.
    assert!(!r2.to_string().contains("otherproject"));
    assert!(retention(&srv, &idb).to_string().contains("otherproject"));
    let _ = std::fs::remove_dir_all(&root);
}
