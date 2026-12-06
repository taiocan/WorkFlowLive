//! Agent process identity, used to reconcile sessions whose final hook events were lost.
//!
//! The hook walks up its own process ancestry to the agent (`claude` / `codex`) and records
//! (pid, start time). The collector later checks whether *that* process — same pid AND same
//! start time, so PID reuse can't fool it — still exists. If not, the session has ended.
//! Long-lived hosts (e.g. `codex app-server`) serve many sessions, so their liveness says
//! nothing about one session. When the walk meets a host it stops and records nothing: a host is
//! shared, and whatever started it (e.g. the first Codex TUI, in any project) is not this
//! session's process (WO-P13). When no agent process is identified, nothing is reconciled.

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

fn is_host(cmd: &str) -> bool {
    cmd.contains("app-server") || cmd.contains("exec-server")
}

fn is_agent(provider: Provider, comm: &str, cmd: &str) -> bool {
    if is_host(cmd) {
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
    walk(provider, std::os::unix::process::parent_id(), |pid| Some((stat(pid)?, cmdline(pid))))
}

/// The ancestry walk, over `lookup(pid) -> ((ppid, start, comm), cmdline)`.
fn walk(provider: Provider, mut pid: u32, lookup: impl Fn(u32) -> Option<((u32, u64, String), String)>) -> Option<(u32, u64)> {
    for _ in 0..16 {
        if pid <= 1 {
            return None;
        }
        let ((ppid, start, comm), cmd) = lookup(pid)?;
        if is_host(&cmd) {
            return None; // shared by many sessions: nothing above it identifies this one
        }
        if is_agent(provider, &comm, &cmd) {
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

    /// pid → (ppid, start, comm, cmdline)
    type Proc<'a> = (u32, u32, u64, &'a str, &'a str);
    fn tree<'a>(procs: &'a [Proc<'a>]) -> impl Fn(u32) -> Option<((u32, u64, String), String)> + 'a {
        move |pid| procs.iter().find(|p| p.0 == pid).map(|p| ((p.1, p.2, p.3.to_string()), p.4.to_string()))
    }

    #[test]
    fn a_hook_under_a_shared_codex_host_records_no_agent() {
        // Codex 0.174: TUI(6331, another project) → daemon → app-server → shell → hook
        let procs = [
            (6331, 5720, 17249, "codex", "codex --yolo"),
            (6575, 6331, 17250, "codex", "/x/codex app-server daemon pid-update-loop"),
            (240465, 6575, 90000, "codex", "/x/codex app-server --listen unix://"),
            (500, 240465, 95000, "bash", "/bin/sh -c /x/wfl-hook codex"),
        ];
        assert_eq!(walk(Provider::Codex, 500, tree(&procs)), None, "the TUI that started the host is not this session's");
    }

    #[test]
    fn a_hook_run_directly_by_its_agent_records_it() {
        let procs = [(7000, 1, 42, "codex", "codex exec hi"), (7001, 7000, 43, "bash", "/bin/sh -c wfl-hook codex")];
        assert_eq!(walk(Provider::Codex, 7001, tree(&procs)), Some((7000, 42)));
        let procs = [(8000, 1, 50, "claude", "claude"), (8001, 8000, 51, "bash", "/bin/sh -c wfl-hook claude")];
        assert_eq!(walk(Provider::Claude, 8001, tree(&procs)), Some((8000, 50)));
    }
}
