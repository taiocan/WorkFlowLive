//! `wfl-hook` — agent hook adapter. Fails open: always exits 0, prints nothing on stdout
//! (Claude/Codex may interpret hook stdout), never blocks longer than the POST timeout.
//!
//!   wfl-hook claude|codex                       (invoked by the agent; hook JSON on stdin)
//!   wfl-hook install-claude <project-dir>       (adds hooks to <dir>/.claude/settings.local.json)
//!   wfl-hook uninstall-claude <project-dir>
//!   wfl-hook status-claude <project-dir>

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use workflowlive::event::Provider;
use workflowlive::{client, config, normalize, now_us};

const MAX_STDIN: u64 = 2 * 1024 * 1024;
const POST_TIMEOUT: Duration = Duration::from_millis(150);
const MARKER: &str = "wfl-hook";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("claude") => observe(Provider::Claude),
        Some("codex") => observe(Provider::Codex),
        Some("install-claude") => admin(install_claude(args.get(1))),
        Some("uninstall-claude") => admin(uninstall_claude(args.get(1))),
        Some("status-claude") => admin(status_claude(args.get(1))),
        _ => {
            eprintln!("usage: wfl-hook claude|codex | install-claude <dir> | uninstall-claude <dir> | status-claude <dir>");
        }
    }
    // Observation path always exits 0; admin() exits explicitly on failure.
}

fn observe(provider: Provider) {
    let ts = now_us();
    // Never let a panic surface as a hook failure.
    let _ = std::panic::catch_unwind(|| {
        let mut buf = Vec::new();
        if std::io::stdin().take(MAX_STDIN).read_to_end(&mut buf).is_err() {
            return;
        }
        let Ok(raw) = serde_json::from_slice::<Value>(&buf) else { return };
        let wo_env = std::env::var("WFL_WORK_ORDER").ok();
        let Some(event) = normalize::normalize(provider, &raw, wo_env, ts) else { return };
        let Some(token) = config::read_token() else { return };
        let Ok(body) = serde_json::to_vec(&event) else { return };
        let _ = client::post_json(config::port(), "/events", &token, &body, POST_TIMEOUT);
    });
}

fn admin(r: Result<String, String>) {
    match r {
        Ok(msg) => println!("{msg}"),
        Err(e) => {
            eprintln!("wfl-hook: {e}");
            std::process::exit(1);
        }
    }
}

fn settings_path(dir: Option<&String>) -> Result<PathBuf, String> {
    let dir = dir.ok_or("missing <project-dir>")?;
    let d = Path::new(dir);
    if !d.is_dir() {
        return Err(format!("{dir} is not a directory"));
    }
    // settings.local.json: personal, not committed — keeps the project's governed files untouched.
    Ok(d.join(".claude").join("settings.local.json"))
}

fn load(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Ok(json!({})),
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{} is not valid JSON ({e}); not touching it", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.to_string()),
    }
}

fn save(path: &Path, v: &Value) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    if path.exists() {
        let bak = path.with_extension("json.wfl-backup");
        std::fs::copy(path, &bak).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v).unwrap() + "\n").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn is_ours(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hs| hs.iter().any(|h| h.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(MARKER))))
}

/// Remove our entries; keep everything else exactly as it was.
fn strip_ours(hooks: &mut Map<String, Value>) -> usize {
    let mut removed = 0;
    for (_, list) in hooks.iter_mut() {
        if let Some(arr) = list.as_array_mut() {
            let before = arr.len();
            arr.retain(|e| !is_ours(e));
            removed += before - arr.len();
        }
    }
    hooks.retain(|_, l| l.as_array().is_none_or(|a| !a.is_empty()));
    removed
}

/// Lifecycle + plan events only (plan review: no per-tool activity capture initially).
const CLAUDE_EVENTS: &[(&str, Option<&str>)] = &[
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("PostToolUse", Some("TaskCreate|TaskUpdate|TodoWrite")),
    ("TaskCreated", None),
    ("TaskCompleted", None),
    ("Notification", None),
    ("Stop", None),
    ("SessionEnd", None),
];

fn install_claude(dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(dir)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let cmd = format!("{} claude", shell_quote(&exe.to_string_lossy()));
    let mut v = load(&path)?;
    let obj = v.as_object_mut().ok_or("settings root is not an object")?;
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or("\"hooks\" is not an object")?;
    strip_ours(hooks);
    for (ev, matcher) in CLAUDE_EVENTS {
        let mut entry = json!({ "hooks": [ { "type": "command", "command": cmd, "async": true, "timeout": 5 } ] });
        if let Some(m) = matcher {
            entry["matcher"] = json!(m);
        }
        let list = hooks.entry(ev.to_string()).or_insert_with(|| json!([]));
        list.as_array_mut().ok_or(format!("hooks.{ev} is not an array"))?.push(entry);
    }
    save(&path, &v)?;
    Ok(format!("installed {} WorkFlow Live hooks in {}", CLAUDE_EVENTS.len(), path.display()))
}

fn uninstall_claude(dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(dir)?;
    if !path.exists() {
        return Ok("nothing to remove".into());
    }
    let mut v = load(&path)?;
    let mut removed = 0;
    if let Some(obj) = v.as_object_mut() {
        if let Some(h) = obj.get_mut("hooks").and_then(Value::as_object_mut) {
            removed = strip_ours(h);
        }
        if obj.get("hooks").and_then(Value::as_object).is_some_and(|h| h.is_empty()) {
            obj.remove("hooks");
        }
    }
    save(&path, &v)?;
    Ok(format!("removed {removed} WorkFlow Live hook entries from {}", path.display()))
}

fn status_claude(dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(dir)?;
    let v = load(&path)?;
    let n = v
        .get("hooks")
        .and_then(Value::as_object)
        .map(|h| h.values().filter_map(Value::as_array).flatten().filter(|e| is_ours(e)).count())
        .unwrap_or(0);
    Ok(format!("{n} WorkFlow Live hook entries in {}", path.display()))
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
