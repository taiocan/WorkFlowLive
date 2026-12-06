//! Turn raw agent hook payloads into contract events, discarding everything else.
//!
//! Payload shapes are the ones captured in the WO-00 spike for Claude Code 2.1.332 and
//! codex-cli 0.172.0. Unknown shapes produce `None` (ignored), never an error for the agent.

use crate::event::{clean_label, Event, Kind, PlanStep, Provider, TaskStatus, CONTRACT_VERSION, MAX_TASKS};
use crate::progress;
use serde_json::Value;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// Accept ids as strings or numbers.
fn id_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(x) => Some(x.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn steps_from(list: &Value, label_keys: &[&str]) -> Option<Vec<PlanStep>> {
    let arr = list.as_array()?;
    let mut out = Vec::new();
    for item in arr.iter().take(MAX_TASKS) {
        let label = label_keys.iter().find_map(|k| s(item, k))?;
        let status = s(item, "status").and_then(TaskStatus::parse).unwrap_or(TaskStatus::Pending);
        out.push(PlanStep { label: clean_label(label), status });
    }
    Some(out)
}

/// Map one hook invocation to at most one event.
///
/// * `provider` — which adapter is calling (`wfl-hook claude|codex`).
/// * `raw` — the hook's stdin JSON.
/// * `wo_env` — value of `WFL_WORK_ORDER` in the hook's environment.
/// * `ts_us` — hook-side timestamp.
pub fn normalize(provider: Provider, raw: &Value, wo_env: Option<String>, ts_us: u64) -> Option<Event> {
    let session_id = s(raw, "session_id")?.to_string();
    let hook = s(raw, "hook_event_name")?;
    let cwd = s(raw, "cwd").map(str::to_string);
    let tool = s(raw, "tool_name").unwrap_or("");
    let input = raw.get("tool_input").unwrap_or(&Value::Null);
    let response = raw.get("tool_response").unwrap_or(&Value::Null);

    let kind = match (hook, tool) {
        ("SessionStart", _) => Kind::SessionStart,
        ("UserPromptSubmit", _) => Kind::PromptSubmit,
        // WO-P14: only a bounded first paragraph of the agent's closing message is kept.
        ("Stop", _) => Kind::Stop { summary: s(raw, "last_assistant_message").and_then(crate::event::turn_summary) },
        ("SessionEnd", _) => Kind::SessionEnd { reason: s(raw, "reason").map(str::to_string) },
        // Claude 2.1.332 notification_type: permission_prompt | idle_prompt | elicitation_dialog | auth_success
        ("Notification", _) => match s(raw, "notification_type").unwrap_or("") {
            "idle_prompt" => Kind::Stop { summary: None }, // "Claude is waiting for your input": the turn is over
            "permission_prompt" => Kind::WaitingInput { reason: Some("permission".into()) },
            "elicitation_dialog" => Kind::WaitingInput { reason: Some("question".into()) },
            "" => Kind::WaitingInput { reason: None },
            _ => return None, // e.g. auth_success: nothing to show
        },
        ("PermissionRequest", _) => Kind::WaitingInput { reason: Some("permission".into()) },

        // Claude incremental task tools.
        ("PostToolUse", "TaskCreate") => {
            let task = response.get("task").unwrap_or(&Value::Null);
            Kind::TaskUpsert {
                task_id: id_of(task.get("id"))?,
                subject: s(task, "subject").or_else(|| s(input, "subject")).map(clean_label),
                status: Some(TaskStatus::Pending),
            }
        }
        ("PostToolUse", "TaskUpdate") => {
            if response.get("success") == Some(&Value::Bool(false)) {
                return None;
            }
            Kind::TaskUpsert {
                task_id: id_of(input.get("taskId")).or_else(|| id_of(response.get("taskId")))?,
                subject: s(input, "subject").map(clean_label),
                status: s(input, "status").and_then(TaskStatus::parse),
            }
        }
        ("TaskCreated", _) => Kind::TaskUpsert {
            task_id: id_of(raw.get("task_id"))?,
            subject: s(raw, "task_subject").map(clean_label),
            status: None,
        },
        ("TaskCompleted", _) => Kind::TaskUpsert {
            task_id: id_of(raw.get("task_id"))?,
            subject: s(raw, "task_subject").map(clean_label),
            status: Some(TaskStatus::Completed),
        },
        // Full-snapshot plan tools.
        ("PostToolUse", "TodoWrite") => Kind::PlanSnapshot {
            steps: steps_from(input.get("todos")?, &["content", "subject", "step"])?,
        },
        ("PostToolUse", "update_plan") => {
            // Codex: tool_input may be the object itself or a JSON string of it.
            let parsed;
            let obj = match input {
                Value::String(txt) => {
                    parsed = serde_json::from_str::<Value>(txt).ok()?;
                    &parsed
                }
                other => other,
            };
            Kind::PlanSnapshot { steps: steps_from(obj.get("plan")?, &["step", "content"])? }
        }
        // `wfl wo ...` declaration (WO-P11): only the parsed reference is kept, never the command.
        // (A command that also runs `wfl progress` reports only the declaration.)
        ("PostToolUse", "Bash") | ("PostToolUse", "exec_command") | ("PostToolUse", "shell")
            if s(input, "command").and_then(progress::find_wo_in_command).is_some() =>
        {
            Kind::DeclareWo { wo: progress::find_wo_in_command(s(input, "command").unwrap_or_default())? }
        }
        // Progress convention: `wfl progress ...` observed in a shell command. Only the parsed
        // step labels are kept; the command text itself is never retained.
        ("PostToolUse", "Bash") | ("PostToolUse", "exec_command") | ("PostToolUse", "shell")
            if s(input, "command").and_then(progress::find_in_command).is_some() =>
        {
            let c = progress::find_in_command(s(input, "command").unwrap_or_default())?;
            Kind::Progress { declare: c.declare, reports: c.reports }
        }
        ("PostToolUse", t) | ("PreToolUse", t) if !t.is_empty() => {
            if hook == "PreToolUse" {
                return None; // one activity event per tool call is enough
            }
            // WO-P14: only the category leaves the hook; the command is not kept.
            let category = crate::activity::classify(t, s(input, "command"));
            Kind::Activity { tool: clean_label(t), category: Some(category) }
        }
        _ => return None,
    };

    // Dedup key: the agent's own tool_use_id where it exists, otherwise hook name + timestamp.
    let disc = s(raw, "tool_use_id")
        .map(str::to_string)
        .or_else(|| match &kind {
            Kind::TaskUpsert { task_id, .. } => Some(format!("{hook}-{task_id}-{ts_us}")),
            _ => None,
        })
        .unwrap_or_else(|| format!("{hook}-{ts_us}"));
    let event_id: String = format!("{}:{}:{}", provider.as_str(), session_id, disc)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':') { c } else { '_' })
        .take(128)
        .collect();

    Event {
        v: CONTRACT_VERSION,
        event_id,
        ts_us,
        provider,
        session_id,
        cwd,
        wo_env: wo_env.filter(|w| !w.trim().is_empty()),
        agent_pid: None,
        agent_start: None,
        agent_checked: false,
        kind,
    }
    .sanitize()
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use crate::event::Category;

    fn n(raw: Value) -> Option<Event> {
        normalize(Provider::Claude, &raw, None, 1)
    }

    #[test]
    fn claude_task_create_from_spike() {
        let e = n(json!({"session_id":"8f06","cwd":"/p","hook_event_name":"PostToolUse","tool_name":"TaskCreate",
            "tool_input":{"subject":"Create a.txt","description":"secret detail","activeForm":"Creating a.txt"},
            "tool_response":{"task":{"id":"1","subject":"Create a.txt","description":"secret detail"}},
            "tool_use_id":"toolu_01"}))
        .unwrap();
        assert_eq!(
            e.kind,
            Kind::TaskUpsert { task_id: "1".into(), subject: Some("Create a.txt".into()), status: Some(TaskStatus::Pending) }
        );
        assert_eq!(e.event_id, "claude:8f06:toolu_01");
        assert!(!serde_json::to_string(&e).unwrap().contains("secret"), "descriptions are not retained");
    }

    #[test]
    fn claude_task_update_from_spike() {
        let e = n(json!({"session_id":"8f06","hook_event_name":"PostToolUse","tool_name":"TaskUpdate",
            "tool_input":{"taskId":"2","status":"in_progress"},
            "tool_response":{"success":true,"taskId":"2","statusChange":{"from":"pending","to":"in_progress"}}}))
        .unwrap();
        assert_eq!(e.kind, Kind::TaskUpsert { task_id: "2".into(), subject: None, status: Some(TaskStatus::InProgress) });
    }

    #[test]
    fn claude_task_completed_hook() {
        let e = n(json!({"session_id":"x","hook_event_name":"TaskCompleted","task_id":"3","task_subject":"List files"})).unwrap();
        assert_eq!(
            e.kind,
            Kind::TaskUpsert { task_id: "3".into(), subject: Some("List files".into()), status: Some(TaskStatus::Completed) }
        );
    }

    #[test]
    fn codex_update_plan_snapshot() {
        let raw = json!({"session_id":"01a2","hook_event_name":"PostToolUse","tool_name":"update_plan",
            "tool_input":"{\"explanation\":\"x\",\"plan\":[{\"step\":\"Read\",\"status\":\"completed\"},{\"step\":\"Inspect\",\"status\":\"in_progress\"}]}"});
        let e = normalize(Provider::Codex, &raw, Some("WO-A3".into()), 9).unwrap();
        match e.kind {
            Kind::PlanSnapshot { steps } => {
                assert_eq!(steps.len(), 2);
                assert_eq!(steps[1].status, TaskStatus::InProgress);
            }
            k => panic!("{k:?}"),
        }
        assert_eq!(e.wo_env.as_deref(), Some("WO-A3"));
    }

    #[test]
    fn codex_progress_convention_from_bash_command() {
        let raw = json!({"session_id":"01a2","hook_event_name":"PostToolUse","tool_name":"Bash",
            "tool_input":{"command":"wfl progress --step \"Rust testing\" --status active && cargo test --secret-flag"}});
        let e = normalize(Provider::Codex, &raw, None, 9).unwrap();
        assert_eq!(
            e.kind,
            Kind::Progress { declare: vec![], reports: vec![PlanStep { label: "Rust testing".into(), status: TaskStatus::InProgress }] }
        );
        assert!(!serde_json::to_string(&e).unwrap().contains("secret"), "command text is not retained");
        // Any other command is only activity (tool name), never its text.
        let raw = json!({"session_id":"01a2","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"cat secret.txt"}});
        let e = normalize(Provider::Codex, &raw, None, 9).unwrap();
        assert_eq!(e.kind, Kind::Activity { tool: "Bash".into(), category: Some(Category::Explore) });
        assert!(!serde_json::to_string(&e).unwrap().contains("secret"), "only the category leaves the hook");
    }

    #[test]
    fn wo_declaration_from_bash_keeps_no_command_text() {
        let raw = json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Bash","tool_use_id":"t1",
            "tool_input":{"command":"wfl wo WO-B2 && echo secret-token"}});
        let e = n(raw).unwrap();
        assert_eq!(e.kind, Kind::DeclareWo { wo: Some("WO-B2".into()) });
        assert!(!serde_json::to_string(&e).unwrap().contains("secret"));
        let e = n(json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"wfl wo --none"}})).unwrap();
        assert_eq!(e.kind, Kind::DeclareWo { wo: None });
    }

    #[test]
    fn stop_keeps_only_a_bounded_first_paragraph_of_the_closing_message() {
        let msg = format!("**All 90 tests passed.** They confirm the `log` is unchanged.\n\n- SECRET detail in a list\n\n{}", "x ".repeat(500));
        let e = n(json!({"session_id":"s","hook_event_name":"Stop","last_assistant_message":msg})).unwrap();
        assert_eq!(e.kind, Kind::Stop { summary: Some("All 90 tests passed. They confirm the log is unchanged.".into()) });
        assert!(!serde_json::to_string(&e).unwrap().contains("SECRET"));
        let long = "word ".repeat(100);
        let Kind::Stop { summary: Some(s) } = n(json!({"session_id":"s","hook_event_name":"Stop","last_assistant_message":long})).unwrap().kind else { panic!() };
        assert!(s.chars().count() <= crate::event::MAX_LABEL && s.ends_with('…'), "{s}");
        let e = n(json!({"session_id":"s","hook_event_name":"Stop"})).unwrap();
        assert_eq!(e.kind, Kind::Stop { summary: None });
    }

    #[test]
    fn notification_types_are_distinguished() {
        let note = |t: &str| n(json!({"session_id":"s","hook_event_name":"Notification","message":"x","notification_type":t}));
        assert_eq!(note("idle_prompt").unwrap().kind, Kind::Stop { summary: None });
        assert_eq!(note("permission_prompt").unwrap().kind, Kind::WaitingInput { reason: Some("permission".into()) });
        assert!(note("auth_success").is_none());
    }

    #[test]
    fn lifecycle_and_privacy() {
        let e = n(json!({"session_id":"s","hook_event_name":"UserPromptSubmit","prompt":"my private prompt"})).unwrap();
        assert_eq!(e.kind, Kind::PromptSubmit);
        assert!(!serde_json::to_string(&e).unwrap().contains("private"));
        let e = n(json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"rm -rf secret"}})).unwrap();
        assert_eq!(e.kind, Kind::Activity { tool: "Bash".into(), category: Some(Category::Implement) });
        assert!(!serde_json::to_string(&e).unwrap().contains("secret"));
        assert!(n(json!({"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Bash"})).is_none());
        assert!(n(json!({"hook_event_name":"Stop"})).is_none(), "no session id → ignored");
    }
}
