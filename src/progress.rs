//! The optional progress-reporting convention for agents without a native plan tool (Codex 0.172).
//!
//!   wfl progress --plan "Prepare data" "Rust export" "Tests"
//!   wfl progress --step "Rust export" --status active|done|pending|blocked
//!
//! The `wfl` binary only validates and acknowledges. The *hook* observes the command text in
//! `PostToolUse` (it runs outside the agent sandbox and already knows the session id) and turns
//! it into a `Progress` event. Commands that are not `wfl progress` are never retained.

use crate::event::{clean_label, PlanStep, TaskStatus, MAX_TASKS};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProgressCmd {
    pub declare: Vec<String>,
    pub reports: Vec<PlanStep>,
}

pub fn parse_status(s: &str) -> Option<TaskStatus> {
    match s.trim().to_ascii_lowercase().as_str() {
        "active" | "start" | "started" | "in_progress" | "in-progress" => Some(TaskStatus::InProgress),
        "done" | "complete" | "completed" => Some(TaskStatus::Completed),
        "pending" | "todo" => Some(TaskStatus::Pending),
        "blocked" | "waiting" => Some(TaskStatus::Blocked),
        _ => None,
    }
}

pub const USAGE: &str = "usage:\n  wfl progress --plan \"Step one\" \"Step two\" ...\n  wfl progress --step \"Step one\" --status active|done|pending|blocked";

/// Parse the arguments after `wfl progress`.
pub fn parse_args(args: &[String]) -> Result<ProgressCmd, String> {
    let mut cmd = ProgressCmd::default();
    let mut step: Option<String> = None;
    let mut status: Option<TaskStatus> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--plan" => {
                i += 1;
                while i < args.len() && !args[i].starts_with("--") {
                    let l = clean_label(&args[i]);
                    if !l.is_empty() {
                        cmd.declare.push(l);
                    }
                    i += 1;
                }
                continue;
            }
            "--step" => step = args.get(i + 1).map(|s| clean_label(s)),
            "--status" => {
                let v = args.get(i + 1).ok_or("--status needs a value")?;
                status = Some(parse_status(v).ok_or_else(|| format!("unknown status '{v}' (use active|done|pending|blocked)"))?);
            }
            other => return Err(format!("unexpected argument '{other}'")),
        }
        i += 2;
    }
    match (step, status) {
        (Some(s), Some(st)) if !s.is_empty() => cmd.reports.push(PlanStep { label: s, status: st }),
        (Some(_), None) => return Err("--step needs --status".into()),
        (None, Some(_)) => return Err("--status needs --step".into()),
        _ => {}
    }
    if cmd.declare.is_empty() && cmd.reports.is_empty() {
        return Err("nothing to report".into());
    }
    if cmd.declare.len() > MAX_TASKS {
        return Err("too many plan steps".into());
    }
    Ok(cmd)
}

/// Minimal POSIX-ish word splitting: quotes, backslashes, and the operators ; && || | as words.
fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has = true;
                for d in chars.by_ref() {
                    if d == '\'' {
                        break;
                    }
                    cur.push(d);
                }
            }
            '"' => {
                has = true;
                while let Some(d) = chars.next() {
                    match d {
                        '"' => break,
                        '\\' => {
                            if let Some(e) = chars.next() {
                                cur.push(e)
                            }
                        }
                        _ => cur.push(d),
                    }
                }
            }
            '\\' => {
                if let Some(e) = chars.next() {
                    cur.push(e);
                    has = true;
                }
            }
            ';' | '|' | '&' | '\n' => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
                let mut op = c.to_string();
                if matches!(c, '|' | '&') && chars.peek() == Some(&c) {
                    op.push(chars.next().unwrap());
                }
                out.push(op);
            }
            c if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

fn is_op(w: &str) -> bool {
    matches!(w, ";" | "&&" | "||" | "|" | "&" | "\n")
}

/// Find every `wfl progress ...` invocation inside a shell command and merge them in order.
/// Returns None when the command contains no valid invocation (the command is then ignored).
pub fn find_in_command(command: &str) -> Option<ProgressCmd> {
    if !command.contains("progress") {
        return None; // fast path: nearly every command
    }
    let words = split_words(command);
    let mut merged = ProgressCmd::default();
    let mut found = false;
    let mut i = 0;
    while i + 1 < words.len() {
        let w = &words[i];
        let base = w.rsplit('/').next().unwrap_or(w);
        let at_cmd_start = i == 0 || is_op(&words[i - 1]);
        if at_cmd_start && base == "wfl" && words[i + 1] == "progress" {
            let end = words[i + 2..].iter().position(|w| is_op(w)).map(|p| i + 2 + p).unwrap_or(words.len());
            if let Ok(c) = parse_args(&words[i + 2..end]) {
                merged.declare.extend(c.declare);
                merged.reports.extend(c.reports);
                found = true;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    found.then_some(merged)
}

/// Stable task id for a step label: same text (case/space-insensitive) → same id.
pub fn step_id(label: &str) -> String {
    let norm: String = label.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut h: u64 = 0xcbf29ce484222325;
    for b in norm.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("p-{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plan_and_step() {
        let c = find_in_command(r#"wfl progress --plan "Prepare data" 'Rust export' Tests"#).unwrap();
        assert_eq!(c.declare, ["Prepare data", "Rust export", "Tests"]);
        let c = find_in_command(r#"cd /x && wfl progress --step "Rust testing" --status active"#).unwrap();
        assert_eq!(c.reports, [PlanStep { label: "Rust testing".into(), status: TaskStatus::InProgress }]);
    }

    #[test]
    fn chained_invocations_merge_in_order() {
        let c = find_in_command(
            "wfl progress --step A --status done && /usr/local/bin/wfl progress --step B --status active; cargo test",
        )
        .unwrap();
        assert_eq!(c.reports.len(), 2);
        assert_eq!(c.reports[1].label, "B");
    }

    #[test]
    fn ignores_other_commands_and_mentions() {
        assert!(find_in_command("cargo test -- progress").is_none());
        assert!(find_in_command("echo wfl progress --step A --status done").is_none(), "not at command start");
        assert!(find_in_command("grep 'wfl progress' README.md").is_none());
        assert!(find_in_command("wfl progress --step A --status nonsense").is_none());
    }

    #[test]
    fn step_ids_are_stable_and_valid() {
        assert_eq!(step_id("Rust  Testing"), step_id("rust testing"));
        assert_ne!(step_id("A"), step_id("B"));
        assert!(crate::event::valid_id(&step_id("Ünïcode step")));
    }
}
