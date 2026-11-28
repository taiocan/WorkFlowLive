//! Dashboard view model: active initiatives × work orders × associated sessions.
//! Pure function of (backlog, state, now) — easy to test, nothing invented.

use crate::backlog::{Project, WoKey};
use crate::event::TaskStatus;
use crate::spool::{self, Loss};
use crate::state::{associate, liveness, Association, Liveness, Session, State, WoIndex};
use serde::Serialize;

pub struct Backlog<'a>(pub &'a [Project]);

impl WoIndex for Backlog<'_> {
    fn active_in_repo(&self, repo: &str) -> Vec<WoKey> {
        self.0
            .iter()
            .filter(|p| p.repo == repo)
            .flat_map(|p| {
                p.initiatives.iter().filter(|i| i.active).flat_map(move |i| {
                    i.work_orders.iter().map(move |w| WoKey { repo: p.repo.clone(), initiative: i.id.clone(), wo: w.id.clone() })
                })
            })
            .collect()
    }
    fn exists(&self, key: &WoKey) -> bool {
        self.active_in_repo(&key.repo).contains(key)
    }
}

#[derive(Serialize)]
pub struct BlockView {
    pub label: String,
    /// pending | in_progress | completed | blocked | unknown (last reported active/blocked, session no longer live)
    pub status: &'static str,
}

#[derive(Serialize)]
pub struct SessionView {
    pub key: String,
    pub provider: &'static str,
    pub session_short: String,
    pub liveness: Liveness,
    pub last_seen_us: u64,
    pub last_tool: Option<String>,
    pub waiting_reason: Option<String>,
    pub assoc_source: Option<&'static str>,
    pub unassigned_reason: Option<String>,
    pub conflict: Option<String>,
    pub repo: Option<String>,
    /// Empty = no structured plan → shown as unstructured activity.
    pub blocks: Vec<BlockView>,
    pub reported_complete: bool,
    /// Events of this session known to be lost (spool overflow, unreadable, rejected).
    /// Present means: this session's history is incomplete.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost: Option<Loss>,
}

#[derive(Serialize)]
pub struct WoView {
    pub key: String,
    pub id: String,
    pub title: String,
    pub backlog_status: Option<String>,
    pub backlog_status_source: &'static str,
    pub terminal: bool,
    pub discrepancy: Option<String>,
    /// The newest `MAX_SESSIONS_PER_WO` sessions; older ones via `/p/<id>/history`.
    pub sessions: Vec<SessionView>,
    /// Stored sessions older than the ones shown.
    pub earlier_count: usize,
    /// Sessions of this WO removed by the storage limit (retention policy tier 3).
    pub removed_by_limit: usize,
    /// `removed_by_limit` is a lower bound (the eviction record itself was trimmed).
    pub removed_is_lower_bound: bool,
}

#[derive(Serialize)]
pub struct HistoryPage {
    pub now_us: u64,
    pub wo: String,
    pub sessions: Vec<SessionView>,
    /// Cursor for the next page (`before=`), if more exist.
    pub next_before: Option<u64>,
}

pub const MAX_HISTORY_PAGE: usize = 50;

/// Sessions of one WO of one project, newest first, with `last_ts < before`.
/// Built from that project alone, like `project()`. `None` if the WO is not active in it.
pub fn history(p: &Project, state: &State, loss: &spool::Stats, now_us: u64, wo: &str, before: u64, limit: usize) -> Option<HistoryPage> {
    let projects = std::slice::from_ref(p);
    let idx = Backlog(projects);
    let key = WoKey::parse(wo).filter(|k| k.repo == p.repo && idx.exists(k))?;
    let key = key.as_string();
    let mut found: Vec<(u64, &Session)> = state
        .sessions
        .values()
        .filter(|s| s.repo.as_deref() == Some(p.repo.as_str()) && s.last_ts < before)
        .filter(|s| matches!(associate(s, &idx).0, Association::Assigned { ref wo, .. } if *wo == key))
        .map(|s| (s.last_ts, s))
        .collect();
    found.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    let limit = limit.clamp(1, MAX_HISTORY_PAGE);
    let more = found.len() > limit;
    let sessions: Vec<SessionView> = found
        .iter()
        .take(limit)
        .map(|(_, s)| {
            let (assoc, conflict) = associate(s, &idx);
            let mut v = session_view(s, &assoc, conflict, now_us);
            v.lost = loss.session(&v.key);
            v
        })
        .collect();
    let next_before = if more { sessions.last().map(|s| s.last_seen_us) } else { None };
    Some(HistoryPage { now_us, wo: key, sessions, next_before })
}

#[derive(Serialize)]
pub struct InitiativeView {
    pub id: String,
    pub work_orders: Vec<WoView>,
}

#[derive(Serialize)]
pub struct ProjectView {
    /// Events of this project known to be lost (totals, including sessions no longer listed).
    pub lost: Loss,
    /// Lost events whose project could not be determined (shown on every project page).
    pub unattributed_lost: u64,
    pub id: String,
    pub name: String,
    pub repo: String,
    pub initiatives: Vec<InitiativeView>,
}

#[derive(Serialize)]
pub struct AssignOption {
    pub key: String,
    pub label: String,
}

#[derive(Serialize)]
pub struct View {
    pub now_us: u64,
    pub projects: Vec<ProjectView>,
    pub unassigned: Vec<SessionView>,
    pub assign_options: Vec<AssignOption>,
    /// Recent sessions whose directory is not an enabled project. Counted only: they are never
    /// attributed to, or shown in, any project. Omitted from project pages, where it would
    /// leak other projects' activity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unregistered_sessions: Option<usize>,
}

#[derive(Serialize)]
pub struct OverviewProject {
    pub id: String,
    pub name: String,
    pub active_initiatives: usize,
    pub link: String,
}

/// The `/` page: enabled projects and links only — no session data.
#[derive(Serialize)]
pub struct Overview {
    pub projects: Vec<OverviewProject>,
    pub unregistered_sessions: usize,
    /// Lost events from directories that are not enabled projects (count only).
    pub lost_elsewhere: u64,
    pub unattributed_lost: u64,
}

pub fn overview(projects: &[Project], state: &State, loss: &spool::Stats, now_us: u64) -> Overview {
    let enabled: std::collections::HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    Overview {
        projects: projects
            .iter()
            .map(|p| OverviewProject {
                id: p.id.clone(),
                name: p.name.clone(),
                active_initiatives: p.initiatives.iter().filter(|i| i.active).count(),
                link: format!("/p/{}", p.id),
            })
            .collect(),
        unregistered_sessions: build(projects, state, now_us).unregistered_sessions.unwrap_or(0),
        lost_elsewhere: loss
            .projects
            .iter()
            .filter(|(id, _)| !enabled.contains(id.as_str()) && id.as_str() != spool::UNATTRIBUTED)
            .map(|(_, l)| l.total())
            .sum(),
        unattributed_lost: loss.project(spool::UNATTRIBUTED).total(),
    }
}

/// One project's page, built from that project alone: sessions of any other project are not
/// monitored in this build, so they cannot appear, be assigned, or be counted.
pub fn project(p: &Project, state: &State, loss: &spool::Stats, now_us: u64) -> View {
    let mut v = build(std::slice::from_ref(p), state, now_us);
    v.unregistered_sessions = None;
    for pv in &mut v.projects {
        pv.lost = loss.project(&pv.id);
        pv.unattributed_lost = loss.project(spool::UNATTRIBUTED).total();
        for i in &mut pv.initiatives {
            for w in &mut i.work_orders {
                for sv in &mut w.sessions {
                    sv.lost = loss.session(&sv.key);
                }
            }
        }
    }
    for sv in &mut v.unassigned {
        sv.lost = loss.session(&sv.key);
    }
    v
}

fn session_view(s: &Session, assoc: &Association, conflict: Option<String>, now: u64) -> SessionView {
    let live = liveness(s, now);
    let stale = matches!(live, Liveness::Disconnected | Liveness::Ended);
    let blocks: Vec<BlockView> = s
        .visible_tasks()
        .map(|t| BlockView {
            label: t.label.clone().unwrap_or_else(|| format!("Task {}", t.id)),
            status: match t.status {
                TaskStatus::Pending => "pending",
                TaskStatus::InProgress if stale => "unknown",
                TaskStatus::InProgress => "in_progress",
                TaskStatus::Completed => "completed",
                TaskStatus::Blocked if stale => "unknown",
                TaskStatus::Blocked => "blocked",
                TaskStatus::Deleted => "pending",
            },
        })
        .collect();
    let reported_complete = !blocks.is_empty() && blocks.iter().all(|b| b.status == "completed");
    let (src, reason) = match assoc {
        Association::Assigned { source, .. } => (Some(*source), None),
        Association::Unassigned { reason } => (None, Some(reason.clone())),
    };
    SessionView {
        key: s.key(),
        provider: s.provider.as_str(),
        session_short: s.session_id.chars().take(8).collect(),
        liveness: live,
        last_seen_us: s.last_ts,
        last_tool: s.last_tool.clone(),
        waiting_reason: s.waiting_reason.clone(),
        assoc_source: src,
        unassigned_reason: reason,
        conflict,
        repo: s.repo.clone(),
        blocks,
        reported_complete,
        lost: None,
    }
}

/// Sessions shown per WO / in the unassigned tray.
const MAX_SESSIONS_PER_WO: usize = 3;
const UNASSIGNED_WINDOW_US: u64 = 12 * 3600 * 1_000_000;

pub fn build(projects: &[Project], state: &State, now_us: u64) -> View {
    let idx = Backlog(projects);
    let mut by_wo: std::collections::HashMap<String, Vec<(u64, SessionView)>> = Default::default();
    let mut unassigned = Vec::new();
    let mut unregistered_sessions = 0;
    let monitored: std::collections::HashSet<&str> = projects.iter().map(|p| p.repo.as_str()).collect();
    for s in state.sessions.values() {
        // Isolation: a session belongs to the project its own directory resolves to, or to none.
        if !s.repo.as_deref().is_some_and(|r| monitored.contains(r)) {
            if now_us.saturating_sub(s.last_ts) <= UNASSIGNED_WINDOW_US {
                unregistered_sessions += 1;
            }
            continue;
        }
        let (assoc, conflict) = associate(s, &idx);
        let sv = session_view(s, &assoc, conflict, now_us);
        match &assoc {
            Association::Assigned { wo, .. } => by_wo.entry(wo.clone()).or_default().push((s.last_ts, sv)),
            Association::Unassigned { .. } => {
                if now_us.saturating_sub(s.last_ts) <= UNASSIGNED_WINDOW_US {
                    unassigned.push(sv)
                }
            }
        }
    }
    unassigned.sort_by_key(|s| std::cmp::Reverse(s.last_seen_us));

    let mut assign_options = Vec::new();
    let projects_v = projects
        .iter()
        .map(|p| ProjectView {
            lost: Loss::default(),
            unattributed_lost: 0,
            id: p.id.clone(),
            name: p.name.clone(),
            repo: p.repo.clone(),
            initiatives: p
                .initiatives
                .iter()
                .filter(|i| i.active)
                .map(|i| InitiativeView {
                    id: i.id.clone(),
                    work_orders: i
                        .work_orders
                        .iter()
                        .map(|w| {
                            let key = WoKey { repo: p.repo.clone(), initiative: i.id.clone(), wo: w.id.clone() }.as_string();
                            assign_options.push(AssignOption {
                                key: key.clone(),
                                label: format!("{} · {} · {} {}", p.name, i.id, w.id, w.title),
                            });
                            let mut sessions = by_wo.remove(&key).unwrap_or_default();
                            sessions.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
                            let earlier_count = sessions.len().saturating_sub(MAX_SESSIONS_PER_WO);
                            let (removed_by_limit, removed_is_lower_bound) = state.evicted_for(&key);
                            WoView {
                                earlier_count,
                                removed_by_limit,
                                removed_is_lower_bound,
                                key,
                                id: w.id.clone(),
                                title: w.title.clone(),
                                backlog_status: w.status_text.clone(),
                                backlog_status_source: w.status_source,
                                terminal: w.terminal,
                                discrepancy: w.discrepancy.clone(),
                                sessions: sessions.into_iter().take(MAX_SESSIONS_PER_WO).map(|(_, s)| s).collect(),
                            }
                        })
                        .collect(),
                })
                .collect(),
        })
        .filter(|p| !p.initiatives.is_empty())
        .collect();
    View { now_us, projects: projects_v, unassigned, assign_options, unregistered_sessions: Some(unregistered_sessions) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Initiative, WorkOrder};
    use crate::event::{Event, Kind, Provider, CONTRACT_VERSION};

    fn project(repo: &str, wo: &str) -> Project {
        project_wos(repo, &[wo])
    }
    fn project_wos(repo: &str, wos: &[&str]) -> Project {
        Project {
            id: crate::registry::project_id(repo),
            repo: repo.into(),
            name: repo.rsplit('/').next().unwrap().into(),
            backlog_dir: None,
            initiatives: vec![Initiative {
                id: "INIT".into(),
                dir: String::new(),
                active: true,
                work_orders: wos
                    .iter()
                    .map(|wo| WorkOrder {
                        id: wo.to_string(),
                        title: "T".into(),
                        file: String::new(),
                        status_text: Some("PENDING".into()),
                        status: Some("PENDING".into()),
                        status_source: "readme",
                        terminal: false,
                        discrepancy: None,
                    })
                    .collect(),
            }],
        }
    }
    fn start(st: &mut State, sid: &str, cwd: &str, wo_env: Option<&str>) {
        start_at(st, sid, cwd, wo_env, 1_000)
    }
    fn start_at(st: &mut State, sid: &str, cwd: &str, wo_env: Option<&str>, ts: u64) {
        st.apply(&ev_at(sid, cwd, wo_env, ts));
    }
    fn ev_at(sid: &str, cwd: &str, wo_env: Option<&str>, ts: u64) -> Event {
        Event {
            v: CONTRACT_VERSION,
            event_id: format!("e-{sid}-{ts}"),
            ts_us: ts,
            provider: Provider::Claude,
            session_id: sid.into(),
            cwd: Some(cwd.into()),
            wo_env: wo_env.map(Into::into),
            agent_pid: None,
            agent_start: None,
            kind: Kind::SessionStart,
        }
    }
    const DAY: u64 = 24 * 3600 * 1_000_000;
    const A: &str = "/nonexistent-wfl/a";

    #[test]
    fn unregistered_sessions_are_counted_never_attributed() {
        // Paths that don't exist resolve to themselves (no .git above them).
        let (a, b) = ("/nonexistent-wfl/a", "/nonexistent-wfl/b");
        let mut st = State::default();
        start(&mut st, "s-a", a, Some("WO-1"));
        start(&mut st, "s-b", b, Some("WO-1")); // same WO id, other (unregistered) project
        start(&mut st, "s-b2", b, None);
        let v = build(&[project(a, "WO-1")], &st, 2_000);
        let shown: Vec<&str> = v.projects[0].initiatives[0].work_orders[0].sessions.iter().map(|s| s.session_short.as_str()).collect();
        assert_eq!(shown, ["s-a"], "the unregistered project's WO-1 session is not routed into project a");
        assert!(v.unassigned.is_empty());
        assert_eq!(v.unregistered_sessions, Some(2));
        assert!(!serde_json::to_string(&v).unwrap().contains("s-b"), "nothing about it is exposed");
    }

    #[test]
    fn unregistering_keeps_history_and_reregistering_restores_it() {
        let a = "/nonexistent-wfl/a";
        let mut st = State::default();
        start(&mut st, "s-a", a, Some("WO-1"));
        assert_eq!(build(&[], &st, 2_000).unregistered_sessions, Some(1), "unregistered: hidden, state untouched");
        assert!(st.sessions.contains_key("claude:s-a"));
        let v = build(&[project(a, "WO-1")], &st, 2_000);
        assert_eq!(v.projects[0].initiatives[0].work_orders[0].sessions.len(), 1, "back after re-registration");
        assert_eq!(v.projects[0].id, crate::registry::project_id(a));
    }

    #[test]
    fn retention_keeps_active_history_then_grace_period() {
        let p = project(A, "WO-1");
        let mut st = State::default();
        start_at(&mut st, "linked", A, Some("WO-1"), DAY);
        start_at(&mut st, "loose", A, None, DAY);
        // 10 days later: the unlinked session ages out, the active-WO session does not.
        st.prune(11 * DAY, 7 * DAY, &Backlog(std::slice::from_ref(&p)));
        assert!(st.sessions.contains_key("claude:linked") && !st.sessions.contains_key("claude:loose"));
        // Initiative closes (WO no longer active): kept for 7 more days, then removed.
        st.prune(17 * DAY, 7 * DAY, &Backlog(&[]));
        assert!(st.sessions.contains_key("claude:linked"), "grace period after the link ends");
        st.prune(19 * DAY, 7 * DAY, &Backlog(&[]));
        assert!(!st.sessions.contains_key("claude:linked"));
    }

    #[test]
    fn cap_evicts_by_tier_and_records_active_history_loss() {
        let p = project_wos(A, &["WO-1", "WO-2"]);
        let only1 = project(A, "WO-1");
        let mut st = State::default();
        start_at(&mut st, "t3-old", A, Some("WO-1"), 1_000);
        start_at(&mut st, "t3-mid", A, Some("WO-1"), 2_000);
        start_at(&mut st, "t3-new", A, Some("WO-1"), 3_000);
        start_at(&mut st, "t2", A, Some("WO-2"), 9_000);
        st.prune(10_000, DAY, &Backlog(std::slice::from_ref(&p))); // t2 seen linked to active WO-2
        start_at(&mut st, "t1", A, None, 9_500); // never linked, newest of all
        // WO-2's initiative is gone; cap 4 → only the never-linked session goes.
        st.prune_with_cap(11_000, DAY, &Backlog(std::slice::from_ref(&only1)), 4);
        assert!(!st.sessions.contains_key("claude:t1"), "tier 1 first even though newest");
        assert_eq!(st.sessions.len(), 4);
        st.prune_with_cap(11_000, DAY, &Backlog(std::slice::from_ref(&only1)), 3);
        assert!(!st.sessions.contains_key("claude:t2"), "then tier 2");
        assert!(st.evicted.is_empty(), "no active history lost yet");
        st.prune_with_cap(11_000, DAY, &Backlog(std::slice::from_ref(&only1)), 2);
        assert!(!st.sessions.contains_key("claude:t3-old"), "tier 3 oldest last");
        let key = WoKey { repo: A.into(), initiative: "INIT".into(), wo: "WO-1".into() }.as_string();
        assert_eq!(st.evicted_for(&key), (1, false));
        let v = build(std::slice::from_ref(&only1), &st, 12_000);
        let w = &v.projects[0].initiatives[0].work_orders[0];
        assert_eq!((w.removed_by_limit, w.earlier_count, w.sessions.len()), (1, 0, 2));
        // Replaying the log re-creates the session; evicting it again does not double-count.
        st.apply(&ev_at("t3-old", A, Some("WO-1"), 1_000));
        st.apply(&ev_at("t3-old", A, Some("WO-1"), 1_001));
        st.prune_with_cap(11_000, DAY, &Backlog(std::slice::from_ref(&only1)), 2);
        assert_eq!(st.evicted_for(&key).0, 1);
    }

    #[test]
    fn history_pages_reach_every_session_once() {
        let p = project(A, "WO-1");
        let mut st = State::default();
        for i in 1..=7u64 {
            start_at(&mut st, &format!("s{i}"), A, Some("WO-1"), i * 1_000);
        }
        start_at(&mut st, "other", "/nonexistent-wfl/b", Some("WO-1"), 5_500);
        let v = project_page(&p, &st);
        let w = &v.projects[0].initiatives[0].work_orders[0];
        assert_eq!((w.sessions.len(), w.earlier_count), (3, 4));
        let key = w.key.clone();
        let mut seen = Vec::new();
        let mut before = w.sessions.last().unwrap().last_seen_us;
        loop {
            let page = history(&p, &st, &spool::Stats::default(), 9_000, &key, before, 3).unwrap();
            seen.extend(page.sessions.iter().map(|s| s.session_short.clone()));
            match page.next_before {
                Some(b) => before = b,
                None => break,
            }
        }
        assert_eq!(seen, ["s4", "s3", "s2", "s1"], "older sessions, newest first, each once, no other project");
        assert!(history(&p, &st, &spool::Stats::default(), 9_000, "/nonexistent-wfl/b::INIT::WO-1", u64::MAX, 3).is_none(), "other project's WO");
    }

    fn project_page(p: &Project, st: &State) -> View {
        super::project(p, st, &spool::Stats::default(), 9_000)
    }

    #[test]
    fn history_and_eviction_records_survive_checkpoint_and_replay() {
        let dir = std::env::temp_dir().join(format!("wfl-p2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = project(A, "WO-1");
        let idx = || Backlog(std::slice::from_ref(&p));
        let mut store = crate::store::Store::open(&dir, 1 << 20).unwrap();
        let mut st = State::default();
        for i in 1..=6u64 {
            let e = ev_at(&format!("s{i}"), A, Some("WO-1"), i * 1_000);
            st.apply(&e);
            store.append(&e, &st).unwrap();
        }
        st.prune_with_cap(7_000, DAY, &idx(), 5);
        store.checkpoint(&st).unwrap();
        let e = ev_at("s7", A, Some("WO-1"), 7_000); // after the checkpoint, in the log only
        st.apply(&e);
        store.append(&e, &st).unwrap();
        drop(store);
        let (mut back, _) = crate::store::Store::replay(&dir);
        back.prune_with_cap(8_000, DAY, &idx(), 6);
        let key = WoKey { repo: A.into(), initiative: "INIT".into(), wo: "WO-1".into() }.as_string();
        assert_eq!(back.evicted_for(&key), (1, false), "eviction record persisted, not double-counted");
        let h = history(&p, &back, &spool::Stats::default(), 9_000, &key, u64::MAX, 50).unwrap();
        let ids: Vec<_> = h.sessions.iter().map(|s| s.session_short.as_str()).collect();
        assert_eq!(ids, ["s7", "s6", "s5", "s4", "s3", "s2"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
