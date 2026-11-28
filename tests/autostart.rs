//! WO-P6 acceptance with the real binaries: a SessionStart in an enabled project starts the
//! collector (once), without blocking the hook, never for unregistered projects, and the
//! collector survives its starter's process group.

mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    root: PathBuf,
    data: PathBuf,
    proj: PathBuf,
    id: String,
    port: u16,
}
impl Drop for Env {
    fn drop(&mut self) {
        for pid in collectors(&self.data) {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn setup(tag: &str, register: bool) -> Env {
    let root = std::env::temp_dir().join(format!("wfl-auto-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let proj = project(&root, "one");
    if register {
        workflowlive::registry::register(&data, &proj, 1).unwrap();
    }
    let id = workflowlive::registry::project_id(&proj.to_string_lossy());
    Env { root, data, proj, id, port: free_port() }
}

/// Run the real hook; returns how long it took.
fn hook(env: &Env, payload: &Value) -> Duration {
    let t0 = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wfl-hook"))
        .arg("claude")
        .env("WFL_DATA_DIR", &env.data)
        .env("WFL_PORT", env.port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let took = t0.elapsed();
    assert!(out.status.success() && out.stdout.is_empty(), "hook exits 0 and prints nothing");
    took
}

fn start_ev(env: &Env, sid: &str) -> Value {
    json!({"session_id":sid,"cwd":env.proj.to_string_lossy(),"hook_event_name":"SessionStart","source":"startup"})
}
fn task_ev(env: &Env, sid: &str, i: u32) -> Value {
    json!({"session_id":sid,"cwd":env.proj.to_string_lossy(),"hook_event_name":"PostToolUse","tool_name":"TaskCreate",
           "tool_use_id":format!("tu-{sid}-{i}"),"tool_response":{"task":{"id":i.to_string(),"subject":format!("Step {i}")}}})
}

fn up(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}
fn wait_until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn state(env: &Env) -> Value {
    let (code, body) = http(env.port, "GET", &format!("/p/{}/state", env.id), &[], "");
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}
fn all_sessions(v: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = v["unassigned"].as_array().unwrap().clone();
    for p in v["projects"].as_array().unwrap() {
        for i in p["initiatives"].as_array().unwrap() {
            for w in i["work_orders"].as_array().unwrap() {
                out.extend(w["sessions"].as_array().unwrap().iter().cloned());
            }
        }
    }
    out
}
fn log_ids(data: &Path) -> Vec<String> {
    std::fs::read_to_string(data.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| v["event_id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn parallel_session_starts_start_exactly_one_collector() {
    let env = setup("parallel", true);
    assert!(collectors(&env.data).is_empty() && !up(env.port));
    std::thread::scope(|s| {
        for n in 0..5 {
            let env = &env;
            s.spawn(move || hook(env, &start_ev(env, &format!("par{n}"))));
        }
    });
    wait_until("collector listening", 10, || up(env.port));
    std::thread::sleep(Duration::from_millis(800)); // let any losing starters exit
    assert_eq!(collectors(&env.data).len(), 1, "exactly one collector");
    wait_until("all 5 sessions shown", 10, || all_sessions(&state(&env)).len() == 5);
    let ids = log_ids(&env.data);
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (5, 5), "each SessionStart exactly once: {ids:?}");
}

#[test]
fn crashed_collector_is_restarted_and_nothing_is_lost() {
    let env = setup("crash", true);
    hook(&env, &start_ev(&env, "crash1"));
    wait_until("collector up", 10, || up(env.port));
    for i in 1..=3 {
        hook(&env, &task_ev(&env, "crash1", i)); // delivered live
    }
    let pid = collectors(&env.data)[0];
    Command::new("kill").arg("-9").arg(pid.to_string()).status().unwrap();
    wait_until("collector gone", 5, || !up(env.port));
    std::thread::sleep(Duration::from_millis(2_100)); // past the start backoff of the first start
    for i in 4..=6 {
        hook(&env, &task_ev(&env, "crash1", i)); // mid-session: spooled, and brings a collector back
    }
    wait_until("collector restarted by a failed delivery", 10, || up(env.port));
    hook(&env, &start_ev(&env, "crash2"));
    wait_until("both sessions complete", 10, || {
        let v = state(&env);
        let s = all_sessions(&v);
        s.len() == 2 && s.iter().any(|x| x["session_short"] == "crash1" && x["blocks"].as_array().unwrap().len() == 6)
    });
    let ids = log_ids(&env.data);
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (8, 8), "2 starts + 6 tasks, each exactly once: {ids:?}");
    assert_eq!(collectors(&env.data).len(), 1);
    assert!(all_sessions(&state(&env)).iter().all(|s| s.get("lost").is_none()), "nothing reported lost");
}

#[test]
fn hook_stays_fast_while_starting_and_running_collector() {
    let env = setup("latency", true);
    let mut times = vec![hook(&env, &start_ev(&env, "lat0"))]; // this one spawns
    wait_until("collector up", 10, || up(env.port));
    for n in 1..60 {
        times.push(hook(&env, &start_ev(&env, &format!("lat{n}"))));
    }
    times.sort();
    let p99 = times[(times.len() * 99) / 100 - 1];
    eprintln!("SessionStart hook: first (spawning) {:?}, median {:?}, p99 {:?}, max {:?}", times.iter().max(), times[times.len() / 2], p99, times.last());
    assert!(p99 <= Duration::from_millis(20), "p99 {p99:?}");
}

#[test]
fn unregistered_projects_never_start_a_collector() {
    let env = setup("unreg", false);
    hook(&env, &start_ev(&env, "u1"));
    hook(&env, &task_ev(&env, "u1", 1));
    std::thread::sleep(Duration::from_millis(1_000));
    assert!(collectors(&env.data).is_empty() && !up(env.port), "no collector for an unregistered project");
}

#[test]
fn collector_outlives_the_process_group_that_started_it() {
    let env = setup("outlive", true);
    let payload = env.root.join("start.json");
    std::fs::write(&payload, start_ev(&env, "out1").to_string()).unwrap();
    // A stand-in for the editor: its own process group runs the hook, then lingers.
    use std::os::unix::process::CommandExt;
    let mut editor = Command::new("bash")
        .arg("-c")
        .arg(format!("'{}' claude < '{}'; sleep 30", env!("CARGO_BIN_EXE_wfl-hook"), payload.display()))
        .env("WFL_DATA_DIR", &env.data)
        .env("WFL_PORT", env.port.to_string())
        .process_group(0)
        .spawn()
        .unwrap();
    wait_until("collector up", 10, || up(env.port));
    let pgid = editor.id();
    // The editor's whole group goes away (hang-up, then kill), as when VS Code quits.
    Command::new("kill").args(["-HUP", "--", &format!("-{pgid}")]).status().unwrap();
    Command::new("kill").args(["-KILL", "--", &format!("-{pgid}")]).status().unwrap();
    let _ = editor.wait();
    std::thread::sleep(Duration::from_millis(500));
    assert!(up(env.port), "collector survived its starter");
    let pid = collectors(&env.data)[0];
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
    assert_ne!(fields[3], pgid.to_string(), "collector is in its own session, not the editor's group");
    wait_until("session shown", 10, || all_sessions(&state(&env)).len() == 1);
}

#[test]
fn a_foreign_service_on_the_port_is_not_mistaken_for_the_collector() {
    use std::io::Read;
    let mut env = setup("foreign", true);
    // Something else holds the port and answers every request with 200 "hello".
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    env.port = l.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen2 = seen.clone();
    l.set_nonblocking(false).unwrap();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut c = c;
            let _ = c.set_read_timeout(Some(Duration::from_millis(200)));
            let mut b = vec![0u8; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            seen2.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).to_string());
            let _ = std::io::Write::write_all(&mut c, b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        }
    });
    hook(&env, &start_ev(&env, "foreign1"));
    std::thread::sleep(Duration::from_millis(500));
    let reqs = seen.lock().unwrap().clone();
    assert!(reqs.is_empty(), "hooks never talk to the TCP port at all: {reqs:?}");
    assert_eq!(workflowlive::launch::start_attempts(&env.data), 1, "a start was attempted (it cannot bind)");
    assert!(collectors(&env.data).is_empty(), "the started collector could not bind and exited");
    let spool = std::fs::read_to_string(env.data.join("spool.jsonl")).unwrap();
    assert!(spool.contains("foreign1"), "the event is kept for a real collector");
}

#[test]
fn start_throttle_holds_across_concurrent_hook_processes() {
    let env = setup("throttle", true);
    // 20 hook processes at once, all failing to deliver (no collector): one start attempt.
    std::thread::scope(|s| {
        for n in 0..20 {
            let env = &env;
            s.spawn(move || hook(env, &task_ev(env, "thr", n)));
        }
    });
    wait_until("collector up", 10, || up(env.port));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(workflowlive::launch::start_attempts(&env.data), 1, "one attempt across 20 concurrent hooks");
    assert_eq!(collectors(&env.data).len(), 1);
    wait_until("all 20 tasks shown", 15, || {
        all_sessions(&state(&env)).iter().any(|s| s["blocks"].as_array().is_some_and(|b| b.len() == 20))
    });
}

/// Security regression (review of P7): ordinary events and credentials must never reach a
/// foreign listener on the dashboard port — whether or not our collector runs.
#[test]
fn hooks_never_send_events_or_credentials_to_a_foreign_listener() {
    use std::io::Read;
    let mut env = setup("squat", true);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    env.port = l.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen2 = seen.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let _ = c.set_read_timeout(Some(Duration::from_millis(200)));
            let mut b = vec![0u8; 8192];
            let n = c.read(&mut b).unwrap_or(0);
            seen2.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).to_string());
            let _ = std::io::Write::write_all(&mut c, b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let token = "t0ken-must-never-leak-0123456789abcdef0123";
    std::fs::create_dir_all(&env.data).unwrap();
    std::fs::write(env.data.join("token"), token).unwrap();
    // 1. No collector (it can't bind the squatted port): a whole session of ordinary events.
    hook(&env, &start_ev(&env, "sq1"));
    for i in 1..=5 {
        hook(&env, &task_ev(&env, "sq1", i));
    }
    hook(&env, &json!({"session_id":"sq1","cwd":env.proj.to_string_lossy(),"hook_event_name":"Stop"}));
    // 2. Our collector on another port, hooks still configured with the squatted port.
    let real_port = free_port();
    let srv = Command::new(env!("CARGO_BIN_EXE_workflowlive"))
        .arg("serve")
        .env("WFL_DATA_DIR", &env.data)
        .env("WFL_PORT", real_port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_until("real collector up", 10, || up(real_port));
    for i in 6..=8 {
        hook(&env, &task_ev(&env, "sq1", i));
    }
    std::thread::sleep(Duration::from_millis(300));
    let reqs = seen.lock().unwrap().clone();
    assert!(reqs.is_empty(), "the foreign listener received nothing at all: {reqs:?}");
    // And the events were not lost: all 8 tasks reached our collector (spool + direct delivery).
    let real = Env { root: env.root.join("unused"), data: env.data.clone(), proj: env.proj.clone(), id: env.id.clone(), port: real_port };
    wait_until("all events at the real collector", 10, || {
        all_sessions(&state(&real)).iter().any(|s| s["blocks"].as_array().is_some_and(|b| b.len() == 8))
    });
    std::mem::forget(real); // shares env's data dir; env's Drop cleans up
    let mut srv = srv;
    let _ = srv.kill();
    let _ = srv.wait();
}
