//! `wfl-hook` — agent hook adapter. Fails open: always exits 0, prints nothing on stdout
//! (Claude/Codex may interpret hook stdout), never blocks longer than the POST timeout.
//!
//!   wfl-hook claude|codex                       (invoked by the agent; hook JSON on stdin)
//!   wfl-hook install-claude <project-dir>       (adds hooks to <dir>/.claude/settings.local.json)
//!   wfl-hook uninstall-claude <project-dir>
//!   wfl-hook status-claude <project-dir>
//!   wfl-hook install-codex|uninstall-codex|status-codex <project-dir>   (<dir>/.codex/hooks.json)
//!
//!   wfl-hook relink        (after moving/installing the binaries: point every registered
//!                           project's existing hooks at this wfl-hook)
//!
//! Installing also registers the project (opt-in registry, WO-P3); uninstalling the last agent's
//! hooks unregisters it. Event history is never deleted.

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use workflowlive::event::{Kind, Provider};
use workflowlive::{client, config, launch, normalize, now_us, procinfo, registry, spool};

const MAX_STDIN: u64 = 2 * 1024 * 1024;
const POST_TIMEOUT: Duration = Duration::from_millis(150);
const MARKER: &str = "wfl-hook";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("claude") => observe(Provider::Claude),
        Some("codex") => observe(Provider::Codex),
        Some("install-claude") => admin(install_claude(args.get(1)).and_then(|m| {
            if args.iter().any(|a| a == "--enable-task-tools") {
                enable_task_tools(args.get(1)).map(|n| format!("{m}\n{n}"))
            } else {
                Ok(format!("{m}\nnote: Claude Code 2.1.332 has no task tools by default (no plan → unstructured activity). Re-run with --enable-task-tools to turn on its native TaskCreate/TaskUpdate for this project."))
            }
        })),
        Some("uninstall-claude") => admin(uninstall_claude(args.get(1)).and_then(|m| unregister_if_unused(m, args.get(1)))),
        Some("status-claude") => admin(status_claude(args.get(1))),
        Some("install-codex") => admin(install(&CODEX, args.get(1))),
        Some("uninstall-codex") => admin(uninstall(&CODEX, args.get(1)).and_then(|m| unregister_if_unused(m, args.get(1)))),
        Some("status-codex") => admin(status(&CODEX, args.get(1))),
        Some("relink") => admin(relink()),
        _ => {
            eprintln!("usage: wfl-hook claude|codex | install-|uninstall-|status-{{claude,codex}} <project-dir>");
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
        let Some(mut event) = normalize::normalize(provider, &raw, wo_env, ts) else { return };
        if let Some((pid, start)) = procinfo::agent_process(provider) {
            event.agent_pid = Some(pid);
            event.agent_start = Some(start);
        }
        event.agent_checked = true; // this hook stops at shared hosts (WO-P13)
        let Ok(body) = serde_json::to_vec(&event) else { return };
        let dir = config::data_dir();
        let registered = || event.cwd.as_deref().is_some_and(|c| is_registered(&dir, c));
        // Delivery goes only to the collector's owner-only Unix socket: no TCP port and no token,
        // so neither events nor credentials can reach a foreign listener (security review, P7).
        let sock = launch::socket_path(&dir);
        let post = || client::post_json_unix(&sock, "/events", &body, POST_TIMEOUT);

        // WO-P6: a session starting in an enabled project brings the collector up. The event is
        // made durable first, so whether or not the collector is up yet, it is never lost.
        if matches!(event.kind, Kind::SessionStart) && registered() {
            if spool::spool_event(&dir, &event, spool::max_bytes(), now_us()).is_err() {
                let _ = post(); // couldn't spool: at least try to deliver directly
                return;
            }
            if collector_up(&dir) {
                let _ = post(); // immediate display; the spooled copy is deduplicated on drain
            } else {
                autostart(&dir);
            }
            return;
        }

        let code = post();
        let _ = match code {
            Some(200..=299) => Ok(()),
            // Refused as invalid: retrying can't help, but the loss is counted and shown.
            Some(400..=499) => spool::record_rejected(&dir, &event, now_us()),
            // Unreachable, timed out or failing: keep it (durably) for the next drain, and
            // bring a collector back if this project is enabled (e.g. it crashed mid-session).
            _ => {
                let r = spool::spool_event(&dir, &event, spool::max_bytes(), now_us());
                if code.is_none() && registered() {
                    autostart(&dir);
                }
                r
            }
        };
    });
}

/// Is `cwd` inside a project enabled in the registry? (Resolved like the collector does.)
fn is_registered(dir: &Path, cwd: &str) -> bool {
    let root = workflowlive::state::repo_root(cwd);
    registry::load(dir).is_ok_and(|r| r.get(&root).is_some())
}

/// Is our collector answering on its Unix socket?
fn collector_up(dir: &Path) -> bool {
    launch::probe(dir, PROBE_TIMEOUT) == launch::Probe::Ours
}

const PROBE_TIMEOUT: Duration = Duration::from_millis(20);

/// Start the sibling `workflowlive serve` detached, throttled across all hook processes
/// (`launch::claim_start`). `WFL_AUTOSTART=0` turns this off.
fn autostart(dir: &Path) {
    if std::env::var("WFL_AUTOSTART").is_ok_and(|v| v == "0") {
        return;
    }
    if let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("workflowlive"))) {
        launch::start_detached(&exe, dir);
    }
}

/// Re-point the hooks of every registered project at this executable, for each agent whose
/// hooks are installed there. Settings other than our hook entries are kept, as on install.
fn relink() -> Result<String, String> {
    let reg = registry::load(&config::data_dir())?;
    let mut out = Vec::new();
    for e in &reg.projects {
        let dir = e.path.clone();
        if !Path::new(&dir).is_dir() {
            out.push(format!("{}: skipped, {dir} no longer exists", e.id));
            continue;
        }
        let d = Some(&dir);
        for agent in [&CLAUDE, &CODEX] {
            if our_hook_count(agent, d)? > 0 {
                install(agent, d)?;
                out.push(format!("{}: {} hooks now run {}", e.id, agent.name, std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
            }
        }
    }
    if out.is_empty() {
        out.push("no registered project has WorkFlow Live hooks".into());
    }
    Ok(out.join("\n"))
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

struct Agent {
    name: &'static str,
    /// Settings file relative to the project dir.
    file: &'static str,
    events: &'static [(&'static str, Option<&'static str>)],
    /// Extra keys for each hook command entry.
    extra: fn() -> Value,
    note: &'static str,
}

/// Claude: lifecycle + plan events only. Synchronous: the hook takes ~2 ms (≤155 ms if the
/// collector hangs), and async hooks were shown to be killed at session exit (WO-00 spike),
/// which lost final events.
const CLAUDE: Agent = Agent {
    name: "claude",
    file: ".claude/settings.local.json",
    events: &[
        ("SessionStart", None),
        ("UserPromptSubmit", None),
        // Bash: `wfl wo` declarations (WO-P11) and command activity. File tools (WO-P14): observed
        // activity counts only; nothing of their input or output is kept.
        ("PostToolUse", Some("TaskCreate|TaskUpdate|TodoWrite|Bash|Read|Edit|Write|MultiEdit|NotebookEdit|Grep|Glob")),
        ("TaskCreated", None),
        ("TaskCompleted", None),
        ("Notification", None),
        ("Stop", None),
        ("SessionEnd", None),
    ],
    extra: || json!({ "timeout": 2 }),
    note: "",
};

/// Codex (0.172–0.174) has no plan tool, so PostToolUse on shell commands is needed to observe the
/// `wfl progress` convention (and gives activity/liveness). Only the tool name is kept for other commands.
const CODEX: Agent = Agent {
    name: "codex",
    file: ".codex/hooks.json",
    events: &[
        ("SessionStart", None),
        ("UserPromptSubmit", None),
        ("PostToolUse", Some("Bash")),
        // WO-P14: file edits. One entry per name, so it works whether Codex matchers are exact
        // names or patterns; whichever name Codex reports for apply_patch is classified Implement.
        ("PostToolUse", Some("apply_patch")),
        ("PostToolUse", Some("Edit")),
        ("PostToolUse", Some("Write")),
        ("PermissionRequest", None),
        ("Stop", None),
        // Codex 0.173+ embeds a `session-end.command.input` hook schema (WO-P13): the only
        // per-session end signal, since hooks run under a shared app-server.
        ("SessionEnd", None),
    ],
    extra: || json!({}),
    note: "\nCodex runs project hooks only after you trust them: start `codex` in this project once and choose \"Trust all and continue\" when it says the hooks need review.",
};

fn settings_path(agent: &Agent, dir: Option<&String>) -> Result<PathBuf, String> {
    let dir = dir.ok_or("missing <project-dir>")?;
    let d = Path::new(dir);
    if !d.is_dir() {
        return Err(format!("{dir} is not a directory"));
    }
    Ok(d.join(agent.file))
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

fn install(agent: &Agent, dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(agent, dir)?;
    // Refuse before touching any settings if the project can't be registered afterwards.
    registry::load(&config::data_dir())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let cmd = format!("{} {}", shell_quote(&exe.to_string_lossy()), agent.name);
    let mut v = load(&path)?;
    let obj = v.as_object_mut().ok_or("settings root is not an object")?;
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or("\"hooks\" is not an object")?;
    strip_ours(hooks);
    for (ev, matcher) in agent.events {
        let mut h = json!({ "type": "command", "command": cmd });
        if let (Some(o), Some(x)) = (h.as_object_mut(), (agent.extra)().as_object()) {
            o.extend(x.clone());
        }
        let mut entry = json!({ "hooks": [h] });
        if let Some(m) = matcher {
            entry["matcher"] = json!(m);
        }
        let list = hooks.entry(ev.to_string()).or_insert_with(|| json!([]));
        list.as_array_mut().ok_or(format!("hooks.{ev} is not an array"))?.push(entry);
    }
    save(&path, &v)?;
    let excluded = exclude_locally(Path::new(dir.unwrap()), agent.file);
    let reg = registry::register(&config::data_dir(), Path::new(dir.unwrap()), now_us())
        .map_err(|e| format!("hooks installed in {}, but the project could not be registered: {e}", path.display()))?;
    Ok(format!(
        "installed {} WorkFlow Live {} hooks in {}{}\n{} project {} ({}){}",
        agent.events.len(),
        agent.name,
        path.display(),
        excluded.map(|e| format!("\n{e}")).unwrap_or_default(),
        if reg.1 { "registered" } else { "already registered:" },
        reg.0.id,
        reg.0.path,
        agent.note
    ))
}

/// Keep the project's `git status` clean without touching any committed file: if the settings
/// file is not already ignored, list it in the repo-local `.git/info/exclude`.
fn exclude_locally(dir: &Path, rel: &str) -> Option<String> {
    let ignored = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        // The backup sibling must be covered too, not just the settings file itself.
        .args(["check-ignore", "-q", &format!("{rel}.wfl-backup")])
        .status()
        .ok()?;
    if ignored.success() {
        return None; // already ignored (or not a git repo → status 128 handled below)
    }
    if ignored.code() != Some(1) {
        return None; // not a git repository
    }
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(["rev-parse", "--git-path", "info/exclude"]).output().ok()?;
    let p = String::from_utf8(out.stdout).ok()?.trim().to_string();
    let path = if Path::new(&p).is_absolute() { PathBuf::from(p) } else { dir.join(p) };
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let line = format!("/{rel}*"); // also covers the .wfl-backup / .tmp siblings
    if text.lines().any(|l| l.trim() == line) {
        return None;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("# WorkFlow Live hooks (local only)\n{line}\n"));
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(&path, text).ok()?;
    Some(format!("added {line} to {} (local, never committed)", path.display()))
}

fn uninstall(agent: &Agent, dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(agent, dir)?;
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

fn our_hook_count(agent: &Agent, dir: Option<&String>) -> Result<usize, String> {
    let path = settings_path(agent, dir)?;
    let v = load(&path)?;
    Ok(v.get("hooks")
        .and_then(Value::as_object)
        .map(|h| h.values().filter_map(Value::as_array).flatten().filter(|e| is_ours(e)).count())
        .unwrap_or(0))
}

/// After an uninstall: unregister only when no agent's hooks remain (Codex may still report).
fn unregister_if_unused(msg: String, dir: Option<&String>) -> Result<String, String> {
    let remaining = our_hook_count(&CLAUDE, dir)? + our_hook_count(&CODEX, dir)?;
    if remaining > 0 {
        return Ok(format!("{msg}\nproject stays registered: the other agent's hooks are still installed"));
    }
    match registry::unregister(&config::data_dir(), Path::new(dir.unwrap()))? {
        Some(e) => Ok(format!("{msg}\nunregistered project {} — its event history is kept and reappears if it is registered again", e.id)),
        None => Ok(msg),
    }
}

fn registration(dir: Option<&String>) -> String {
    let path = registry::canonical_root(Path::new(dir.map(String::as_str).unwrap_or(".")));
    match registry::load(&config::data_dir()) {
        Ok(r) => match r.get(&path) {
            Some(e) => format!("registered as {} ({})", e.id, e.path),
            None => format!("not registered ({path}) — install hooks to enable it"),
        },
        Err(e) => format!("registry unreadable: {e}"),
    }
}

fn status(agent: &Agent, dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(agent, dir)?;
    let n = our_hook_count(agent, dir)?;
    Ok(format!("{n} WorkFlow Live hook entries in {}\nproject {}", path.display(), registration(dir)))
}

/// Marker so uninstall only removes the env setting if we added it.
const TASK_ENV: &str = "CLAUDE_CODE_ENABLE_TODO_TOOLS";
const TASK_ENV_MARKER: &str = "WFL_ENABLED_TODO_TOOLS";

/// Turn on Claude Code's native task tools for this project (settings.local.json "env").
fn enable_task_tools(dir: Option<&String>) -> Result<String, String> {
    let path = settings_path(&CLAUDE, dir)?;
    let mut v = load(&path)?;
    let env = v.as_object_mut().ok_or("settings root is not an object")?.entry("env").or_insert_with(|| json!({}));
    let env = env.as_object_mut().ok_or("\"env\" is not an object")?;
    if env.get(TASK_ENV).and_then(Value::as_str) == Some("1") && !env.contains_key(TASK_ENV_MARKER) {
        return Ok(format!("{TASK_ENV} was already enabled by you; left as is"));
    }
    env.insert(TASK_ENV.into(), json!("1"));
    env.insert(TASK_ENV_MARKER.into(), json!("1"));
    save(&path, &v)?;
    Ok(format!("enabled Claude Code task tools ({TASK_ENV}=1) for this project"))
}

fn disable_task_tools(v: &mut Value) -> bool {
    let Some(env) = v.get_mut("env").and_then(Value::as_object_mut) else { return false };
    if env.remove(TASK_ENV_MARKER).is_none() {
        return false; // not ours
    }
    env.remove(TASK_ENV);
    if env.is_empty() {
        v.as_object_mut().unwrap().remove("env");
    }
    true
}

fn install_claude(dir: Option<&String>) -> Result<String, String> {
    install(&CLAUDE, dir)
}
fn uninstall_claude(dir: Option<&String>) -> Result<String, String> {
    let msg = uninstall(&CLAUDE, dir)?;
    let path = settings_path(&CLAUDE, dir)?;
    if path.exists() {
        let mut v = load(&path)?;
        if disable_task_tools(&mut v) {
            save(&path, &v)?;
            return Ok(format!("{msg}\nremoved the task-tools setting WorkFlow Live had added"));
        }
    }
    Ok(msg)
}
fn status_claude(dir: Option<&String>) -> Result<String, String> {
    status(&CLAUDE, dir)
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
