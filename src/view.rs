//! Dashboard view model: active initiatives × work orders × associated sessions.
//! Pure function of (backlog, state, now) — easy to test, nothing invented.

use crate::backlog::{Project, WoKey};
use crate::event::TaskStatus;
use crate::spool::{self, Loss};
use crate::state::{associate_segment, liveness, IDLE_AFTER_US, Association, Liveness, Segment, Session, State, WoIndex};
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

/// One observed-activity block (WO-P14): what was observed, never a planned task.
#[derive(Serialize)]
pub struct ActivityView {
    pub label: &'static str,
    /// `current`: the latest block while recent activity supports it; else `observed`.
    pub state: &'static str,
    pub since_us: u64,
    pub last_us: u64,
}

/// Observed-activity blocks shown per execution segment.
pub const ACTIVITY_SHOWN: usize = 8;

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
    /// "agent_plan" (blocks), "observed_activity" (activity) or "none".
    pub plan_source: &'static str,
    /// Observed activity of this segment, latest `ACTIVITY_SHOWN` runs, only without a plan.
    pub activity: Vec<ActivityView>,
    /// Earlier runs of this segment not shown.
    #[serde(skip_serializing_if = "is_zero")]
    pub activity_earlier: usize,
    pub reported_complete: bool,
    /// Events of this session known to be lost (spool overflow, unreadable, rejected).
    /// Present means: this session's history is incomplete.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost: Option<Loss>,
    /// Start of the execution segment this view shows (0 = the first); Assign/unlink act on it.
    pub segment_start: u64,
    /// Present when the agent split the session into several segments (`wfl wo`, WO-P11).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<SegmentView>,
    /// The session was removed by the session cap once and came back with later events: what
    /// is shown lacks its earlier history.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub earlier_removed: bool,
}

#[derive(Serialize)]
pub struct SegmentView {
    pub index: usize,
    pub count: usize,
    pub start_us: u64,
    /// None while this is the current segment.
    pub end_us: Option<u64>,
    /// "agent declared WO-B2" — how this segment began (None for the first).
    pub started_by: Option<String>,
    /// "switched to WO-B2" — how it ended (None while current).
    pub ended_by: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn declared_text(d: &Option<String>) -> String {
    d.as_deref().map(|w| format!("agent declared {w}")).unwrap_or_else(|| "agent declared no work order".into())
}

/// Last activity of a segment: a closed one ends at its switch, the current one at the last event.
fn segment_activity(s: &Session, seg: &Segment) -> u64 {
    seg.end.unwrap_or(s.last_ts)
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

fn evicted_keys(state: &State) -> std::collections::HashSet<&str> {
    state.eviction_log.iter().map(|e| e.key.as_str()).collect()
}

/// Retention evidence of one project (`GET /p/<id>/retention`): which of its sessions are held,
/// and which were removed by the session cap. Lets a verifier tell a retained session from a
/// legitimately evicted one from one that is missing without explanation.
#[derive(Serialize)]
pub struct RetentionView {
    /// Session keys of this project currently held.
    pub retained: Vec<String>,
    /// Unassigned sessions of this project removed by the cap (exact).
    pub unassigned_removed: u64,
    /// Removed unassigned sessions not counted per project (may include this project's).
    pub unassigned_removed_unattributed: u64,
    /// Per-session eviction records of this project, oldest first.
    pub evictions: Vec<EvictionView>,
    /// Records dropped from the (all-project) eviction log; older evictions may lack a record.
    pub records_dropped: u64,
}

#[derive(Serialize)]
pub struct EvictionView {
    pub key: String,
    pub evicted_us: u64,
    pub last_us: u64,
    pub linked: bool,
}

pub fn retention(p: &Project, state: &State) -> RetentionView {
    let mine = |r: &Option<String>| r.as_deref() == Some(p.repo.as_str());
    RetentionView {
        retained: state.sessions.iter().filter(|(_, s)| mine(&s.repo)).map(|(k, _)| k.clone()).collect(),
        unassigned_removed: state.evicted_unassigned_for(&p.repo),
        unassigned_removed_unattributed: state.evicted_unassigned_for(""),
        evictions: state
            .eviction_log
            .iter()
            .filter(|e| mine(&e.repo))
            .map(|e| EvictionView { key: e.key.clone(), evicted_us: e.evicted_us, last_us: e.last_us, linked: e.linked })
            .collect(),
        records_dropped: state.eviction_log_dropped,
    }
}

/// Sessions of one WO of one project, newest first, with `last_ts < before`.
/// Built from that project alone, like `project()`. `None` if the WO is not active in it.
pub fn history(p: &Project, state: &State, loss: &spool::Stats, now_us: u64, wo: &str, before: u64, limit: usize) -> Option<HistoryPage> {
    let projects = std::slice::from_ref(p);
    let idx = Backlog(projects);
    let key = WoKey::parse(wo).filter(|k| k.repo == p.repo && idx.exists(k))?;
    let key = key.as_string();
    let mut found: Vec<(u64, &Session, Segment)> = Vec::new();
    for s in state.sessions.values().filter(|s| s.repo.as_deref() == Some(p.repo.as_str())) {
        for seg in s.segments() {
            let at = segment_activity(s, &seg);
            if at < before && matches!(associate_segment(s, &seg, &idx).0, Association::Assigned { ref wo, .. } if *wo == key) {
                found.push((at, s, seg));
            }
        }
    }
    found.sort_by_key(|(t, _, _)| std::cmp::Reverse(*t));
    let limit = limit.clamp(1, MAX_HISTORY_PAGE);
    let more = found.len() > limit;
    let evicted = evicted_keys(state);
    let sessions: Vec<SessionView> = found
        .iter()
        .take(limit)
        .map(|(_, s, seg)| {
            let (assoc, conflict) = associate_segment(s, seg, &idx);
            let mut v = session_view(s, seg, &assoc, conflict, now_us);
            v.lost = loss.session(&v.key);
            v.earlier_removed = evicted.contains(v.key.as_str());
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
    /// Unassigned sessions of this project removed by the session cap (exact, durable).
    pub unassigned_removed: u64,
    /// Removed unassigned sessions that could not be counted per project (unknown directory, or
    /// beyond `MAX_COUNTED_REPOS`); shown on every project page, as they may include this one.
    pub unassigned_removed_unattributed: u64,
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

fn session_view(s: &Session, seg: &Segment, assoc: &Association, conflict: Option<String>, now: u64) -> SessionView {
    let live = liveness(s, now);
    // A closed segment's "in progress"/"blocked" is only its last reported state.
    let stale = matches!(live, Liveness::Disconnected | Liveness::Ended) || seg.end.is_some();
    let all = s.segments();
    let segment = (all.len() > 1).then(|| SegmentView {
        index: seg.index,
        count: all.len(),
        start_us: if seg.start == 0 { s.first_ts } else { seg.start },
        end_us: seg.end,
        started_by: seg.declared.as_ref().map(declared_text),
        ended_by: all.get(seg.index + 1).and_then(|n| n.declared.as_ref()).map(|d| match d {
            Some(w) => format!("switched to {w}"),
            None => "agent declared no work order".into(),
        }),
    });
    let blocks: Vec<BlockView> = s
        .tasks_in(seg)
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
    // WO-P14: without a plan, show what was observed. Only the latest run may be current, and
    // only while the session is working and that run is recent.
    let (activity, activity_earlier) = if blocks.is_empty() {
        let runs: Vec<_> = s.activity_in(seg).collect();
        let skip = runs.len().saturating_sub(ACTIVITY_SHOWN);
        let n = runs.len();
        let current = |i: usize, last: u64| i + 1 == n && seg.end.is_none() && live == Liveness::Working && now.saturating_sub(last) <= IDLE_AFTER_US;
        let v = runs
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(i, r)| ActivityView {
                label: r.category.label(),
                state: if current(i, r.last_ts) { "current" } else { "observed" },
                since_us: r.first_ts,
                last_us: r.last_ts,
            })
            .collect();
        (v, skip)
    } else {
        (Vec::new(), 0)
    };
    let plan_source = if !blocks.is_empty() {
        "agent_plan"
    } else if !activity.is_empty() {
        "observed_activity"
    } else {
        "none"
    };
    let (src, reason) = match assoc {
        Association::Assigned { source, .. } => (Some(*source), None),
        Association::Unassigned { reason } => (None, Some(reason.clone())),
    };
    SessionView {
        key: s.key(),
        provider: s.provider.as_str(),
        session_short: s.session_id.chars().take(8).collect(),
        liveness: live,
        last_seen_us: segment_activity(s, seg),
        last_tool: s.last_tool.clone(),
        waiting_reason: s.waiting_reason.clone(),
        assoc_source: src,
        unassigned_reason: reason,
        conflict,
        repo: s.repo.clone(),
        blocks,
        plan_source,
        activity,
        activity_earlier,
        reported_complete,
        lost: None,
        segment_start: seg.start,
        segment,
        earlier_removed: false,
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
    let evicted = evicted_keys(state);
    for s in state.sessions.values() {
        // Isolation: a session belongs to the project its own directory resolves to, or to none.
        if !s.repo.as_deref().is_some_and(|r| monitored.contains(r)) {
            if now_us.saturating_sub(s.last_ts) <= UNASSIGNED_WINDOW_US {
                unregistered_sessions += 1;
            }
            continue;
        }
        for seg in s.segments() {
            let (assoc, conflict) = associate_segment(s, &seg, &idx);
            let at = segment_activity(s, &seg);
            let mut sv = session_view(s, &seg, &assoc, conflict, now_us);
            sv.earlier_removed = evicted.contains(sv.key.as_str());
            match &assoc {
                Association::Assigned { wo, .. } => by_wo.entry(wo.clone()).or_default().push((at, sv)),
                Association::Unassigned { .. } => {
                    if now_us.saturating_sub(at) <= UNASSIGNED_WINDOW_US {
                        unassigned.push(sv)
                    }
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
            unassigned_removed: state.evicted_unassigned_for(&p.repo),
            unassigned_removed_unattributed: state.evicted_unassigned_for(""),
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
            agent_checked: false,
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

    // ----- WO-P9 remediation: bounded history, never silently missing ---------------------
    fn lim(soft: usize, hard: usize, recent_us: u64) -> crate::state::Limits {
        crate::state::Limits { soft, hard, recent_us }
    }
    fn wo1() -> String {
        WoKey { repo: A.into(), initiative: "INIT".into(), wo: "WO-1".into() }.as_string()
    }
    fn evicted_log(st: &State) -> Vec<&str> {
        st.eviction_log.iter().map(|e| e.key.trim_start_matches("claude:")).collect()
    }

    #[test]
    fn recent_sessions_survive_a_cap_full_of_linked_history() {
        let p = project(A, "WO-1");
        let idx = Backlog(std::slice::from_ref(&p));
        let mut st = State::default();
        for i in 1..=4u64 {
            start_at(&mut st, &format!("l{i}"), A, Some("WO-1"), i * 1_000);
        }
        start_at(&mut st, "u-old", A, None, 500);
        start_at(&mut st, "u-new", A, None, 90_000); // unlinked, but recent
        st.prune_with(100_000, DAY, &idx, lim(4, 5, 20_000));
        assert!(st.sessions.contains_key("claude:u-new"), "a recent session is protected whatever its link");
        assert_eq!(evicted_log(&st), ["u-old", "l1"], "unprotected first: tier 1, then the oldest linked");
        assert_eq!(st.evicted_unassigned_for(A), 1);
        assert_eq!(st.evicted_for(&wo1()), (1, false));
        let v = project_page(&p, &st);
        assert_eq!(v.projects[0].unassigned_removed, 1, "shown on the project page");
        let r = retention(&p, &st);
        assert_eq!(r.retained.len(), 4);
        assert_eq!(r.evictions.iter().map(|e| (e.key.as_str(), e.linked)).collect::<Vec<_>>(), [("claude:u-old", false), ("claude:l1", true)]);
    }

    #[test]
    fn above_the_hard_cap_recent_sessions_go_oldest_first_and_are_counted() {
        let p = project(A, "WO-1");
        let mut st = State::default();
        for (i, (sid, wo)) in [("a", Some("WO-1")), ("b", None), ("c", Some("WO-1")), ("d", None), ("e", None)].into_iter().enumerate() {
            start_at(&mut st, sid, A, wo, (i as u64 + 1) * 1_000);
        }
        st.prune_with(6_000, DAY, &Backlog(std::slice::from_ref(&p)), lim(2, 3, 10_000));
        assert_eq!(evicted_log(&st), ["a", "b"], "the hard cap overrides protection: oldest first, linked or not");
        assert_eq!((st.evicted_unassigned_for(A), st.evicted_for(&wo1()).0), (1, 1));
        assert_eq!(st.sessions.len(), 3);
        // Forced evictions are disclosed: on the WO, on the project, and per session.
        let v = project_page(&p, &st);
        let w = &v.projects[0].initiatives[0].work_orders[0];
        assert_eq!((w.removed_by_limit, v.projects[0].unassigned_removed), (1, 1));
        assert_eq!(retention(&p, &st).evictions.iter().map(|e| (e.key.as_str(), e.linked)).collect::<Vec<_>>(), [("claude:a", true), ("claude:b", false)]);
    }

    #[test]
    fn above_the_hard_cap_live_sessions_outlast_ended_ones() {
        let p = project(A, "WO-1");
        let mut st = State::default();
        for (i, sid) in ["live-old", "ended-mid", "live-new", "ended-new"].into_iter().enumerate() {
            start_at(&mut st, sid, A, Some("WO-1"), (i as u64 + 1) * 1_000);
        }
        for (sid, ts) in [("ended-mid", 2_500), ("ended-new", 4_500)] {
            let mut e = ev_at(sid, A, Some("WO-1"), ts);
            e.kind = Kind::SessionEnd { reason: None };
            st.apply(&e);
        }
        st.prune_with(6_000, DAY, &Backlog(std::slice::from_ref(&p)), lim(1, 2, 10_000));
        assert_eq!(evicted_log(&st), ["ended-mid", "ended-new"], "ended sessions go first, though one is newer than a live one");
        assert!(st.sessions.contains_key("claude:live-old") && st.sessions.contains_key("claude:live-new"));
        assert_eq!(st.evicted_for(&wo1()).0, 2, "and are disclosed");
    }

    #[test]
    fn session_limit_and_restart_keep_recent_sessions_and_count_evictions_once() {
        let dir = std::env::temp_dir().join(format!("wfl-p9r-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = project(A, "WO-1");
        let idx = || Backlog(std::slice::from_ref(&p));
        let l = lim(4, 5, 20_000);
        let mut store = crate::store::Store::open(&dir, 1 << 20).unwrap();
        let mut st = State::default();
        let add = |st: &mut State, store: &mut crate::store::Store, e: Event| {
            st.apply(&e);
            store.append(&e, st).unwrap();
        };
        for i in 1..=4u64 {
            add(&mut st, &mut store, ev_at(&format!("l{i}"), A, Some("WO-1"), i * 1_000)); // fill the cap
        }
        add(&mut st, &mut store, ev_at("u", A, None, 50_000));
        let mut end = ev_at("u", A, None, 50_001);
        end.kind = Kind::SessionEnd { reason: None };
        add(&mut st, &mut store, end);
        // kill -9 the moment the session ends, restart: replay, then the startup prune.
        drop(store);
        let (mut back, _) = crate::store::Store::replay(&dir);
        back.prune_with(51_000, DAY, &idx(), l);
        assert!(back.sessions.contains_key("claude:u"), "the soak's failure: the just-ended session survives the restart");
        assert_eq!((evicted_log(&back), back.evicted_for(&wo1()).0), (vec!["l1"], 1), "room is made from old history, and counted");
        // Later, no longer recent, it is evicted — counted. Crash before that is checkpointed:
        // replay rebuilds it from the log and the startup prune evicts it again, counted once.
        let mut store = crate::store::Store::open(&dir, 1 << 20).unwrap();
        add(&mut back, &mut store, ev_at("n", A, Some("WO-1"), 199_000));
        drop(store);
        back.prune_with(200_000, DAY, &idx(), l);
        assert_eq!((back.evicted_unassigned_for(A), evicted_log(&back)), (1, vec!["l1", "u"]));
        let (mut again, _) = crate::store::Store::replay(&dir);
        again.prune_with(200_000, DAY, &idx(), l);
        assert_eq!((again.evicted_unassigned_for(A), again.evicted_for(&wo1()).0, again.sessions.len()), (1, 1, 4));
        assert!(!again.sessions.contains_key("claude:u") && evicted_log(&again).contains(&"u"));
        // Log rotation (checkpoint) and another restart: the evidence is durable, no double count.
        let mut store = crate::store::Store::open(&dir, 1 << 20).unwrap();
        store.checkpoint(&again).unwrap();
        drop(store);
        let (mut back2, rep) = crate::store::Store::replay(&dir);
        assert!(rep.from_checkpoint);
        back2.prune_with(300_000, DAY, &idx(), l);
        assert_eq!((back2.evicted_unassigned_for(A), back2.evicted_for(&wo1()).0, back2.sessions.len()), (1, 1, 4));
        assert!(evicted_log(&back2).contains(&"u"));
        // A late event re-creates the evicted session: it is flagged incomplete, and evicting
        // it again does not count it twice.
        let mut late = ev_at("u", A, None, 300_500);
        late.kind = Kind::Stop;
        back2.apply(&late);
        let v = project_page(&p, &back2);
        assert!(v.unassigned.iter().any(|s| s.session_short == "u" && s.earlier_removed), "earlier history marked as removed");
        back2.prune_with(400_000, DAY, &idx(), l);
        assert_eq!(back2.evicted_unassigned_for(A), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn eviction_evidence_is_bounded_and_counters_stay_exact() {
        let mut st = State::default();
        let n = crate::state::MAX_EVICTION_LOG as u64 + 100;
        for i in 0..n {
            start_at(&mut st, &format!("s{i}"), A, None, 1_000 + i);
        }
        // Repositories beyond the counted ones share the unattributed counter.
        for i in 0..crate::state::MAX_COUNTED_REPOS {
            st.evicted_unassigned.insert(format!("/r{i}"), 0);
        }
        start_at(&mut st, "elsewhere", "/nonexistent-wfl/z", None, 500);
        st.prune_with(1_000_000, DAY, &Backlog(&[]), lim(1, 1, 0));
        assert_eq!(st.eviction_log.len(), crate::state::MAX_EVICTION_LOG);
        assert_eq!(st.eviction_log_dropped, n - crate::state::MAX_EVICTION_LOG as u64, "n + 1 sessions, 1 kept");
        assert_eq!(st.evicted_unassigned_for(A) + st.evicted_unassigned_for(""), n, "exact although records were dropped");
        assert_eq!(st.evicted_unassigned.len(), crate::state::MAX_COUNTED_REPOS + 1, "no unbounded growth");
        // A verifier can see that evidence expired: beyond this point a session without a
        // record is not provably evicted.
        let r = retention(&project(A, "WO-1"), &st);
        assert_eq!((r.records_dropped, r.evictions.len()), (100, crate::state::MAX_EVICTION_LOG), "the oldest (other project) record expired first");
        assert_eq!(r.unassigned_removed + r.unassigned_removed_unattributed, n, "counters exact although records expired");
        assert_eq!(r.unassigned_removed, 0, "this project came after the counted ones…");
        let v = project_page(&project(A, "WO-1"), &st);
        assert_eq!(v.projects[0].unassigned_removed_unattributed, n, "…so its page shows the shared count instead of nothing");
    }

    #[test]
    fn retention_evidence_is_isolated_per_project() {
        let (pa, pb) = (project(A, "WO-1"), project("/nonexistent-wfl/b", "WO-1"));
        let mut st = State::default();
        start_at(&mut st, "a-old", A, None, 1_000);
        start_at(&mut st, "b-old", "/nonexistent-wfl/b", None, 1_100);
        start_at(&mut st, "a-new", A, None, 5_000);
        start_at(&mut st, "b-new", "/nonexistent-wfl/b", None, 5_100);
        st.prune_with(9_000, DAY, &Backlog(&[pa.clone(), pb.clone()]), lim(2, 2, 0));
        let ra = retention(&pa, &st);
        assert_eq!((ra.retained.clone(), ra.unassigned_removed), (vec!["claude:a-new".to_string()], 1));
        assert_eq!(ra.evictions.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["claude:a-old"]);
        assert!(!serde_json::to_string(&ra).unwrap().contains("b-"), "nothing of the other project");
    }

    // ----- WO-P11: agent-declared work order, split by time ---------------------------------
    fn apply(st: &mut State, sid: &str, ts: u64, kind: Kind) {
        let mut e = ev_at(sid, A, None, ts);
        e.event_id = format!("{sid}-{ts}-{}", serde_json::to_string(&kind).unwrap().len());
        e.kind = kind;
        st.apply(&e);
    }
    fn task(id: &str, label: &str, status: Option<crate::event::TaskStatus>) -> Kind {
        Kind::TaskUpsert { task_id: id.into(), subject: Some(label.into()), status }
    }
    fn declare(wo: Option<&str>) -> Kind {
        Kind::DeclareWo { wo: wo.map(Into::into) }
    }
    /// (label, status) of the sessions shown for one WO, as "S1:completed,S2:unknown".
    fn row(v: &View, wo: &str) -> Vec<(String, Option<&'static str>, String)> {
        let w = v.projects[0].initiatives[0].work_orders.iter().find(|w| w.id == wo).unwrap();
        w.sessions
            .iter()
            .map(|s| {
                let blocks: Vec<String> = s.blocks.iter().map(|b| format!("{}:{}", b.label, b.status)).collect();
                (s.session_short.clone(), s.assoc_source, blocks.join(","))
            })
            .collect()
    }
    fn wkey(wo: &str) -> String {
        WoKey { repo: A.into(), initiative: "INIT".into(), wo: wo.into() }.as_string()
    }
    use crate::event::TaskStatus as T;

    fn act(c: crate::event::Category) -> Kind {
        Kind::Activity { tool: "Bash".into(), category: Some(c) }
    }
    fn acts(v: &View, wo: &str) -> Vec<Vec<(&'static str, &'static str)>> {
        let w = v.projects[0].initiatives[0].work_orders.iter().find(|w| w.id == wo).unwrap();
        w.sessions.iter().map(|s| s.activity.iter().map(|a| (a.label, a.state)).collect()).collect()
    }

    #[test]
    fn observed_activity_is_shown_without_a_plan_and_only_the_latest_is_current() {
        use crate::event::Category::*;
        let p = project(A, "WO-1");
        let mut st = State::default();
        start_at(&mut st, "ac", A, Some("WO-1"), 1_000);
        for (i, c) in [Explore, Explore, Implement, Test, Git].into_iter().enumerate() {
            apply(&mut st, "ac", 2_000 + i as u64 * 1_000, act(c));
        }
        let v = super::project(&p, &st, &spool::Stats::default(), 7_000);
        let s = &v.projects[0].initiatives[0].work_orders[0].sessions[0];
        assert_eq!(s.plan_source, "observed_activity");
        assert!(s.blocks.is_empty() && !s.reported_complete, "activity never becomes plan blocks");
        assert_eq!(acts(&v, "WO-1")[0], [("Explore", "observed"), ("Implement", "observed"), ("Test", "observed"), ("Git", "current")]);
        // End of turn: nothing is current any more.
        apply(&mut st, "ac", 8_000, Kind::Stop);
        let v = super::project(&p, &st, &spool::Stats::default(), 9_000);
        assert!(acts(&v, "WO-1")[0].iter().all(|a| a.1 == "observed"));
        // Silence: quiet, nothing current.
        apply(&mut st, "ac", 10_000, Kind::PromptSubmit);
        apply(&mut st, "ac", 11_000, act(Explore));
        let v = super::project(&p, &st, &spool::Stats::default(), 11_000 + IDLE_AFTER_US + 1);
        assert!(acts(&v, "WO-1")[0].iter().all(|a| a.1 == "observed"));
    }

    #[test]
    fn a_plan_wins_over_activity_and_renders_as_before() {
        use crate::event::Category::*;
        let p = project(A, "WO-1");
        let mut st = State::default();
        start_at(&mut st, "pl", A, Some("WO-1"), 1_000);
        apply(&mut st, "pl", 2_000, act(Explore));
        apply(&mut st, "pl", 3_000, task("1", "Plan step", None));
        let v = super::project(&p, &st, &spool::Stats::default(), 4_000);
        let s = &v.projects[0].initiatives[0].work_orders[0].sessions[0];
        assert_eq!(s.plan_source, "agent_plan");
        assert!(s.activity.is_empty());
        assert_eq!(row(&v, "WO-1")[0].2, "Plan step:pending");
    }

    #[test]
    fn activity_is_per_segment_and_the_latest_eight_are_kept() {
        use crate::event::Category::*;
        let p = project_wos(A, &["WO-1", "WO-2"]);
        let mut st = State::default();
        start_at(&mut st, "sg", A, Some("WO-1"), 1_000);
        apply(&mut st, "sg", 2_000, act(Explore));
        apply(&mut st, "sg", 3_000, declare(Some("WO-2")));
        for i in 0..10u64 {
            apply(&mut st, "sg", 4_000 + i * 100, act(if i % 2 == 0 { Implement } else { Test }));
        }
        let v = super::project(&p, &st, &spool::Stats::default(), 6_000);
        assert_eq!(acts(&v, "WO-1")[0], [("Explore", "observed")], "a closed segment has nothing current");
        let w2 = v.projects[0].initiatives[0].work_orders.iter().find(|w| w.id == "WO-2").unwrap();
        assert_eq!(w2.sessions[0].activity.len(), ACTIVITY_SHOWN);
        assert_eq!(w2.sessions[0].activity_earlier, 2);
        assert_eq!(w2.sessions[0].activity.last().map(|a| (a.label, a.state)), Some(("Test", "current")));
    }

    #[test]
    fn a_session_without_categorised_activity_has_no_source() {
        let p = project(A, "WO-1");
        let mut st = State::default();
        start_at(&mut st, "no", A, Some("WO-1"), 1_000);
        apply(&mut st, "no", 2_000, Kind::Activity { tool: "Bash".into(), category: None });
        let v = super::project(&p, &st, &spool::Stats::default(), 3_000);
        assert_eq!(v.projects[0].initiatives[0].work_orders[0].sessions[0].plan_source, "none");
    }

    #[test]
    fn declaration_splits_the_session_and_late_updates_stay_in_their_segment() {
        let p = project_wos(A, &["WO-1", "WO-2"]);
        let mut st = State::default();
        start_at(&mut st, "sx", A, Some("WO-1"), 1_000);
        apply(&mut st, "sx", 2_000, task("1", "Read", Some(T::Completed)));
        apply(&mut st, "sx", 3_000, task("2", "Draft", Some(T::InProgress)));
        apply(&mut st, "sx", 5_000, declare(Some("WO-2")));
        apply(&mut st, "sx", 6_000, task("3", "Extract", Some(T::InProgress)));
        // A late update to a WO-1 task arrives after the switch: it stays with WO-1.
        apply(&mut st, "sx", 7_000, Kind::TaskUpsert { task_id: "2".into(), subject: None, status: Some(T::Completed) });
        let v = super::project(&p, &st, &spool::Stats::default(), 8_000);
        assert_eq!(row(&v, "WO-1"), [("sx".to_string(), Some("env"), "Read:completed,Draft:completed".to_string())]);
        assert_eq!(row(&v, "WO-2"), [("sx".to_string(), Some("agent"), "Extract:in_progress".to_string())]);
        let w1 = &v.projects[0].initiatives[0].work_orders[0].sessions[0];
        let seg = w1.segment.as_ref().unwrap();
        assert_eq!((seg.index, seg.count, seg.end_us, seg.ended_by.as_deref()), (0, 2, Some(5_000), Some("switched to WO-2")));
        // A block still "in progress" in a closed segment is only its last reported state.
        apply(&mut st, "sx", 9_000, task("4", "Late", None)); // created now → WO-2
        apply(&mut st, "sx", 9_500, Kind::TaskUpsert { task_id: "2".into(), subject: None, status: Some(T::InProgress) });
        let v = super::project(&p, &st, &spool::Stats::default(), 10_000);
        assert_eq!(row(&v, "WO-1")[0].2, "Read:completed,Draft:unknown");
        assert_eq!(row(&v, "WO-2")[0].2, "Extract:in_progress,Late:pending");
    }

    #[test]
    fn manual_correction_applies_to_its_segment_only() {
        let p = project_wos(A, &["WO-1", "WO-2", "WO-3"]);
        let mut st = State::default();
        start_at(&mut st, "sm", A, Some("WO-1"), 1_000);
        apply(&mut st, "sm", 2_000, task("1", "A", None));
        apply(&mut st, "sm", 5_000, declare(Some("WO-2")));
        apply(&mut st, "sm", 6_000, task("2", "B", None));
        apply(&mut st, "sm", 7_000, Kind::Assign { wo: Some(wkey("WO-3")), segment: Some(5_000) });
        let v = super::project(&p, &st, &spool::Stats::default(), 8_000);
        assert_eq!(row(&v, "WO-1")[0].2, "A:pending", "first segment untouched");
        assert!(row(&v, "WO-2").is_empty());
        assert_eq!(row(&v, "WO-3"), [("sm".to_string(), Some("manual"), "B:pending".to_string())]);
        // A later declaration does not undo the correction of the earlier segment.
        apply(&mut st, "sm", 7_500, declare(Some("WO-1")));
        apply(&mut st, "sm", 7_600, Kind::Assign { wo: None, segment: None }); // unlink the first segment
        let v = super::project(&p, &st, &spool::Stats::default(), 8_000);
        assert_eq!(row(&v, "WO-3")[0].2, "B:pending");
        assert_eq!(row(&v, "WO-1").iter().map(|r| r.1).collect::<Vec<_>>(), [Some("agent")], "only the new WO-1 segment");
        assert_eq!(v.unassigned.iter().map(|s| (s.segment_start, s.unassigned_reason.as_deref())).collect::<Vec<_>>(), [(0, Some("manually unassigned"))]);
    }

    #[test]
    fn manual_assignment_does_not_block_a_later_declared_transition() {
        let p = project_wos(A, &["WO-1", "WO-2", "WO-3"]);
        let mut st = State::default();
        start_at(&mut st, "st", A, None, 1_000);
        apply(&mut st, "st", 2_000, task("1", "A", None));
        // The user links the session (its current segment) by hand…
        apply(&mut st, "st", 3_000, Kind::Assign { wo: Some(wkey("WO-1")), segment: None });
        // …and the agent later switches on purpose.
        apply(&mut st, "st", 4_000, declare(Some("WO-2")));
        apply(&mut st, "st", 5_000, task("2", "B", None));
        let v = super::project(&p, &st, &spool::Stats::default(), 6_000);
        assert_eq!(row(&v, "WO-1"), [("st".to_string(), Some("manual"), "A:pending".to_string())]);
        assert_eq!(row(&v, "WO-2"), [("st".to_string(), Some("agent"), "B:pending".to_string())]);
        // Correcting the new segment by hand, then another switch: the switch still takes effect.
        apply(&mut st, "st", 6_000, Kind::Assign { wo: Some(wkey("WO-3")), segment: Some(4_000) });
        apply(&mut st, "st", 7_000, declare(Some("WO-1")));
        apply(&mut st, "st", 8_000, task("3", "C", None));
        let v = super::project(&p, &st, &spool::Stats::default(), 9_000);
        assert_eq!(row(&v, "WO-3")[0].1, Some("manual"));
        assert_eq!(row(&v, "WO-1").iter().map(|r| (r.1, r.2.as_str())).collect::<Vec<_>>(), [(Some("agent"), "C:pending"), (Some("manual"), "A:pending")]);
    }

    #[test]
    fn redeclaring_after_a_manual_correction_is_a_transition() {
        // Found by the P11 smoke test: declare WO-2, user corrects to WO-3, agent declares WO-2
        // again — that is a switch away from the corrected WO and must open a new segment.
        let p = project_wos(A, &["WO-1", "WO-2", "WO-3"]);
        let mut st = State::default();
        start_at(&mut st, "sr", A, Some("WO-1"), 1_000);
        apply(&mut st, "sr", 2_000, declare(Some("WO-2")));
        apply(&mut st, "sr", 3_000, task("1", "A", None));
        apply(&mut st, "sr", 4_000, Kind::Assign { wo: Some(wkey("WO-3")), segment: Some(2_000) });
        apply(&mut st, "sr", 4_500, declare(Some("WO-2")));
        apply(&mut st, "sr", 5_000, task("2", "B", None));
        let v = super::project(&p, &st, &spool::Stats::default(), 6_000);
        assert_eq!(row(&v, "WO-3"), [("sr".to_string(), Some("manual"), "A:pending".to_string())], "the correction stays");
        assert_eq!(row(&v, "WO-2"), [("sr".to_string(), Some("agent"), "B:pending".to_string())], "the new declaration takes effect");
        // Without a correction, repeating a declaration is still no new segment.
        apply(&mut st, "sr", 5_500, declare(Some("WO-2")));
        assert_eq!(st.sessions["claude:sr"].segments().len(), 3);
        // A correction made after a repeat covers it (no retroactive split): replay-stable.
        let mut st2 = State::default();
        start_at(&mut st2, "sq", A, None, 1_000);
        apply(&mut st2, "sq", 2_000, declare(Some("WO-2")));
        apply(&mut st2, "sq", 2_500, declare(Some("WO-2")));
        apply(&mut st2, "sq", 3_000, Kind::Assign { wo: Some(wkey("WO-3")), segment: Some(2_000) });
        assert_eq!(st2.sessions["claude:sq"].segments().len(), 2);
    }

    #[test]
    fn unresolvable_or_empty_declarations_leave_their_segment_unassigned() {
        let p = project_wos(A, &["WO-1"]);
        let other = "/nonexistent-wfl/b";
        let mut st = State::default();
        start_at(&mut st, "su", A, Some("WO-1"), 1_000);
        apply(&mut st, "su", 2_000, declare(Some("WO-ZZ")));
        apply(&mut st, "su", 3_000, declare(None));
        apply(&mut st, "su", 4_000, declare(Some("WO-1"))); // back: a new segment
        let v = super::project(&p, &st, &spool::Stats::default(), 5_000);
        let reasons: Vec<_> = v.unassigned.iter().map(|s| (s.unassigned_reason.clone().unwrap(), s.conflict.is_some())).collect();
        assert_eq!(reasons.len(), 2);
        assert!(reasons.iter().any(|(r, c)| r.starts_with("agent declared WO-ZZ: ") && *c), "{reasons:?}");
        assert!(reasons.iter().any(|(r, c)| r == "agent declared no work order" && !*c), "{reasons:?}");
        assert_eq!(row(&v, "WO-1").len(), 2, "first and last segment");
        // Isolation: a WO that exists only in another project resolves to nothing here.
        let mut st2 = State::default();
        start_at(&mut st2, "si", A, Some("WO-1"), 1_000);
        apply(&mut st2, "si", 2_000, declare(Some("WO-9")));
        let both = [p.clone(), project_wos(other, &["WO-9"])];
        let v = build(&both, &st2, 3_000);
        assert!(v.unassigned.iter().any(|s| s.unassigned_reason.as_deref().is_some_and(|r| r.starts_with("agent declared WO-9"))));
    }

    #[test]
    fn segments_take_their_true_place_in_time_and_survive_replay() {
        let p = project_wos(A, &["WO-1", "WO-2", "WO-3"]);
        let mut st = State::default();
        start_at(&mut st, "so", A, Some("WO-1"), 1_000);
        apply(&mut st, "so", 6_000, task("3", "After", None));
        apply(&mut st, "so", 2_000, task("1", "Before", None));
        apply(&mut st, "so", 5_000, declare(Some("WO-2"))); // delivered late (e.g. from the spool)
        apply(&mut st, "so", 4_000, declare(Some("WO-3"))); // even later, but older
        apply(&mut st, "so", 4_500, task("2", "Middle", None));
        apply(&mut st, "so", 5_500, declare(Some("WO-2"))); // same WO again: no new segment
        let check = |st: &State| {
            let v = super::project(&p, st, &spool::Stats::default(), 9_000);
            (row(&v, "WO-1")[0].2.clone(), row(&v, "WO-3")[0].2.clone(), row(&v, "WO-2")[0].2.clone())
        };
        let expect = ("Before:pending".to_string(), "Middle:pending".to_string(), "After:pending".to_string());
        assert_eq!(check(&st), expect);
        assert_eq!(st.sessions["claude:so"].segments().len(), 3);
        let back: State = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(check(&back), expect, "checkpoint round-trip");
    }

    #[test]
    fn evicting_a_split_session_is_recorded_for_every_wo_it_touched() {
        let p = project_wos(A, &["WO-1", "WO-2"]);
        let mut st = State::default();
        start_at(&mut st, "e1", A, Some("WO-1"), 1_000);
        apply(&mut st, "e1", 2_000, declare(Some("WO-2")));
        start_at(&mut st, "e2", A, Some("WO-1"), 3_000);
        st.prune_with_cap(4_000, DAY, &Backlog(std::slice::from_ref(&p)), 1);
        assert!(!st.sessions.contains_key("claude:e1"));
        assert_eq!((st.evicted_for(&wkey("WO-1")).0, st.evicted_for(&wkey("WO-2")).0), (1, 1));
    }
}
