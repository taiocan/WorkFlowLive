//! Dashboard view model: active initiatives × work orders × associated sessions.
//! Pure function of (backlog, state, now) — easy to test, nothing invented.

use crate::backlog::{Project, WoKey};
use crate::event::TaskStatus;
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
    pub sessions: Vec<SessionView>,
}

#[derive(Serialize)]
pub struct InitiativeView {
    pub id: String,
    pub work_orders: Vec<WoView>,
}

#[derive(Serialize)]
pub struct ProjectView {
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
    }
}

/// Sessions shown per WO / in the unassigned tray.
const MAX_SESSIONS_PER_WO: usize = 3;
const UNASSIGNED_WINDOW_US: u64 = 12 * 3600 * 1_000_000;

pub fn build(projects: &[Project], state: &State, now_us: u64) -> View {
    let idx = Backlog(projects);
    let mut by_wo: std::collections::HashMap<String, Vec<(u64, SessionView)>> = Default::default();
    let mut unassigned = Vec::new();
    for s in state.sessions.values() {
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
                            WoView {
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
    View { now_us, projects: projects_v, unassigned, assign_options }
}
