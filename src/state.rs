//! In-memory projection of contract events into sessions.
//!
//! Rules (see plan "Review corrections"):
//! * Dedup on `event_id`; order on producer timestamp. A stale event never overwrites a newer
//!   value — each field remembers the timestamp it was set at.
//! * `PlanSnapshot` replaces the plan wholesale (if newer); `TaskUpsert` edits one task.
//! * Session identity = provider + session_id. WO association is a separate, derived record,
//!   so reassignment never changes identity.
//! * No progress is inferred: task status is only ever what the agent reported.

use crate::backlog::{find_wo_ids, WoKey};
use crate::event::{Category, Event, Kind, Provider, TaskStatus};
use crate::progress::step_id;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;

const DEDUP_WINDOW: usize = 20_000;
/// Soft session cap: above it, sessions not active recently are evicted (see `State::prune`).
pub const MAX_SESSIONS: usize = 2_000;
/// Hard session cap: recently active sessions are evicted only above it.
pub const HARD_MAX_SESSIONS: usize = 2_200;
/// Sessions active within this period are protected from eviction up to the hard cap, whatever
/// their association, so a session can still be found (and assigned) the next day.
pub const RECENT_PROTECTION_US: u64 = 24 * 3600 * 1_000_000;
/// Per-session eviction evidence kept (oldest dropped first, and counted).
pub const MAX_EVICTION_LOG: usize = 5_000;
/// Projects with their own eviction counter; further repositories share the unattributed one.
pub const MAX_COUNTED_REPOS: usize = 512;

/// Session limits. Defaults above; `WFL_MAX_SESSIONS`, `WFL_HARD_MAX_SESSIONS` and
/// `WFL_RECENT_PROTECTION_S` override them (accelerated soak tests).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub soft: usize,
    pub hard: usize,
    pub recent_us: u64,
}

impl Limits {
    pub const DEFAULT: Limits = Limits { soft: MAX_SESSIONS, hard: HARD_MAX_SESSIONS, recent_us: RECENT_PROTECTION_US };

    pub fn from_env() -> Limits {
        static L: std::sync::OnceLock<Limits> = std::sync::OnceLock::new();
        *L.get_or_init(|| {
            let n = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
            let soft = n("WFL_MAX_SESSIONS").map(|v| v.max(1) as usize).unwrap_or(MAX_SESSIONS);
            let hard = n("WFL_HARD_MAX_SESSIONS").map(|v| v as usize).unwrap_or(HARD_MAX_SESSIONS).max(soft);
            let recent_us = n("WFL_RECENT_PROTECTION_S").map(|v| v * 1_000_000).unwrap_or(RECENT_PROTECTION_US);
            Limits { soft, hard, recent_us }
        })
    }
}

/// Evidence that one session was removed by the session cap.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Eviction {
    pub key: String,
    pub repo: Option<String>,
    pub evicted_us: u64,
    /// The session's last activity.
    pub last_us: u64,
    /// Whether it was linked to an active work order (counted on that WO) or not (counted on
    /// its project as an unassigned session).
    pub linked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    pub label: Option<String>,
    pub status: TaskStatus,
    pub ts_status: u64,
    pub ts_label: u64,
    /// Sort key: numeric task id when available, else first-seen time.
    pub order: u64,
    /// Earliest event time that reported this task. Decides its execution segment (WO-P11):
    /// a task stays in the segment it was created in, whatever arrives later.
    #[serde(default)]
    pub created_ts: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LastSignal {
    Started,
    /// Prompt, tool activity or plan change — the agent is doing something.
    Working,
    /// `Stop`: a turn ended; the agent is waiting for the user.
    TurnEnded,
    /// Permission prompt / notification.
    WaitingInput,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    None,
    Incremental,
    Snapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub provider: Provider,
    pub session_id: String,
    pub cwd: Option<String>,
    /// Canonical repository root (git root of cwd), resolved once.
    pub repo: Option<String>,
    pub wo_env: Option<String>,
    /// First WO id discovered from the plan; later different ids raise a conflict, never a switch.
    pub discovered: Option<String>,
    pub discovery_conflict: Option<String>,
    /// Manual association: Some(Some(key)) assigned, Some(None) explicitly unassigned.
    pub manual: Option<Option<String>>,
    pub ts_manual: u64,
    pub plan_mode: PlanMode,
    pub tasks: Vec<Task>,
    pub ts_snapshot: u64,
    pub first_ts: u64,
    pub last_ts: u64,
    pub last_signal: LastSignal,
    pub ts_signal: u64,
    pub last_tool: Option<String>,
    pub ended: Option<(u64, Option<String>)>,
    /// Agent process (pid, start time) last reported by the hook, and when.
    #[serde(default)]
    pub agent: Option<(u32, u64)>,
    #[serde(default)]
    pub ts_agent: u64,
    /// The Codex agent process (if any) was set under the WO-P13 rule. False in sessions
    /// loaded from a checkpoint written before it: their Codex process is cleared at startup.
    #[serde(default)]
    pub agent_checked: bool,
    /// Why the agent is waiting on the user ("permission" | "question"), if it said.
    #[serde(default)]
    pub waiting_reason: Option<String>,
    /// Last time a prune saw this session linked to a WO in an active initiative (retention, WO-P2).
    #[serde(default)]
    pub ts_active_link: u64,
    /// Agent declarations (`wfl wo`, WO-P11) in time order: (ts, WO reference, None = no WO).
    /// Each one that changes the declared WO starts a new execution segment.
    #[serde(default)]
    pub declarations: Vec<(u64, Option<String>)>,
    /// Manual corrections of later segments: segment start → (ts, WO key or None).
    /// The first segment's correction is `manual` / `ts_manual`.
    #[serde(default)]
    pub manual_seg: BTreeMap<u64, (u64, Option<String>)>,
    /// Observed activity (WO-P14): consecutive tool calls of one category merged into runs,
    /// oldest first, at most `MAX_ACTIVITY_RUNS`.
    #[serde(default)]
    pub activity: VecDeque<ActivityRun>,
    /// Runs dropped from the front by that bound.
    #[serde(default)]
    pub activity_dropped: u64,
}

/// Bound on observed-activity runs kept per session (the view shows the latest 8 per segment).
pub const MAX_ACTIVITY_RUNS: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityRun {
    pub category: Category,
    pub first_ts: u64,
    pub last_ts: u64,
    pub count: u32,
}

/// One execution segment of a session (WO-P11): from `start` (0 = session start) until the next
/// declaration (`end`). `declared` is None for the first segment, else what the agent declared.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub index: usize,
    pub start: u64,
    pub end: Option<u64>,
    pub declared: Option<Option<String>>,
}

impl Session {
    fn new(provider: Provider, session_id: String, ts: u64) -> Self {
        Session {
            provider,
            session_id,
            cwd: None,
            repo: None,
            wo_env: None,
            discovered: None,
            discovery_conflict: None,
            manual: None,
            ts_manual: 0,
            plan_mode: PlanMode::None,
            tasks: Vec::new(),
            ts_snapshot: 0,
            first_ts: ts,
            last_ts: ts,
            last_signal: LastSignal::Started,
            ts_signal: 0,
            last_tool: None,
            ended: None,
            agent: None,
            ts_agent: 0,
            agent_checked: false,
            waiting_reason: None,
            ts_active_link: 0,
            declarations: Vec::new(),
            manual_seg: BTreeMap::new(),
            activity: VecDeque::new(),
            activity_dropped: 0,
        }
    }

    /// Record one observed activity. It extends the last run when the category is the same and
    /// no declaration (segment boundary) lies between them; otherwise it starts a new run.
    /// An event older than the last run is not placed (delivery is in order in practice).
    fn observe(&mut self, category: Category, ts: u64) {
        if let Some(last) = self.activity.back_mut() {
            if ts < last.last_ts {
                return;
            }
            let boundary = self.declarations.iter().any(|(d, _)| *d > last.last_ts && *d <= ts);
            if last.category == category && !boundary {
                last.last_ts = ts;
                last.count = last.count.saturating_add(1);
                return;
            }
        }
        self.activity.push_back(ActivityRun { category, first_ts: ts, last_ts: ts, count: 1 });
        while self.activity.len() > MAX_ACTIVITY_RUNS {
            self.activity.pop_front();
            self.activity_dropped += 1;
        }
    }

    /// Observed-activity runs that started within `seg`.
    pub fn activity_in<'a>(&'a self, seg: &'a Segment) -> impl Iterator<Item = &'a ActivityRun> + 'a {
        self.activity.iter().filter(move |r| r.first_ts >= seg.start && seg.end.is_none_or(|e| r.first_ts < e))
    }

    pub fn key(&self) -> String {
        format!("{}:{}", self.provider.as_str(), self.session_id)
    }

    pub fn visible_tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.iter().filter(|t| t.status != TaskStatus::Deleted)
    }

    /// Execution segments, derived from the declarations. Always at least one.
    pub fn segments(&self) -> Vec<Segment> {
        let mut out = vec![Segment { index: 0, start: 0, end: None, declared: None }];
        for (ts, wo) in &self.declarations {
            let last = out.last_mut().unwrap();
            // The same WO declared again is no new segment — unless the user corrected this
            // segment by hand before it: then the declaration is an intentional transition
            // away from the corrected WO, and a correction must never block one.
            let corrected = self.manual_seg.get(&last.start).is_some_and(|(at, _)| at < ts);
            if last.declared.as_ref() == Some(wo) && !corrected {
                continue;
            }
            last.end = Some(*ts);
            let index = out.len();
            out.push(Segment { index, start: *ts, end: None, declared: Some(wo.clone()) });
        }
        out
    }

    /// Visible tasks created within `seg`.
    pub fn tasks_in<'a>(&'a self, seg: &'a Segment) -> impl Iterator<Item = &'a Task> + 'a {
        self.visible_tasks().filter(move |t| t.created_ts >= seg.start && seg.end.is_none_or(|e| t.created_ts < e))
    }

    /// Leave snapshot mode when incremental reports arrive (newer than the snapshot).
    /// Returns false if the update is older than the current snapshot and must be ignored.
    fn begin_incremental(&mut self, ts: u64) -> bool {
        if self.plan_mode == PlanMode::Snapshot {
            if ts <= self.ts_snapshot {
                return false;
            }
            self.tasks.clear();
        }
        self.plan_mode = PlanMode::Incremental;
        true
    }

    /// Create-or-update one task. A field only changes if this report is newer than the one
    /// that set it (`>=` lets several reports inside one event apply in order).
    fn upsert(&mut self, task_id: &str, subject: Option<&str>, status: Option<TaskStatus>, ts: u64, order: u64) {
        let idx = match self.tasks.iter().position(|t| t.id == task_id) {
            Some(i) => i,
            None => {
                self.tasks.push(Task {
                    id: task_id.to_string(),
                    label: None,
                    status: TaskStatus::Pending,
                    ts_status: 0,
                    ts_label: 0,
                    order,
                    created_ts: ts,
                });
                self.tasks.sort_by_key(|t| t.order);
                self.tasks.iter().position(|t| t.id == task_id).unwrap()
            }
        };
        let t = &mut self.tasks[idx];
        t.created_ts = t.created_ts.min(ts); // a creation delivered late still counts from its own time
        if let Some(st) = status {
            if ts >= t.ts_status && !(ts == t.ts_status && t.ts_status != 0 && st == TaskStatus::Pending) {
                t.status = st;
                t.ts_status = ts;
            }
        }
        if let Some(sub) = subject {
            if ts > t.ts_label || t.label.is_none() {
                t.label = Some(sub.to_string());
                t.ts_label = ts;
            }
        }
    }

    fn signal(&mut self, ts: u64, s: LastSignal) {
        if ts >= self.ts_signal {
            self.ts_signal = ts;
            self.last_signal = s;
        }
    }

    /// Re-check WO ids named by the first plan item.
    fn rediscover(&mut self) {
        let Some(first) = self.visible_tasks().next() else { return };
        let ids = first.label.as_deref().map(find_wo_ids).unwrap_or_default();
        match (&self.discovered, ids.len()) {
            (None, 1) => self.discovered = Some(ids[0].clone()),
            (None, n) if n > 1 => {
                self.discovery_conflict = Some(format!("first plan item names several work orders: {}", ids.join(", ")))
            }
            (Some(d), n) if n >= 1 && !ids.iter().any(|i| i == d) => {
                self.discovery_conflict =
                    Some(format!("plan was associated with {d} but now names {}", ids.join(", ")))
            }
            _ => {}
        }
    }
}

/// Walk up from `cwd` to the nearest directory containing `.git`; fall back to `cwd`.
pub fn repo_root(cwd: &str) -> String {
    let start = std::fs::canonicalize(cwd).unwrap_or_else(|_| Path::new(cwd).to_path_buf());
    let mut p: Option<&Path> = Some(&start);
    while let Some(d) = p {
        if d.join(".git").exists() {
            return d.to_string_lossy().into_owned();
        }
        p = d.parent();
    }
    start.to_string_lossy().into_owned()
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub sessions: BTreeMap<String, Session>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    /// Sessions of active-initiative WOs removed by the session cap: session key → WO key.
    /// Keyed by session so replaying the log and re-evicting never double-counts.
    #[serde(default)]
    pub evicted: BTreeMap<String, String>,
    /// True once `evicted` itself had to be trimmed: counts are then lower bounds.
    #[serde(default)]
    pub evicted_truncated: bool,
    /// Sessions not linked to an active WO removed by the session cap, per repository
    /// ("" = unknown directory, or beyond `MAX_COUNTED_REPOS`). Exact, never trimmed.
    #[serde(default)]
    pub evicted_unassigned: BTreeMap<String, u64>,
    /// Per-session evidence of every cap eviction, newest last, at most `MAX_EVICTION_LOG`.
    #[serde(default)]
    pub eviction_log: VecDeque<Eviction>,
    /// Records dropped from `eviction_log` (their counts remain in the counters).
    #[serde(default)]
    pub eviction_log_dropped: u64,
}

/// Retention policy (WO-P2), enforced by `State::prune`:
/// * A session linked to a WO in an active initiative is kept while it stays linked, plus
///   `max_age` after it was last seen linked (initiative closed, project unregistered, unlinked).
/// * Every other session is kept for `max_age` after its last event.
/// * Above the session cap, sessions are evicted in tiers, oldest first within a tier:
///   1. never linked to an active WO (unassigned, unregistered directories);
///   2. once linked, no longer (closed initiatives, unlinked);
///   3. currently linked to an active WO — last resort, and each one is recorded in `evicted`
///      so its WO can say that older history was removed.
pub const MAX_EVICTION_RECORDS: usize = 10_000;

impl State {
    /// Apply one event. Returns false for duplicates.
    pub fn apply(&mut self, e: &Event) -> bool {
        if self.seen.contains(&e.event_id) {
            return false;
        }
        self.seen.insert(e.event_id.clone());
        self.seen_order.push_back(e.event_id.clone());
        while self.seen_order.len() > DEDUP_WINDOW {
            if let Some(old) = self.seen_order.pop_front() {
                self.seen.remove(&old);
            }
        }

        let key = format!("{}:{}", e.provider.as_str(), e.session_id);
        let s = self.sessions.entry(key).or_insert_with(|| Session::new(e.provider, e.session_id.clone(), e.ts_us));
        let ts = e.ts_us;
        let is_admin = matches!(e.kind, Kind::Assign { .. });

        if !is_admin {
            s.first_ts = s.first_ts.min(ts);
            s.last_ts = s.last_ts.max(ts);
            if s.cwd.is_none() {
                if let Some(c) = &e.cwd {
                    s.cwd = Some(c.clone());
                    s.repo = Some(repo_root(c));
                }
            }
            if e.wo_env.is_some() && s.wo_env.is_none() {
                s.wo_env = e.wo_env.clone();
            }
            let agent = e.agent_pid.zip(e.agent_start);
            if e.provider == Provider::Codex {
                // WO-P13: Codex hooks may run under a shared app-server, where no process
                // identifies the session. The newest hook event decides, and one without an
                // agent clears it, retiring a process recorded from the shared host earlier.
                // (Reconciliation's own end event is not a hook event.)
                // A process from a hook that did not check for a shared host is not trusted.
                if ts >= s.ts_agent && !e.event_id.starts_with("reconcile:") {
                    s.agent = agent.filter(|_| e.agent_checked);
                    s.agent_checked = true;
                    s.ts_agent = ts;
                }
            } else if let Some(a) = agent {
                if ts >= s.ts_agent {
                    s.agent = Some(a);
                    s.ts_agent = ts;
                }
            }
            // Any newer agent event after an end means the session was resumed.
            if let Some((end_ts, _)) = s.ended {
                if ts > end_ts {
                    s.ended = None;
                }
            }
        }

        match &e.kind {
            Kind::SessionStart => s.signal(ts, LastSignal::Started),
            Kind::PromptSubmit => s.signal(ts, LastSignal::Working),
            Kind::Activity { tool, category } => {
                s.signal(ts, LastSignal::Working);
                if ts >= s.ts_signal {
                    s.last_tool = Some(tool.clone());
                }
                if let Some(c) = category {
                    s.observe(*c, ts);
                }
            }
            Kind::WaitingInput { reason } => {
                s.signal(ts, LastSignal::WaitingInput);
                if ts >= s.ts_signal {
                    s.waiting_reason = reason.clone();
                }
            }
            Kind::Stop => s.signal(ts, LastSignal::TurnEnded),
            Kind::SessionEnd { reason } => {
                if s.ended.as_ref().is_none_or(|(t, _)| ts > *t) && ts >= s.last_ts {
                    s.ended = Some((ts, reason.clone()));
                }
            }
            Kind::Assign { wo, segment } => match segment {
                None | Some(0) => {
                    if ts >= s.ts_manual {
                        s.ts_manual = ts;
                        s.manual = Some(wo.clone());
                    }
                }
                Some(start) => {
                    if s.manual_seg.get(start).is_none_or(|(t, _)| ts >= *t) {
                        s.manual_seg.insert(*start, (ts, wo.clone()));
                    }
                }
            },
            Kind::DeclareWo { wo } => {
                s.signal(ts, LastSignal::Working);
                // Kept in time order, so a declaration delivered late takes its true place.
                let entry = (ts, wo.clone());
                if !s.declarations.contains(&entry) {
                    let at = s.declarations.partition_point(|(t, _)| *t <= ts);
                    s.declarations.insert(at, entry);
                }
            }
            Kind::PlanSnapshot { steps } => {
                s.signal(ts, LastSignal::Working);
                if ts > s.ts_snapshot {
                    s.ts_snapshot = ts;
                    s.plan_mode = PlanMode::Snapshot;
                    // A step already in the previous snapshot keeps its creation time (segment).
                    let created = |label: &str| s.tasks.iter().find(|t| t.label.as_deref() == Some(label)).map(|t| t.created_ts);
                    let tasks: Vec<Task> = steps
                        .iter()
                        .enumerate()
                        .map(|(i, st)| Task {
                            id: format!("step-{}", i + 1),
                            label: Some(st.label.clone()),
                            status: st.status,
                            ts_status: ts,
                            ts_label: ts,
                            order: i as u64,
                            created_ts: created(&st.label).unwrap_or(ts).min(ts),
                        })
                        .collect();
                    s.tasks = tasks;
                    s.rediscover();
                }
            }
            Kind::TaskUpsert { task_id, subject, status } => {
                s.signal(ts, LastSignal::Working);
                if s.begin_incremental(ts) {
                    // Claude ids are numeric and give the plan order; otherwise first-seen order.
                    let order = task_id.parse::<u64>().unwrap_or(1_000_000 + ts);
                    s.upsert(task_id, subject.as_deref(), *status, ts, order);
                    s.rediscover();
                }
            }
            Kind::Progress { declare, reports } => {
                s.signal(ts, LastSignal::Working);
                if s.begin_incremental(ts) {
                    let mut n = 0u64;
                    for label in declare {
                        // Declaring a step never changes the status of an existing one.
                        s.upsert(&step_id(label), Some(label), None, ts, 1_000_000 + ts + n);
                        n += 1;
                    }
                    for r in reports {
                        s.upsert(&step_id(&r.label), Some(&r.label), Some(r.status), ts, 1_000_000 + ts + n);
                        n += 1;
                    }
                    s.rediscover();
                }
            }
        }
        true
    }

    /// Apply the retention policy (see `MAX_EVICTION_RECORDS` docs) with the default cap.
    pub fn prune(&mut self, now_us: u64, max_age_us: u64, idx: &dyn WoIndex) {
        self.prune_with(now_us, max_age_us, idx, Limits::from_env())
    }

    /// A single cap, no protection of recent sessions.
    pub fn prune_with_cap(&mut self, now_us: u64, max_age_us: u64, idx: &dyn WoIndex, cap: usize) {
        self.prune_with(now_us, max_age_us, idx, Limits { soft: cap, hard: cap, recent_us: 0 })
    }

    /// Above `lim.soft`, sessions are evicted in this order, oldest first within each group:
    /// tiers 1, 2, 3 of sessions not active within `lim.recent_us`, then — only while above
    /// `lim.hard`, which overrides the protection — recently active sessions regardless of
    /// tier: ended ones first, live ones last. Every eviction is counted
    /// (per WO, or per project for unassigned sessions) and recorded per session.
    pub fn prune_with(&mut self, now_us: u64, max_age_us: u64, idx: &dyn WoIndex, lim: Limits) {
        // Which sessions have a segment linked to an active WO right now (segment start → WO).
        let mut linked: BTreeMap<String, Vec<(u64, String)>> = BTreeMap::new();
        for (k, s) in &self.sessions {
            for seg in s.segments() {
                if let (Association::Assigned { wo, .. }, _) = associate_segment(s, &seg, idx) {
                    linked.entry(k.clone()).or_default().push((seg.start, wo));
                }
            }
        }
        for (k, s) in self.sessions.iter_mut() {
            if linked.contains_key(k) {
                s.ts_active_link = now_us;
            }
        }
        let last = |s: &Session| s.last_ts.max(s.ts_manual).max(s.ts_active_link);
        self.sessions.retain(|_, s| now_us.saturating_sub(last(s)) <= max_age_us);

        if self.sessions.len() > lim.soft {
            // (recent, tier, age key, session key): unprotected, lower tiers and older go first.
            // Order by the session's own activity: `ts_active_link` is "now" for every
            // linked session and would make tier 3 alphabetical instead of oldest-first.
            let mut order: Vec<(bool, u8, u64, String)> = self
                .sessions
                .iter()
                .map(|(k, s)| {
                    let at = s.last_ts.max(s.ts_manual);
                    let recent = now_us.saturating_sub(at) <= lim.recent_us;
                    let tier = if linked.contains_key(k) { 3 } else if s.ts_active_link > 0 { 2 } else { 1 };
                    // Among recent sessions (forced out only above the hard cap) ended ones go
                    // before live ones: a session still running is protected the longest.
                    let rank = if recent { u8::from(s.ended.is_none()) } else { tier };
                    (recent, rank, at, k.clone())
                })
                .collect();
            order.sort();
            // A session evicted before (it came back with a late event) is counted once.
            let known: HashSet<String> = self.eviction_log.iter().map(|e| e.key.clone()).collect();
            let mut left = self.sessions.len();
            for (recent, _, at, k) in order {
                if left <= lim.soft || (recent && left <= lim.hard) {
                    break;
                }
                let Some(s) = self.sessions.remove(&k) else { continue };
                left -= 1;
                let is_linked = linked.contains_key(&k);
                if is_linked {
                    // One record per linked segment, so each WO it touched can say so.
                    for (start, wo) in &linked[&k] {
                        let rec = if *start == 0 { k.clone() } else { format!("{k}@{start}") };
                        self.evicted.insert(rec, wo.clone());
                    }
                } else if !known.contains(&k) {
                    let mut repo = s.repo.clone().unwrap_or_default();
                    if !self.evicted_unassigned.contains_key(&repo) && self.evicted_unassigned.len() >= MAX_COUNTED_REPOS {
                        repo = String::new();
                    }
                    *self.evicted_unassigned.entry(repo).or_default() += 1;
                }
                self.eviction_log.push_back(Eviction { key: k, repo: s.repo.clone(), evicted_us: now_us, last_us: at, linked: is_linked });
            }
            while self.eviction_log.len() > MAX_EVICTION_LOG {
                self.eviction_log.pop_front();
                self.eviction_log_dropped += 1;
            }
        }
        // A session that is present again (e.g. resumed) is not "removed" any more.
        let present: Vec<String> =
            self.evicted.keys().filter(|k| self.sessions.contains_key(k.split('@').next().unwrap_or(k))).cloned().collect();
        for k in present {
            self.evicted.remove(&k);
        }
        while self.evicted.len() > MAX_EVICTION_RECORDS {
            let first = self.evicted.keys().next().cloned().unwrap();
            self.evicted.remove(&first);
            self.evicted_truncated = true;
        }
    }

    /// Sessions of `wo` removed by the session cap, and whether that number is a lower bound.
    pub fn evicted_for(&self, wo: &str) -> (usize, bool) {
        (self.evicted.values().filter(|w| *w == wo).count(), self.evicted_truncated)
    }

    /// Unassigned sessions of `repo` removed by the session cap (exact).
    pub fn evicted_unassigned_for(&self, repo: &str) -> u64 {
        self.evicted_unassigned.get(repo).copied().unwrap_or(0)
    }

    /// WO-P13 remediation, at startup: a Codex agent process recorded before the WO-P13 rule
    /// (checkpointed by an older collector) came from a hook that walked past the shared
    /// app-server, so it is demonstrably not the session's own. Clear it, so it can never end
    /// the session; the session's history is untouched. Returns the cleared session keys.
    pub fn clear_unchecked_codex_agents(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for s in self.sessions.values_mut().filter(|s| s.provider == Provider::Codex && !s.agent_checked) {
            if s.agent.take().is_some() {
                out.push(s.key());
            }
            s.agent_checked = true;
        }
        out
    }

    /// Sessions whose recorded agent process no longer exists although no `SessionEnd` arrived.
    /// Returns (provider, session_id, pid, start). Sessions without a known process are left alone.
    pub fn exited_agents(&self, alive: impl Fn(u32, u64) -> bool) -> Vec<(Provider, String, u32, u64)> {
        self.sessions
            .values()
            .filter(|s| s.ended.is_none())
            .filter_map(|s| s.agent.map(|(p, st)| (s, p, st)))
            .filter(|(_, p, st)| !alive(*p, *st))
            .map(|(s, p, st)| (s.provider, s.session_id.clone(), p, st))
            .collect()
    }
}

// ----- Association -----------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Association {
    Assigned { wo: String, source: &'static str },
    Unassigned { reason: String },
}

/// The active work orders known for one repository.
pub trait WoIndex {
    fn active_in_repo(&self, repo: &str) -> Vec<WoKey>;
    fn exists(&self, key: &WoKey) -> bool;
}

/// Resolve a WO reference ("WO-A3" or "BASELINE/WO-A3") within a repo.
fn resolve(idx: &dyn WoIndex, repo: &str, reference: &str) -> Result<WoKey, String> {
    let r = reference.trim();
    let (init, id) = match r.rsplit_once('/') {
        Some((i, w)) => (Some(i.trim()), w.trim()),
        None => (None, r),
    };
    let id_norm = crate::backlog::wo_id_at(&id.to_ascii_uppercase()).unwrap_or_else(|| id.to_ascii_uppercase());
    let hits: Vec<WoKey> = idx
        .active_in_repo(repo)
        .into_iter()
        .filter(|k| k.wo == id_norm && init.is_none_or(|i| k.initiative.eq_ignore_ascii_case(i)))
        .collect();
    match hits.len() {
        1 => Ok(hits.into_iter().next().unwrap()),
        0 => Err(format!("{r} is not an active work order in this repository")),
        _ => Err(format!(
            "{r} is ambiguous (initiatives: {}); use INITIATIVE/{id_norm}",
            hits.iter().map(|k| k.initiative.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Explicit env → plan discovery → unassigned. Manual assignment overrides all. Never guesses.
/// A manual correction made in the dashboard (always wins for its segment).
fn manual_association(s: &Session, manual: &Option<String>, idx: &dyn WoIndex) -> Association {
    match manual {
        Some(k) if WoKey::parse(k).is_some_and(|k| Some(&k.repo) != s.repo.as_ref()) => {
            Association::Unassigned { reason: "manually assigned to a work order in another project".into() }
        }
        Some(k) => match WoKey::parse(k).filter(|k| idx.exists(k)) {
            Some(key) => Association::Assigned { wo: key.as_string(), source: "manual" },
            None => Association::Unassigned { reason: "manually assigned work order is no longer active".into() },
        },
        None => Association::Unassigned { reason: "manually unassigned".into() },
    }
}

/// Association of one execution segment (WO-P11). The first segment follows the session rules
/// (`associate`); a later one: its manual correction, else what the agent declared.
pub fn associate_segment(s: &Session, seg: &Segment, idx: &dyn WoIndex) -> (Association, Option<String>) {
    let Some(declared) = &seg.declared else { return associate(s, idx) };
    if let Some((_, m)) = s.manual_seg.get(&seg.start) {
        return (manual_association(s, m, idx), None);
    }
    let Some(repo) = &s.repo else {
        return (Association::Unassigned { reason: "no working directory reported yet".into() }, None);
    };
    match declared {
        None => (Association::Unassigned { reason: "agent declared no work order".into() }, None),
        Some(r) => match resolve(idx, repo, r) {
            Ok(k) => (Association::Assigned { wo: k.as_string(), source: "agent" }, None),
            Err(reason) => (
                Association::Unassigned { reason: format!("agent declared {r}: {reason}") },
                Some(format!("agent declared {r}, which is not an active work order in this repository")),
            ),
        },
    }
}

/// Association of the session's first segment (the whole session when the agent never declared).
pub fn associate(s: &Session, idx: &dyn WoIndex) -> (Association, Option<String>) {
    let mut conflict = s.discovery_conflict.clone();
    if let Some(manual) = &s.manual {
        return (manual_association(s, manual, idx), None);
    }
    let Some(repo) = &s.repo else {
        return (Association::Unassigned { reason: "no working directory reported yet".into() }, conflict);
    };
    if let Some(env) = &s.wo_env {
        if let Some(d) = &s.discovered {
            let env_id = env.rsplit('/').next().unwrap_or(env).trim().to_ascii_uppercase();
            if !env_id.eq_ignore_ascii_case(d) {
                conflict = Some(format!("WFL_WORK_ORDER={env} but the plan names {d}"));
            }
        }
        return match resolve(idx, repo, env) {
            Ok(k) => (Association::Assigned { wo: k.as_string(), source: "env" }, conflict),
            Err(reason) => (Association::Unassigned { reason: format!("WFL_WORK_ORDER: {reason}") }, conflict),
        };
    }
    if let Some(d) = &s.discovered {
        // A later, different id is reported as a conflict; the original association is kept.
        return match resolve(idx, repo, d) {
            Ok(k) => (Association::Assigned { wo: k.as_string(), source: "plan" }, conflict),
            Err(reason) => (Association::Unassigned { reason: format!("plan: {reason}") }, conflict),
        };
    }
    (Association::Unassigned { reason: "no WFL_WORK_ORDER and no work-order id in the plan".into() }, conflict)
}

// ----- Liveness --------------------------------------------------------------------------

pub const IDLE_AFTER_US: u64 = 5 * 60 * 1_000_000;
pub const DISCONNECTED_AFTER_US: u64 = 30 * 60 * 1_000_000;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Liveness {
    /// Session started; no prompt yet.
    Started,
    /// Recent activity observed.
    Working,
    /// Turn ended (`Stop`); waiting for the user.
    WaitingUser,
    /// Agent asked for permission / input.
    WaitingInput,
    /// Was working, but no events for a while. Not a failure.
    Quiet,
    /// No events for a long time; state is unknown.
    Disconnected,
    /// `SessionEnd` received.
    Ended,
}

pub fn liveness(s: &Session, now_us: u64) -> Liveness {
    if s.ended.is_some() {
        return Liveness::Ended;
    }
    let silent = now_us.saturating_sub(s.last_ts);
    if silent > DISCONNECTED_AFTER_US {
        return Liveness::Disconnected;
    }
    match s.last_signal {
        LastSignal::TurnEnded => Liveness::WaitingUser,
        LastSignal::WaitingInput => Liveness::WaitingInput,
        LastSignal::Started => Liveness::Started,
        LastSignal::Working if silent > IDLE_AFTER_US => Liveness::Quiet,
        _ => Liveness::Working,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{PlanStep, CONTRACT_VERSION};

    fn ev(id: &str, ts: u64, kind: Kind) -> Event {
        Event {
            v: CONTRACT_VERSION,
            event_id: id.into(),
            ts_us: ts,
            provider: Provider::Claude,
            session_id: "s1".into(),
            cwd: Some("/tmp".into()),
            wo_env: None,
            agent_pid: None,
            agent_start: None,
            agent_checked: false,
            kind,
        }
    }
    fn up(id: &str, ts: u64, task: &str, subject: Option<&str>, st: Option<TaskStatus>) -> Event {
        ev(id, ts, Kind::TaskUpsert { task_id: task.into(), subject: subject.map(Into::into), status: st })
    }
    fn sess(st: &State) -> &Session {
        st.sessions.get("claude:s1").unwrap()
    }

    #[test]
    fn dedup() {
        let mut st = State::default();
        assert!(st.apply(&ev("a", 1, Kind::SessionStart)));
        assert!(!st.apply(&ev("a", 1, Kind::SessionStart)));
    }

    #[test]
    fn late_create_does_not_regress_completed() {
        let mut st = State::default();
        st.apply(&up("u2", 30, "1", None, Some(TaskStatus::Completed)));
        st.apply(&up("u1", 20, "1", None, Some(TaskStatus::InProgress)));
        st.apply(&up("c1", 10, "1", Some("Create a.txt"), Some(TaskStatus::Pending)));
        let t = &sess(&st).tasks[0];
        assert_eq!(t.status, TaskStatus::Completed);
        assert_eq!(t.label.as_deref(), Some("Create a.txt"));
    }

    #[test]
    fn revisit_and_insert_are_supported() {
        let mut st = State::default();
        st.apply(&up("a", 1, "1", Some("A"), Some(TaskStatus::Pending)));
        st.apply(&up("b", 2, "3", Some("C"), Some(TaskStatus::Pending)));
        st.apply(&up("c", 3, "1", None, Some(TaskStatus::Completed)));
        st.apply(&up("d", 4, "2", Some("B (inserted)"), Some(TaskStatus::Pending)));
        st.apply(&up("e", 5, "1", None, Some(TaskStatus::InProgress))); // revisit
        let labels: Vec<_> = sess(&st).tasks.iter().map(|t| t.label.clone().unwrap()).collect();
        assert_eq!(labels, vec!["A", "B (inserted)", "C"]);
        assert_eq!(sess(&st).tasks[0].status, TaskStatus::InProgress);
    }

    #[test]
    fn stale_snapshot_ignored() {
        let mut st = State::default();
        let snap = |id: &str, ts, n: usize| {
            ev(id, ts, Kind::PlanSnapshot {
                steps: (0..n).map(|i| PlanStep { label: format!("s{i}"), status: TaskStatus::Pending }).collect(),
            })
        };
        st.apply(&snap("new", 20, 3));
        st.apply(&snap("old", 10, 5));
        assert_eq!(sess(&st).tasks.len(), 3);
    }

    #[test]
    fn stop_is_not_end_and_silence_is_not_failure() {
        let mut st = State::default();
        st.apply(&ev("a", 1_000, Kind::SessionStart));
        assert_eq!(liveness(sess(&st), 1_500), Liveness::Started, "no prompt yet is not 'working'");
        st.apply(&ev("b", 2_000, Kind::Stop));
        assert_eq!(liveness(sess(&st), 3_000), Liveness::WaitingUser);
        assert_eq!(liveness(sess(&st), 2_000 + DISCONNECTED_AFTER_US + 1), Liveness::Disconnected);
        st.apply(&ev("c", 4_000, Kind::SessionEnd { reason: None }));
        assert_eq!(liveness(sess(&st), 5_000), Liveness::Ended);
        st.apply(&ev("d", 6_000, Kind::SessionStart)); // resumed
        assert_ne!(liveness(sess(&st), 6_500), Liveness::Ended);
    }

    #[test]
    fn late_session_end_does_not_end_newer_activity() {
        let mut st = State::default();
        st.apply(&ev("b", 2_000, Kind::PromptSubmit));
        st.apply(&ev("a", 1_000, Kind::SessionEnd { reason: None }));
        assert!(sess(&st).ended.is_none());
    }

    #[test]
    fn progress_convention_declares_and_reports() {
        let mut st = State::default();
        let prog = |id: &str, ts, declare: &[&str], reports: &[(&str, TaskStatus)]| {
            ev(id, ts, Kind::Progress {
                declare: declare.iter().map(|s| s.to_string()).collect(),
                reports: reports.iter().map(|(l, s)| PlanStep { label: l.to_string(), status: *s }).collect(),
            })
        };
        st.apply(&prog("a", 10, &["Prepare data", "Rust export", "Tests"], &[]));
        st.apply(&prog("b", 20, &[], &[("prepare  DATA", TaskStatus::Completed), ("Rust export", TaskStatus::InProgress)]));
        st.apply(&prog("c", 30, &["Prepare data", "Rust export", "Tests", "Migration fix"], &[])); // re-declare: no reset
        st.apply(&prog("d", 15, &[], &[("Rust export", TaskStatus::Pending)])); // stale
        st.apply(&prog("e", 40, &[], &[("Tests", TaskStatus::Blocked)]));
        let got: Vec<_> = sess(&st).tasks.iter().map(|t| (t.label.clone().unwrap(), t.status)).collect();
        assert_eq!(
            got,
            vec![
                ("Prepare data".into(), TaskStatus::Completed),
                ("Rust export".into(), TaskStatus::InProgress),
                ("Tests".into(), TaskStatus::Blocked),
                ("Migration fix".into(), TaskStatus::Pending),
            ]
        );
    }

    #[test]
    fn exited_agent_is_detected_only_with_known_process() {
        let mut st = State::default();
        let mut e = ev("a", 1, Kind::SessionStart);
        e.agent_pid = Some(42);
        e.agent_start = Some(7);
        st.apply(&e);
        let mut other = ev("b", 1, Kind::SessionStart);
        other.session_id = "no-pid".into();
        st.apply(&other);
        let gone = st.exited_agents(|_, _| false);
        assert_eq!(gone.len(), 1, "a session without a known process is never reconciled");
        assert_eq!(gone[0].1, "s1");
        assert!(st.exited_agents(|p, s| p == 42 && s == 7).is_empty());
    }

    fn codex(id: &str, sid: &str, ts: u64, pid: Option<(u32, u64)>, kind: Kind) -> Event {
        let mut e = ev(id, ts, kind);
        e.provider = Provider::Codex;
        e.session_id = sid.into();
        e.agent_pid = pid.map(|p| p.0);
        e.agent_start = pid.map(|p| p.1);
        e.agent_checked = true;
        e
    }

    #[test]
    fn closing_one_codex_cannot_end_another_codex_session() {
        // WO-P13: session A was recorded with the pid of an unrelated Codex TUI (the one that
        // started the shared app-server); after the fix its hooks send no pid.
        let shared = Some((6331, 17249));
        let mut st = State::default();
        st.apply(&codex("a1", "A", 10, shared, Kind::SessionStart));
        st.apply(&codex("a2", "A", 20, shared, Kind::Activity { tool: "Bash".into(), category: None }));
        st.apply(&codex("b1", "B", 15, None, Kind::SessionStart));
        assert_eq!(st.exited_agents(|_, _| false).len(), 1, "before: A is tied to the shared process");
        st.apply(&codex("a3", "A", 30, None, Kind::Stop));
        assert!(st.exited_agents(|_, _| false).is_empty(), "the newer pid-less event retires the stale process");
        // A late, older event carrying the stale pid does not bring it back.
        st.apply(&codex("a0", "A", 5, shared, Kind::Activity { tool: "Bash".into(), category: None }));
        assert!(st.exited_agents(|_, _| false).is_empty());
        assert!(st.sessions.values().all(|s| s.ended.is_none()));
    }

    #[test]
    fn a_codex_process_from_an_unchecked_hook_is_never_trusted() {
        // Pre-WO-P13 hook: walked past the shared app-server and recorded its starter.
        let mut old = codex("o1", "A", 10, Some((6331, 17249)), Kind::SessionStart);
        old.agent_checked = false;
        let mut st = State::default();
        st.apply(&old);
        assert_eq!(st.sessions["codex:A"].agent, None);
        assert!(st.exited_agents(|_, _| false).is_empty(), "replaying old events can never end the session");
    }

    #[test]
    fn startup_clears_codex_processes_checkpointed_before_the_rule() {
        let mut st = State::default();
        st.apply(&codex("a1", "A", 10, Some((6331, 17249)), Kind::SessionStart));
        st.apply(&codex("a2", "A", 20, None, Kind::Activity { tool: "Bash".into(), category: None }));
        let mut claude = ev("c1", 10, Kind::SessionStart);
        claude.agent_pid = Some(42);
        claude.agent_start = Some(7);
        st.apply(&claude);
        // A checkpoint written by an older collector: Codex process set, no WO-P13 flag.
        let mut v = serde_json::to_value(&st).unwrap();
        for s in v["sessions"].as_object_mut().unwrap().values_mut() {
            s.as_object_mut().unwrap().remove("agent_checked");
        }
        v["sessions"]["codex:A"]["agent"] = serde_json::json!([6331, 17249]);
        let mut loaded: State = serde_json::from_value(v).unwrap();
        let events = loaded.sessions["codex:A"].clone();
        assert_eq!(loaded.clear_unchecked_codex_agents(), ["codex:A"]);
        assert_eq!(loaded.sessions["codex:A"].agent, None);
        assert_eq!(loaded.sessions["codex:A"].last_ts, events.last_ts, "history is preserved");
        assert_eq!(loaded.sessions["claude:s1"].agent, Some((42, 7)), "Claude is untouched");
        assert!(loaded.clear_unchecked_codex_agents().is_empty(), "one-time");
    }

    #[test]
    fn a_reconcile_end_does_not_change_the_recorded_codex_process() {
        let mut st = State::default();
        st.apply(&codex("a1", "A", 10, Some((7000, 42)), Kind::SessionStart));
        st.apply(&codex("reconcile:codex:A:7000-42", "A", 20, None, Kind::SessionEnd { reason: Some("x".into()) }));
        assert_eq!(st.sessions["codex:A"].agent, Some((7000, 42)));
        assert!(st.sessions["codex:A"].ended.is_some());
    }

    #[test]
    fn a_claude_event_without_a_pid_keeps_the_known_process() {
        let mut st = State::default();
        let mut e = ev("a", 1, Kind::SessionStart);
        e.agent_pid = Some(42);
        e.agent_start = Some(7);
        st.apply(&e);
        st.apply(&ev("b", 2, Kind::Stop));
        assert_eq!(sess(&st).agent, Some((42, 7)));
    }

    fn act(id: &str, ts: u64, c: Option<Category>) -> Event {
        ev(id, ts, Kind::Activity { tool: "Bash".into(), category: c })
    }
    fn runs(st: &State) -> Vec<(Category, u32)> {
        sess(st).activity.iter().map(|r| (r.category, r.count)).collect()
    }

    #[test]
    fn consecutive_activity_of_one_category_is_merged() {
        use Category::*;
        let mut st = State::default();
        for (i, c) in [Explore, Explore, Implement, Implement, Implement, Test, Explore].into_iter().enumerate() {
            st.apply(&act(&format!("a{i}"), 10 + i as u64, Some(c)));
        }
        st.apply(&ev("stop", 30, Kind::Stop));
        st.apply(&act("a9", 31, Some(Explore)));
        assert_eq!(runs(&st), [(Explore, 2), (Implement, 3), (Test, 1), (Explore, 2)], "a turn end does not split a run");
        st.apply(&act("old", 5, Some(Git)));
        assert_eq!(runs(&st).len(), 4, "an event older than the last run is not placed");
    }

    #[test]
    fn legacy_activity_without_category_adds_no_run() {
        let mut st = State::default();
        st.apply(&act("a", 1, None));
        assert!(sess(&st).activity.is_empty());
        assert_eq!(sess(&st).last_tool.as_deref(), Some("Bash"));
    }

    #[test]
    fn a_declaration_splits_a_run_and_runs_are_bounded() {
        use Category::*;
        let mut st = State::default();
        st.apply(&act("a1", 10, Some(Explore)));
        st.apply(&ev("d", 15, Kind::DeclareWo { wo: Some("WO-B1".into()) }));
        st.apply(&act("a2", 20, Some(Explore)));
        assert_eq!(runs(&st), [(Explore, 1), (Explore, 1)]);
        let segs = sess(&st).segments();
        assert_eq!(sess(&st).activity_in(&segs[0]).count(), 1);
        assert_eq!(sess(&st).activity_in(&segs[1]).count(), 1);
        for i in 0..200u64 {
            st.apply(&act(&format!("b{i}"), 100 + i, Some(if i % 2 == 0 { Test } else { Git })));
        }
        assert_eq!(sess(&st).activity.len(), MAX_ACTIVITY_RUNS);
        assert_eq!(sess(&st).activity_dropped, 202 - MAX_ACTIVITY_RUNS as u64);
    }

    #[test]
    fn state_saved_before_activity_runs_still_loads() {
        let mut st = State::default();
        st.apply(&ev("a", 1, Kind::SessionStart));
        let mut v = serde_json::to_value(&st).unwrap();
        for s in v["sessions"].as_object_mut().unwrap().values_mut() {
            s.as_object_mut().unwrap().remove("activity");
            s.as_object_mut().unwrap().remove("activity_dropped");
        }
        let back: State = serde_json::from_value(v).unwrap();
        assert!(back.sessions["claude:s1"].activity.is_empty());
    }

    struct Idx(Vec<WoKey>);
    impl WoIndex for Idx {
        fn active_in_repo(&self, repo: &str) -> Vec<WoKey> {
            self.0.iter().filter(|k| k.repo == repo).cloned().collect()
        }
        fn exists(&self, key: &WoKey) -> bool {
            self.0.contains(key)
        }
    }
    fn k(init: &str, wo: &str) -> WoKey {
        WoKey { repo: repo_root("/tmp"), initiative: init.into(), wo: wo.into() }
    }

    #[test]
    fn association_hierarchy() {
        let idx = Idx(vec![k("BASELINE", "WO-B1"), k("BASELINE", "WO-B2"), k("OTHER", "WO-B2")]);
        let mut st = State::default();
        st.apply(&up("a", 1, "1", Some("WO-B1: acquisition prep"), Some(TaskStatus::Pending)));
        let (a, c) = associate(sess(&st), &idx);
        assert_eq!(a, Association::Assigned { wo: k("BASELINE", "WO-B1").as_string(), source: "plan" });
        assert!(c.is_none());

        // Env wins but a contradiction is reported.
        st.sessions.get_mut("claude:s1").unwrap().wo_env = Some("BASELINE/WO-B2".into());
        let (a, c) = associate(sess(&st), &idx);
        assert_eq!(a, Association::Assigned { wo: k("BASELINE", "WO-B2").as_string(), source: "env" });
        assert!(c.unwrap().contains("WO-B1"));

        // Ambiguous env → unassigned, never guessed.
        st.sessions.get_mut("claude:s1").unwrap().wo_env = Some("WO-B2".into());
        assert!(matches!(associate(sess(&st), &idx).0, Association::Unassigned { .. }));

        // Manual override.
        st.apply(&ev("m", 9, Kind::Assign { wo: Some(k("OTHER", "WO-B2").as_string()), segment: None }));
        assert_eq!(associate(sess(&st), &idx).0, Association::Assigned { wo: k("OTHER", "WO-B2").as_string(), source: "manual" });
    }

    #[test]
    fn plan_switch_is_a_conflict_not_a_reassignment() {
        let idx = Idx(vec![k("BASELINE", "WO-B1"), k("BASELINE", "WO-B2")]);
        let mut st = State::default();
        st.apply(&up("a", 1, "1", Some("WO-B1 step"), Some(TaskStatus::Pending)));
        st.apply(&up("b", 2, "1", Some("WO-B2 step"), None));
        let (a, c) = associate(sess(&st), &idx);
        assert_eq!(a, Association::Assigned { wo: k("BASELINE", "WO-B1").as_string(), source: "plan" });
        assert!(c.unwrap().contains("WO-B2"));
    }
}
