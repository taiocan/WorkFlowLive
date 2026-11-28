//! WO-P5 acceptance with the real `wfl-hook` and `workflowlive` binaries: a session recorded
//! while no collector runs is recovered completely; overflow and unreadable lines are counted
//! exactly and shown; a crash between applying and acknowledging a batch causes no duplicates
//! and no gaps; no raw payload ever reaches the spool.

mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn hook(data: &Path, port: u16, payload: &Value, extra_env: &[(&str, &str)]) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wfl-hook"));
    cmd.arg("claude")
        .env("WFL_DATA_DIR", data)
        .env("WFL_PORT", port.to_string())
        .env_remove("WFL_WORK_ORDER")
        // These tests control when a collector runs; auto-start (WO-P6) is tested separately.
        .env("WFL_AUTOSTART", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "hook always exits 0");
    assert!(out.stdout.is_empty(), "hook prints nothing");
}

fn session(sid: &str, cwd: &Path) -> Vec<Value> {
    let c = cwd.to_string_lossy();
    vec![
        json!({"session_id":sid,"cwd":c,"hook_event_name":"SessionStart","source":"startup"}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"UserPromptSubmit","prompt":"SECRET-PROMPT do WO-B1"}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskCreate","tool_use_id":format!("tu-{sid}-1"),
               "tool_input":{"subject":"Read WO-B1","description":"SECRET-DESCRIPTION"},
               "tool_response":{"task":{"id":"1","subject":"Read WO-B1","description":"SECRET-DESCRIPTION"}}}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskCreate","tool_use_id":format!("tu-{sid}-2"),
               "tool_input":{"subject":"Report gaps"},"tool_response":{"task":{"id":"2","subject":"Report gaps"}}}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskUpdate","tool_use_id":format!("tu-{sid}-3"),
               "tool_input":{"taskId":"1","status":"completed"},"tool_response":{"success":true}}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"Stop"}),
        json!({"session_id":sid,"cwd":c,"hook_event_name":"SessionEnd","reason":"prompt_input_exit"}),
    ]
}

fn setup(tag: &str) -> (PathBuf, PathBuf, PathBuf, String) {
    let root = std::env::temp_dir().join(format!("wfl-spool-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let p = project(&root, "one");
    workflowlive::registry::register(&data, &p, 1).unwrap();
    let id = workflowlive::registry::project_id(&p.to_string_lossy());
    (root, data, p, id)
}

fn spool_lines(data: &Path) -> Vec<String> {
    std::fs::read_to_string(data.join("spool.jsonl")).unwrap_or_default().lines().map(String::from).collect()
}

/// Poll the project state until `pred` holds.
fn wait_state(port: u16, id: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let t0 = Instant::now();
    loop {
        let (code, body) = http(port, "GET", &format!("/p/{id}/state"), &[], "");
        if code == 200 {
            let v: Value = serde_json::from_str(&body).unwrap();
            if pred(&v) {
                return v;
            }
        }
        assert!(t0.elapsed() < Duration::from_secs(15), "state never matched: {body}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sessions(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for p in v["projects"].as_array().unwrap() {
        for i in p["initiatives"].as_array().unwrap() {
            for w in i["work_orders"].as_array().unwrap() {
                out.extend(w["sessions"].as_array().unwrap().iter().cloned());
            }
        }
    }
    out.extend(v["unassigned"].as_array().unwrap().iter().cloned());
    out
}

fn find(v: &Value, short: &str) -> Option<Value> {
    sessions(v).into_iter().find(|s| s["session_short"] == short)
}

#[test]
fn session_recorded_while_collector_down_is_recovered_completely() {
    let (root, data, p, id) = setup("recover");
    let dead = free_port();
    for raw in session("recovered1", &p) {
        hook(&data, dead, &raw, &[("WFL_WORK_ORDER", "WO-B1")]);
    }
    let lines = spool_lines(&data);
    assert_eq!(lines.len(), 7, "every event kept while no collector ran (no token existed yet)");
    let text = lines.join("\n");
    assert!(!text.contains("SECRET"), "no prompt, description or other raw payload in the spool: {text}");
    // A torn line (e.g. disk full mid-write) is counted, never silently skipped.
    std::fs::OpenOptions::new().append(true).open(data.join("spool.jsonl")).unwrap().write_all(b"{\"v\":1,\"event_id\":\"tor").unwrap();

    let srv = start(&data);
    let v = wait_state(srv.port, &id, |v| find(v, "recovere").is_some_and(|s| s["liveness"] == "ended"));
    let s = find(&v, "recovere").unwrap();
    let blocks: Vec<(String, String)> =
        s["blocks"].as_array().unwrap().iter().map(|b| (b["label"].as_str().unwrap().into(), b["status"].as_str().unwrap().into())).collect();
    assert_eq!(blocks, [("Read WO-B1".into(), "completed".into()), ("Report gaps".into(), "pending".into())]);
    assert_eq!(s["assoc_source"], "env");
    assert!(s.get("lost").is_none(), "this session lost nothing: {s}");
    assert_eq!(v["projects"][0]["unattributed_lost"], 1, "the torn line is reported");
    assert!(!data.join("spool.jsonl").exists() && !data.join("spool.draining").exists(), "acknowledged");
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn overflow_is_counted_exactly_and_shown_on_the_session() {
    let (root, data, p, id) = setup("overflow");
    let dead = free_port();
    let cap = [("WFL_SPOOL_MAX_BYTES", "4096")];
    let c = p.to_string_lossy();
    let sent = 60;
    hook(&data, dead, &json!({"session_id":"overflow1","cwd":c,"hook_event_name":"SessionStart"}), &cap);
    for i in 0..sent {
        hook(&data, dead, &json!({"session_id":"overflow1","cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskCreate",
            "tool_use_id":format!("tu-{i}"),"tool_response":{"task":{"id":i.to_string(),"subject":format!("Step {i}")}}}), &cap);
    }
    let kept = spool_lines(&data).len();
    let size = std::fs::metadata(data.join("spool.jsonl")).unwrap().len();
    assert!(size <= 4096, "spool bounded: {size}");
    let dropped = (sent + 1 - kept) as u64;
    assert!(dropped > 0);
    let stats = workflowlive::spool::load_stats(&data);
    assert_eq!(stats.session("claude:overflow1").unwrap().overflow, dropped, "every drop counted");

    let srv = start(&data);
    let v = wait_state(srv.port, &id, |v| find(v, "overflow").is_some());
    let s = find(&v, "overflow").unwrap();
    assert_eq!(s["lost"]["overflow"], dropped, "{s}");
    assert_eq!(v["projects"][0]["lost"]["overflow"], dropped);
    assert_eq!(s["blocks"].as_array().unwrap().len(), kept - usize::from(dropped == 0), "the newest steps survived");
    assert_eq!(s["blocks"][0]["label"], format!("Step {}", sent - (s["blocks"].as_array().unwrap().len())), "oldest were dropped");
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn crash_between_apply_and_ack_replays_without_duplicates_or_gaps() {
    let (root, data, p, id) = setup("crash");
    let dead = free_port();
    for raw in session("crashed1", &p) {
        hook(&data, dead, &raw, &[]);
    }
    // Simulate the crash point: the collector took the batch and had already stored the first
    // 4 events in its log, then died before acknowledging.
    let lines = spool_lines(&data);
    std::fs::rename(data.join("spool.jsonl"), data.join("spool.draining")).unwrap();
    std::fs::write(data.join("events.jsonl"), lines[..4].join("\n") + "\n").unwrap();
    // And a new event arrived in a fresh spool meanwhile.
    hook(&data, dead, &json!({"session_id":"crashed2","cwd":p.to_string_lossy(),"hook_event_name":"SessionStart"}), &[]);

    let srv = start(&data);
    let v = wait_state(srv.port, &id, |v| find(v, "crashed1").is_some_and(|s| s["liveness"] == "ended") && find(v, "crashed2").is_some());
    let s = find(&v, "crashed1").unwrap();
    assert_eq!(s["blocks"].as_array().unwrap().len(), 2);
    drop(srv);
    // Every event id is in the log exactly once.
    let log = std::fs::read_to_string(data.join("events.jsonl")).unwrap();
    let ids: Vec<String> = log.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["event_id"].as_str().unwrap().to_string()).collect();
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!(ids.len(), unique.len(), "no duplicates: {ids:?}");
    assert_eq!(ids.len(), 8, "7 + 1 events, no gaps");
    assert!(!data.join("spool.draining").exists() && !data.join("spool.jsonl").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rejected_events_are_counted_not_spooled() {
    let (root, data, p, id) = setup("reject");
    // Stand in for a collector that refuses every event (422) on the hooks' Unix socket.
    std::fs::create_dir_all(&data).unwrap();
    let l = std::os::unix::net::UnixListener::bind(workflowlive::launch::socket_path(&data)).unwrap();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut b = [0u8; 4096];
            let _ = std::io::Read::read(&mut c, &mut b);
            let _ = c.write_all(b"HTTP/1.1 422 Unprocessable Entity\r\nContent-Length: 0\r\n\r\n");
        }
    });
    // (Not a SessionStart: in an enabled project that one is spooled before posting — WO-P6.)
    hook(&data, free_port(), &json!({"session_id":"rejected1","cwd":p.to_string_lossy(),"hook_event_name":"Stop"}), &[]);
    assert!(spool_lines(&data).is_empty(), "refused events are not retried");
    assert_eq!(workflowlive::spool::load_stats(&data).project(&id).rejected, 1);
    assert_eq!(workflowlive::spool::load_stats(&data).session("claude:rejected1").unwrap().rejected, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn real_hooks_racing_a_draining_collector_lose_nothing() {
    let (root, data, p, id) = setup("race");
    let port = free_port();
    let dead = free_port();
    // Collector draining every 100 ms; its stderr reports each recovered batch.
    let log = root.join("collector.log");
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_workflowlive"))
        .env("WFL_DATA_DIR", &data)
        .env("WFL_PORT", port.to_string())
        .env("WFL_TICK_MS", "100")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let srv = Server { child, port, token: String::new() };
    let t0 = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    // Hide the collector's ingestion socket (it keeps listening on the renamed path): hooks can't
    // deliver, so all 8 × 100 real hook processes spool into the dir the collector is draining.
    let sock = workflowlive::launch::socket_path(&data);
    std::fs::rename(&sock, data.join("hidden.sock")).unwrap();
    let (writers, per) = (8, 100);
    std::thread::scope(|s| {
        for w in 0..writers {
            let (data, p) = (&data, &p);
            s.spawn(move || {
                for i in 0..per {
                    hook(data, dead, &json!({"session_id":format!("race{w}"),"cwd":p.to_string_lossy(),"hook_event_name":"PostToolUse",
                        "tool_name":"TaskCreate","tool_use_id":format!("tu-{w}-{i}"),"tool_response":{"task":{"id":i.to_string(),"subject":format!("S{i}")}}}), &[]);
                }
            });
        }
    });
    let v = wait_state(srv.port, &id, |v| (0..writers).all(|w| find(v, &format!("race{w}")).is_some_and(|s| s["blocks"].as_array().unwrap().len() == per)));
    assert!(sessions(&v).iter().all(|s| s.get("lost").is_none()), "no losses recorded");
    let t0 = Instant::now();
    while data.join("spool.jsonl").exists() || data.join("spool.draining").exists() {
        assert!(t0.elapsed() < Duration::from_secs(5), "spool never fully drained");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(srv);
    let ids: Vec<String> = std::fs::read_to_string(data.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["event_id"].as_str().unwrap().to_string())
        .collect();
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (writers * per, writers * per), "every event exactly once in the log");
    assert_eq!(workflowlive::spool::load_stats(&data), Default::default());
    let drains = std::fs::read_to_string(&log).unwrap().matches("recovered").count();
    assert!(drains >= 5, "drains interleaved with the writers: only {drains}");
    eprintln!("race: {} events, {drains} drains while writing", ids.len());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn first_spooled_event_makes_a_loose_data_dir_private() {
    use std::os::unix::fs::PermissionsExt;
    let (root, data, p, _) = setup("perms"); // registering created the dir
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o775)).unwrap();
    hook(&data, free_port(), &json!({"session_id":"perm1","cwd":p.to_string_lossy(),"hook_event_name":"Stop"}), &[]);
    let mode = |f: &Path| std::fs::metadata(f).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data), 0o700, "tightened before the first spool write, no collector involved");
    assert_eq!(mode(&data.join("spool.jsonl")), 0o600);
    // A brand-new data dir created by the hook is private from the start.
    let fresh = root.join("fresh/data");
    hook(&fresh, free_port(), &json!({"session_id":"perm2","cwd":p.to_string_lossy(),"hook_event_name":"Stop"}), &[]);
    assert_eq!(mode(&fresh), 0o700);
    assert!(!data.join("collector.sock").exists() && !data.join("token").exists(), "no collector ever ran");
    let _ = std::fs::remove_dir_all(&root);
}
