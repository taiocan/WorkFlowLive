//! WO-P14 through the real hook and collector: Codex shell calls become observed-activity
//! blocks; only the category is kept, never the command.

mod common;
use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn hook(data: &Path, payload: Value) -> Duration {
    let t = Instant::now();
    let mut ch = Command::new(env!("CARGO_BIN_EXE_wfl-hook"))
        .arg("codex")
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
fn codex_shell_calls_become_observed_activity_blocks_without_command_text() {
    let root = std::env::temp_dir().join(format!("wfl-activity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let p = project(&root, "one");
    let (entry, _) = workflowlive::registry::register(&data, &p, 1).unwrap();
    let srv = start(&data);
    let c = p.to_string_lossy().to_string();
    let sid = "activity-session-1";
    let mut slowest = Duration::ZERO;
    let mut send = |payload: Value| slowest = slowest.max(hook(&data, payload));
    send(json!({"session_id":sid,"cwd":c,"hook_event_name":"SessionStart"}));
    send(json!({"session_id":sid,"cwd":c,"hook_event_name":"UserPromptSubmit","prompt":"PRIVATE-PROMPT"}));
    let cmds = [
        "rg -n SECRET-PATTERN src",
        "sed -n 1,40p src/SECRET-FILE.rs",
        "apply_patch <<'EOF'\n*** Begin Patch\n+SECRET-CONTENT\nEOF",
        "cargo test -q SECRET-TEST 2>&1 | tail -20",
        "git status --short",
    ];
    for (i, cmd) in cmds.iter().enumerate() {
        std::thread::sleep(Duration::from_millis(2));
        send(json!({"session_id":sid,"cwd":c,"hook_event_name":"PostToolUse","tool_name":"Bash","tool_use_id":format!("call-{i}"),
                    "tool_input":{"command":cmd},"tool_response":"SECRET-OUTPUT"}));
    }

    let t0 = Instant::now();
    let s = loop {
        let (_, body) = http(srv.port, "GET", &format!("/p/{}/state", entry.id), &[], "");
        let v: Value = serde_json::from_str(&body).unwrap();
        let s = v["projects"][0]["initiatives"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|i| i["work_orders"].as_array().unwrap())
            .flat_map(|w| w["sessions"].as_array().unwrap())
            .find(|s| s["activity"].as_array().is_some_and(|a| a.len() == 4))
            .cloned();
        if let Some(s) = s {
            break s;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "{body}");
        std::thread::sleep(Duration::from_millis(100));
    };
    let blocks: Vec<(String, String)> = s["activity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["label"].as_str().unwrap().into(), a["state"].as_str().unwrap().into()))
        .collect();
    let want: Vec<(String, String)> =
        [("Explore", "observed"), ("Implement", "observed"), ("Test", "observed"), ("Git", "current")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(blocks, want);
    assert_eq!(s["plan_source"], "observed_activity");
    assert!(s["blocks"].as_array().unwrap().is_empty());

    // Privacy: nothing of the commands, prompt or output is stored anywhere in the data dir.
    for f in ["events.jsonl", "state.json"] {
        let text = std::fs::read_to_string(data.join(f)).unwrap_or_default();
        assert!(!text.contains("SECRET") && !text.contains("PRIVATE"), "{f} holds command or prompt text");
    }
    assert!(slowest < Duration::from_millis(500), "hook took {slowest:?}");
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}
