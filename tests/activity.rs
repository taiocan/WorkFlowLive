//! WO-P14 through the real hook and collector: tool calls become observed counts and the
//! agent's closing message a bounded summary; no command, prompt, output or rest of the message
//! is kept anywhere.

mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn hook(data: &Path, agent: &str, payload: Value) -> Duration {
    let t = Instant::now();
    let mut ch = Command::new(env!("CARGO_BIN_EXE_wfl-hook"))
        .arg(agent)
        .env("WFL_DATA_DIR", data)
        .env("WFL_AUTOSTART", "0")
        .env("WFL_WORK_ORDER", "WO-B1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = ch.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty());
    t.elapsed()
}

#[test]
fn tool_calls_become_counts_and_the_closing_message_a_bounded_summary() {
    let root = std::env::temp_dir().join(format!("wfl-activity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let p = project(&root, "one");
    let (entry, _) = workflowlive::registry::register(&data, &p, 1).unwrap();
    let srv = start(&data);
    let c = p.to_string_lossy().to_string();
    let mut slowest = Duration::ZERO;
    let mut send = |agent: &str, payload: Value| slowest = slowest.max(hook(&data, agent, payload));
    let post = |sid: &str, i: usize, tool: &str, input: Value| {
        json!({"session_id":sid,"cwd":c,"hook_event_name":"PostToolUse","tool_name":tool,"tool_use_id":format!("{sid}-{i}"),
               "tool_input":input,"tool_response":"SECRET-OUTPUT"})
    };
    // Codex: shell commands and a patch.
    let cx = "codex-session-1";
    send("codex", json!({"session_id":cx,"cwd":c,"hook_event_name":"SessionStart"}));
    send("codex", json!({"session_id":cx,"cwd":c,"hook_event_name":"UserPromptSubmit","prompt":"PRIVATE-PROMPT"}));
    send("codex", post(cx, 1, "Bash", json!({"command":"rg -n SECRET-PATTERN src"})));
    send("codex", post(cx, 2, "apply_patch", json!({"command":"*** Begin Patch\n+SECRET-CONTENT"})));
    send("codex", post(cx, 3, "Bash", json!({"command":"cargo test -q SECRET-TEST 2>&1 | tail -20"})));
    send("codex", post(cx, 4, "Bash", json!({"command":"python3 tools/SECRET-SCRIPT.py"})));
    send("codex", json!({"session_id":cx,"cwd":c,"hook_event_name":"Stop",
        "last_assistant_message":"All 90 tests passed.\n\nSECRET-DETAIL in the second paragraph."}));
    // Claude: native file tools.
    let cl = "claude-session-1";
    send("claude", json!({"session_id":cl,"cwd":c,"hook_event_name":"SessionStart"}));
    send("claude", post(cl, 1, "Read", json!({"file_path":"/x/SECRET-FILE.rs"})));
    send("claude", post(cl, 2, "Grep", json!({"pattern":"SECRET-PATTERN"})));
    send("claude", post(cl, 3, "Edit", json!({"file_path":"/x/SECRET-FILE.rs","old_string":"SECRET-A","new_string":"SECRET-B"})));
    send("claude", post(cl, 4, "Bash", json!({"command":"git commit -m SECRET-MESSAGE"})));

    let t0 = Instant::now();
    let (codex, claude) = loop {
        let (_, body) = http(srv.port, "GET", &format!("/p/{}/state", entry.id), &[], "");
        let v: Value = serde_json::from_str(&body).unwrap();
        let all: Vec<Value> = v["projects"][0]["initiatives"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|i| i["work_orders"].as_array().unwrap().clone())
            .flat_map(|w| w["sessions"].as_array().unwrap().clone())
            .chain(v["unassigned"].as_array().cloned().unwrap_or_default().into_iter().flat_map(|u| u["sessions"].as_array().cloned().unwrap_or_default()))
            .collect();
        let find = |sid: &str| all.iter().find(|s| s["key"].as_str().is_some_and(|k| k.ends_with(sid))).cloned();
        if let (Some(a), Some(b)) = (find(cx), find(cl)) {
            if a["summary"].is_object() && b["observed"]["git"] == 1 {
                break (a, b);
            }
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "{body}");
        std::thread::sleep(Duration::from_millis(100));
    };
    let o = &codex["observed"];
    assert_eq!((o["turns"].as_u64(), o["explore"].as_u64(), o["implement"].as_u64(), o["test"].as_u64(), o["other"].as_u64()), (Some(1), Some(1), Some(1), Some(1), Some(1)));
    assert_eq!(codex["summary"]["text"], "All 90 tests passed.");
    assert!(codex["blocks"].as_array().unwrap().is_empty(), "observed activity never becomes blocks");
    let o = &claude["observed"];
    assert_eq!((o["explore"].as_u64(), o["implement"].as_u64(), o["git"].as_u64()), (Some(2), Some(1), Some(1)), "Claude file tools are observed");

    // Privacy: nothing of commands, inputs, outputs, prompts or the rest of the message is stored.
    for f in ["events.jsonl", "state.json"] {
        let text = std::fs::read_to_string(data.join(f)).unwrap_or_default();
        assert!(!text.contains("SECRET") && !text.contains("PRIVATE"), "{f} holds private text");
    }
    assert!(slowest < Duration::from_millis(500), "hook took {slowest:?}");
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}
