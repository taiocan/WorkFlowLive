//! WO-P13 through the real hook and collector: a Codex hook running under a shared
//! `app-server` host records no agent process, while a hook run directly by its agent does.

mod common;
use common::*;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// Run the hook as `<fake codex> -c <script>`; `fake codex` is a symlink to bash named `codex`,
/// so its process name is `codex`, like the real agent.
fn run_under(fake_codex: &Path, script: &str, data: &Path) {
    let st = Command::new(fake_codex)
        .arg("-c")
        .arg(script)
        .env("WFL_DATA_DIR", data)
        .env("WFL_AUTOSTART", "0")
        .env("HOOK", env!("CARGO_BIN_EXE_wfl-hook"))
        .env_remove("WFL_WORK_ORDER")
        .status()
        .unwrap();
    assert!(st.success());
}

fn agent_pids(data: &Path, sid: &str) -> Vec<Option<u64>> {
    std::fs::read_to_string(data.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["session_id"] == sid)
        .map(|e| e["agent_pid"].as_u64())
        .collect()
}

#[test]
fn a_codex_hook_under_a_shared_host_records_no_agent_process() {
    let root = std::env::temp_dir().join(format!("wfl-codexhost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let p = project(&root, "one");
    workflowlive::registry::register(&data, &p, 1).unwrap();
    let srv = start(&data);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let codex = bin.join("codex");
    std::os::unix::fs::symlink("/bin/bash", &codex).unwrap();
    let payload = |sid: &str| {
        let f = root.join(format!("{sid}.json"));
        std::fs::write(&f, json!({"session_id":sid,"cwd":p.to_string_lossy(),"hook_event_name":"UserPromptSubmit"}).to_string()).unwrap();
        f
    };

    // codex (another project's TUI) → bash → "codex app-server" host → hook. The host step is
    // in a script file, so the outer agent's own command line does not mention the host.
    let shared = payload("shared-host");
    let host = root.join("host.sh");
    std::fs::write(&host, format!("exec -a 'codex app-server --listen unix://' bash -c '\"$HOOK\" codex < {}; true'\n", shared.display())).unwrap();
    run_under(&codex, &format!("bash {}; true", host.display()), &data);
    // codex → hook (the agent runs its own hook)
    let direct = payload("direct");
    run_under(&codex, &format!("\"$HOOK\" codex < {}; true", direct.display()), &data);

    let t0 = Instant::now();
    while agent_pids(&data, "shared-host").is_empty() || agent_pids(&data, "direct").is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "events not stored");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(agent_pids(&data, "shared-host"), [None], "nothing above a shared host identifies the session");
    assert!(agent_pids(&data, "direct")[0].is_some(), "a directly running agent is still recorded");
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}
