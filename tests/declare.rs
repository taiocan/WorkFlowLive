//! WO-P11 acceptance through the real hook and collector: `wfl wo` observed in a Claude Bash
//! call splits the session by time; nothing of the command is stored; Assign acts per segment.

mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn hook(data: &Path, payload: Value, wo_env: Option<&str>) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wfl-hook"));
    c.arg("claude").env("WFL_DATA_DIR", data).env("WFL_AUTOSTART", "0").env_remove("WFL_WORK_ORDER");
    if let Some(w) = wo_env {
        c.env("WFL_WORK_ORDER", w);
    }
    let mut ch = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    ch.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = ch.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
}

fn wo_row<'a>(v: &'a Value, wo: &str) -> &'a Value {
    v["projects"][0]["initiatives"].as_array().unwrap().iter().flat_map(|i| i["work_orders"].as_array().unwrap()).find(|w| w["id"] == wo).unwrap()
}
fn blocks(s: &Value) -> Vec<String> {
    s["blocks"].as_array().unwrap().iter().map(|b| format!("{}:{}", b["label"].as_str().unwrap(), b["status"].as_str().unwrap())).collect()
}

#[test]
fn wfl_wo_in_a_claude_bash_call_splits_the_session_by_time() {
    let root = std::env::temp_dir().join(format!("wfl-declare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let p = project(&root, "one");
    let (entry, _) = workflowlive::registry::register(&data, &p, 1).unwrap();
    let srv = start(&data);
    let c = p.to_string_lossy().to_string();
    let base = |ev: &str| json!({"session_id":"split-session-1","cwd":c,"hook_event_name":ev});
    let task_create = |id: &str, label: &str| {
        json!({"session_id":"split-session-1","cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskCreate","tool_use_id":format!("tc-{id}"),
               "tool_input":{"subject":label},"tool_response":{"task":{"id":id,"subject":label}}})
    };
    let update = |id: &str, st: &str, n: &str| {
        json!({"session_id":"split-session-1","cwd":c,"hook_event_name":"PostToolUse","tool_name":"TaskUpdate","tool_use_id":format!("tu-{n}"),
               "tool_input":{"taskId":id,"status":st},"tool_response":{"success":true}})
    };
    hook(&data, base("SessionStart"), Some("WO-B1"));
    hook(&data, task_create("1", "Read acquisition"), Some("WO-B1"));
    hook(&data, update("1", "completed", "a"), Some("WO-B1"));
    hook(&data, task_create("2", "Draft sources"), Some("WO-B1"));
    std::thread::sleep(Duration::from_millis(5));
    hook(&data, json!({"session_id":"split-session-1","cwd":c,"hook_event_name":"PostToolUse","tool_name":"Bash","tool_use_id":"bash-1",
                        "tool_input":{"command":"wfl wo WO-A3 && echo SECRET-COMMAND-TEXT"},"tool_response":{"stdout":"SECRET-OUTPUT"}}), Some("WO-B1"));
    std::thread::sleep(Duration::from_millis(5));
    hook(&data, task_create("3", "Inspect snapshot"), Some("WO-B1"));
    hook(&data, update("2", "completed", "b"), Some("WO-B1")); // late update to a WO-B1 task

    let t0 = Instant::now();
    let v = loop {
        let (_, body) = http(srv.port, "GET", &format!("/p/{}/state", entry.id), &[], "");
        let v: Value = serde_json::from_str(&body).unwrap();
        if wo_row(&v, "WO-A3")["sessions"].as_array().is_some_and(|s| !s.is_empty()) && blocks(&wo_row(&v, "WO-B1")["sessions"][0]).len() == 2 {
            break v;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "{body}");
        std::thread::sleep(Duration::from_millis(100));
    };
    let b1 = &wo_row(&v, "WO-B1")["sessions"][0];
    let a3 = &wo_row(&v, "WO-A3")["sessions"][0];
    assert_eq!(blocks(b1), ["Read acquisition:completed", "Draft sources:completed"], "late update stayed with WO-B1");
    assert_eq!(b1["assoc_source"], "env");
    assert_eq!(b1["segment"]["ended_by"], "switched to WO-A3");
    assert!(b1["segment"]["end_us"].is_u64());
    assert_eq!(blocks(a3), ["Inspect snapshot:pending"]);
    assert_eq!(a3["assoc_source"], "agent");
    assert_eq!(a3["segment"]["started_by"], "agent declared WO-A3");
    assert!(a3["segment"]["end_us"].is_null());

    // Nothing of the command or its output is stored.
    let stored = std::fs::read_to_string(data.join("events.jsonl")).unwrap();
    assert!(stored.contains("\"declare_wo\"") && !stored.contains("SECRET"), "{stored}");

    // Assign acts on one segment; an unknown segment is refused.
    let auth = format!("Bearer {}", srv.token);
    let hdr = [("Authorization", auth.as_str()), ("Content-Type", "application/json")];
    let seg = a3["segment_start"].as_u64().unwrap();
    let wo_b1 = wo_row(&v, "WO-B1")["key"].as_str().unwrap().to_string();
    let req = |segment: u64| format!(r#"{{"project":"{}","session":"claude:split-session-1","wo":"{wo_b1}","segment":{segment}}}"#, entry.id);
    assert_eq!(http(srv.port, "POST", "/assign", &hdr, &req(seg + 1)).0, 404, "unknown segment");
    assert_eq!(http(srv.port, "POST", "/assign", &hdr, &req(seg)).0, 202);
    let (_, body) = http(srv.port, "GET", &format!("/p/{}/state", entry.id), &[], "");
    let v: Value = serde_json::from_str(&body).unwrap();
    let b1_rows: Vec<String> = wo_row(&v, "WO-B1")["sessions"].as_array().unwrap().iter().map(|s| s["assoc_source"].as_str().unwrap().to_string()).collect();
    assert_eq!(b1_rows, ["manual", "env"], "the corrected segment joined WO-B1; the first is unchanged");
    assert!(wo_row(&v, "WO-A3")["sessions"].as_array().unwrap().is_empty());
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}
