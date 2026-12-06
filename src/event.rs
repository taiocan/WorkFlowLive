//! Event contract v1 — the only shape that crosses from adapters to the collector.
//!
//! Derived from the WO-00 spike (docs/WO-00-spike-findings.md):
//! * Claude reports plans incrementally (`TaskUpsert`, stable task ids).
//! * Codex reports plans as full snapshots without ids (`PlanSnapshot`).
//! * `Stop` ends a turn, not a session. `SessionEnd` may never arrive.
//!
//! Events carry minimal metadata only: never prompts, tool inputs/outputs or transcripts.

use serde::{Deserialize, Serialize};

pub const CONTRACT_VERSION: u32 = 1;
/// Max length of any agent-supplied label we keep.
pub const MAX_LABEL: usize = 140;
pub const MAX_TASKS: usize = 200;

/// Observed activity category (WO-P14): a fixed vocabulary, never free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Explore,
    Implement,
    Build,
    Test,
    Git,
    /// Unrecognised or ambiguous: never presented as anything else.
    Other,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Explore => "Explore",
            Category::Implement => "Implement",
            Category::Build => "Build",
            Category::Test => "Test",
            Category::Git => "Git",
            Category::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Sim,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Sim => "sim",
        }
    }
    pub fn parse(s: &str) -> Option<Provider> {
        match s {
            "claude" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
            "sim" => Some(Provider::Sim),
            _ => None,
        }
    }
}

/// Agent-reported task status. Never derived from anything other than the agent's own report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    /// The agent *reported* completion. Not verification, not acceptance.
    Completed,
    /// Removed from the plan by the agent.
    Deleted,
    /// The agent reported the step as blocked / waiting (progress convention).
    Blocked,
}

impl TaskStatus {
    pub fn parse(s: &str) -> Option<TaskStatus> {
        match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "pending" | "todo" | "not_started" => Some(TaskStatus::Pending),
            "in_progress" | "active" | "running" | "doing" => Some(TaskStatus::InProgress),
            "completed" | "complete" | "done" => Some(TaskStatus::Completed),
            "deleted" | "removed" | "cancelled" | "canceled" => Some(TaskStatus::Deleted),
            "blocked" => Some(TaskStatus::Blocked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanStep {
    pub label: String,
    pub status: TaskStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    SessionStart,
    /// The user submitted a prompt (content is never captured).
    PromptSubmit,
    /// Incremental task change (Claude `TaskCreate`/`TaskUpdate`/`TaskCreated`/`TaskCompleted`).
    TaskUpsert {
        task_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<TaskStatus>,
    },
    /// Full plan replacement (Codex `update_plan`, Claude `TodoWrite`).
    PlanSnapshot { steps: Vec<PlanStep> },
    /// `wfl progress` convention: declare steps (added if missing) and/or report step statuses.
    Progress {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        declare: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reports: Vec<PlanStep>,
    },
    /// Observed tool activity: the tool name and, since WO-P14, a fixed activity category.
    /// The category is derived in the hook; the command it came from is never transmitted.
    /// Older events have none.
    Activity {
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        category: Option<Category>,
    },
    /// The agent is blocked on the user: `reason` is "permission" or "question".
    /// (Claude's idle notification is not this — it maps to `Stop`: the turn is over.)
    WaitingInput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A turn ended. The session is NOT complete. `summary` (WO-P14) is the first paragraph of
    /// the agent's own closing message, cleaned and at most `MAX_LABEL` chars; the rest of the
    /// message is never kept.
    Stop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    SessionEnd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Manual association made in the dashboard. `wo` is a `WoKey::as_string`, or None to clear.
    /// `segment` is the start time of the execution segment it corrects (None = the first).
    Assign {
        #[serde(default)]
        wo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segment: Option<u64>,
    },
    /// `wfl wo` convention: the agent declares the work order it works on from now on
    /// (`None` = no work order). Starts a new execution segment (WO-P11).
    DeclareWo {
        #[serde(default)]
        wo: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub v: u32,
    /// Globally unique; duplicates are dropped.
    pub event_id: String,
    /// Producer-side timestamp, microseconds since the Unix epoch. Orders events within a session.
    pub ts_us: u64,
    pub provider: Provider,
    pub session_id: String,
    /// Working directory the agent reported (canonicalized by the hook when possible).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// `WFL_WORK_ORDER` at hook time, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wo_env: Option<String>,
    /// PID of the agent process (`claude`/`codex`) that ran the hook, when it could be identified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    /// That process's start time (clock ticks since boot), so a reused PID is never mistaken for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_start: Option<u64>,
    /// Set by hooks that stop at a shared host (WO-P13), so a recorded agent process is the
    /// session's own. Codex agent processes from hooks without it are not trusted: older hooks
    /// walked past the shared app-server and recorded whichever TUI had started it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_checked: bool,
    #[serde(flatten)]
    pub kind: Kind,
}

/// WO-P14: the agent's own turn summary — the first paragraph of its closing message, without
/// Markdown emphasis, cut at a word boundary to at most `MAX_LABEL` chars. Nothing else is kept.
pub fn turn_summary(message: &str) -> Option<String> {
    let para = message.split("\n\n").map(str::trim).find(|p| !p.is_empty())?;
    let plain: String = para.replace("**", "").replace('`', "");
    let plain = plain.trim_start_matches(['#', '-', '*', ' ']);
    let words: Vec<&str> = plain.split_whitespace().collect();
    let mut out = String::new();
    for w in words {
        let extra = if out.is_empty() { 0 } else { 1 };
        if out.chars().count() + extra + w.chars().count() > MAX_LABEL - 2 {
            out.push('…');
            break;
        }
        if extra == 1 {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out = clean_label(&out);
    (!out.is_empty()).then_some(out)
}

/// Truncate to MAX_LABEL chars, strip control characters, collapse whitespace.
pub fn clean_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(MAX_LABEL * 4));
    let mut last_space = false;
    for c in s.chars() {
        let c = if c.is_control() || c.is_whitespace() { ' ' } else { c };
        if c == ' ' {
            if last_space || out.is_empty() {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(c);
        if out.chars().count() >= MAX_LABEL {
            out.push('…');
            break;
        }
    }
    out.trim_end().to_string()
}

/// Ids we accept from agents or the network: short, printable, no path tricks.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

impl Event {
    /// Validate and sanitize an event received over the network.
    pub fn sanitize(mut self) -> Result<Event, &'static str> {
        if self.v != CONTRACT_VERSION {
            return Err("unsupported contract version");
        }
        if !valid_id(&self.event_id) || self.event_id.len() > 128 {
            return Err("bad event_id");
        }
        if !valid_id(&self.session_id) {
            return Err("bad session_id");
        }
        if let Some(c) = &self.cwd {
            if c.len() > 4096 || !c.starts_with('/') {
                return Err("bad cwd");
            }
        }
        if let Some(w) = &self.wo_env {
            let w = w.trim();
            self.wo_env = if w.is_empty() { None } else { Some(clean_label(w)) };
        }
        match &mut self.kind {
            Kind::TaskUpsert { task_id, subject, .. } => {
                if !valid_id(task_id) {
                    return Err("bad task_id");
                }
                if let Some(s) = subject {
                    *s = clean_label(s);
                }
            }
            Kind::PlanSnapshot { steps } => {
                if steps.len() > MAX_TASKS {
                    return Err("too many steps");
                }
                for s in steps.iter_mut() {
                    s.label = clean_label(&s.label);
                }
            }
            Kind::Progress { declare, reports } => {
                if declare.len() + reports.len() > MAX_TASKS {
                    return Err("too many steps");
                }
                for d in declare.iter_mut() {
                    *d = clean_label(d);
                }
                declare.retain(|d| !d.is_empty());
                for r in reports.iter_mut() {
                    r.label = clean_label(&r.label);
                }
                reports.retain(|r| !r.label.is_empty());
            }
            Kind::Activity { tool, .. } => {
                *tool = clean_label(tool);
            }
            Kind::Stop { summary: Some(s) } => {
                *s = clean_label(s);
            }
            Kind::SessionEnd { reason } => {
                if let Some(r) = reason {
                    *r = clean_label(r);
                }
            }
            Kind::Assign { wo, .. } => {
                if let Some(w) = wo {
                    if w.len() > 4096 {
                        return Err("bad wo");
                    }
                }
            }
            Kind::DeclareWo { wo } => {
                if let Some(w) = wo {
                    if !crate::progress::valid_wo_ref(w) {
                        return Err("bad work-order reference");
                    }
                }
            }
            _ => {}
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_flattened_kind() {
        let e = Event {
            v: 1,
            event_id: "claude:s1:toolu_1".into(),
            ts_us: 5,
            provider: Provider::Claude,
            session_id: "s1".into(),
            cwd: Some("/tmp/x".into()),
            wo_env: None,
            agent_pid: None,
            agent_start: None,
            agent_checked: false,
            kind: Kind::TaskUpsert { task_id: "1".into(), subject: Some("A".into()), status: None },
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"task_upsert\""));
        assert_eq!(serde_json::from_str::<Event>(&s).unwrap(), e);
    }

    #[test]
    fn labels_are_cleaned_and_bounded() {
        assert_eq!(clean_label("  a\n\tb  "), "a b");
        assert!(clean_label(&"x".repeat(500)).chars().count() <= MAX_LABEL + 1);
    }

    #[test]
    fn rejects_bad_ids() {
        assert!(!valid_id("../etc"));
        assert!(!valid_id(""));
        assert!(valid_id("01a21d3d-3705-7542-a9a7-8695cb1884e8"));
    }
}
