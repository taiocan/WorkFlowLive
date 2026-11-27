//! Agent process identity, used to reconcile sessions whose final hook events were lost.
//!
//! The hook walks up its own process ancestry to the agent (`claude` / `codex`) and records
//! (pid, start time). The collector later checks whether *that* process — same pid AND same
//! start time, so PID reuse can't fool it — still exists. If not, the session has ended.
//! Long-lived hosts (e.g. `codex app-server`) are skipped: their liveness says nothing about
//! one session. When no agent process is identified, nothing is reconciled.

use crate::event::Provider;
use std::fs;

/// (ppid, starttime, comm) from /proc/<pid>/stat.
fn stat(pid: u32) -> Option<(u32, u64, String)> {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let comm = s[open + 1..close].to_string();
    let rest: Vec<&str> = s[close + 1..].split_whitespace().collect();
    // rest[0] = state (field 3), rest[1] = ppid (field 4), rest[19] = starttime (field 22)
    Some((rest.get(1)?.parse().ok()?, rest.get(19)?.parse().ok()?, comm))
}

fn cmdline(pid: u32) -> String {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| b.split(|&c| c == 0).map(|w| String::from_utf8_lossy(w).into_owned()).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

fn is_agent(provider: Provider, comm: &str, cmd: &str) -> bool {
    if cmd.contains("app-server") || cmd.contains("exec-server") {
        return false;
    }
    match provider {
        Provider::Claude => comm == "claude" || (comm == "node" && cmd.contains("claude-code")),
        Provider::Codex => comm == "codex" || (comm == "node" && cmd.contains("codex")),
        Provider::Sim => false,
    }
}

/// Find the agent process above the current process: (pid, start time).
pub fn agent_process(provider: Provider) -> Option<(u32, u64)> {
    let mut pid = std::os::unix::process::parent_id();
    for _ in 0..16 {
        if pid <= 1 {
            return None;
        }
        let (ppid, start, comm) = stat(pid)?;
        if is_agent(provider, &comm, &cmdline(pid)) {
            return Some((pid, start));
        }
        pid = ppid;
    }
    None
}

/// True while the exact process (pid + start time) exists and is not a zombie.
pub fn alive(pid: u32, start: u64) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => {
            let Some(close) = s.rfind(')') else { return false };
            let rest: Vec<&str> = s[close + 1..].split_whitespace().collect();
            rest.first() != Some(&"Z") && rest.get(19).and_then(|v| v.parse::<u64>().ok()) == Some(start)
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_process_is_alive_and_start_time_must_match() {
        let me = std::process::id();
        let (_, start, _) = stat(me).unwrap();
        assert!(alive(me, start));
        assert!(!alive(me, start + 1), "a different start time means a different process");
        assert!(!alive(u32::MAX - 1, start));
    }

    #[test]
    fn hosts_are_never_agents() {
        assert!(!is_agent(Provider::Codex, "codex", "/x/codex app-server daemon"));
        assert!(is_agent(Provider::Codex, "codex", "codex exec hi"));
        assert!(is_agent(Provider::Claude, "claude", "claude"));
        assert!(!is_agent(Provider::Claude, "bash", "bash -c x"));
    }
}
