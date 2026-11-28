//! Hook-side spool: events produced while the collector is unreachable are kept and replayed,
//! and every event that is nevertheless lost is counted, attributed and shown (WO-P5).
//!
//! Files in the data dir (all 0600, the dir 0700 when we create it):
//! * `spool.jsonl` — sanitized contract events, one per line, appended by hooks under `spool.lock`.
//! * `spool.draining` — a batch the collector has taken but not yet acknowledged. It is processed
//!   again after a crash; event-id dedup makes that idempotent.
//! * `spool-stats.json` — persistent loss counters, per project and per session.
//!
//! Guarantee: lossless only within `max_bytes` (1 MB). Beyond it the oldest events are dropped,
//! and each drop is counted with its reason. Nothing here ever claims more than that.

use crate::event::Event;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;
/// Losses whose project can't be known (no cwd, unreadable line).
pub const UNATTRIBUTED: &str = "unattributed";
const MAX_SESSION_ENTRIES: usize = 2_000;

const SPOOL: &str = "spool.jsonl";
const DRAINING: &str = "spool.draining";
const LOCK: &str = "spool.lock";
const STATS: &str = "spool-stats.json";

/// Spool capacity; `WFL_SPOOL_MAX_BYTES` overrides it (tests), never below 4 KB.
pub fn max_bytes() -> u64 {
    std::env::var("WFL_SPOOL_MAX_BYTES").ok().and_then(|v| v.parse().ok()).map(|v: u64| v.max(4096)).unwrap_or(DEFAULT_MAX_BYTES)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loss {
    /// Dropped because the spool was full (oldest first).
    pub overflow: u64,
    /// Spool lines that could not be read back (torn or corrupt).
    pub unreadable: u64,
    /// Refused by the collector (4xx), so not retried.
    pub rejected: u64,
}

impl Loss {
    pub fn total(&self) -> u64 {
        self.overflow + self.unreadable + self.rejected
    }
    fn add(&mut self, o: &Loss) {
        self.overflow += o.overflow;
        self.unreadable += o.unreadable;
        self.rejected += o.rejected;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLoss {
    pub project: String,
    pub loss: Loss,
    pub last_us: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    /// project_id (or `UNATTRIBUTED`) → totals. Never trimmed.
    pub projects: BTreeMap<String, Loss>,
    /// session key (`provider:session_id`) → its losses. Bounded; totals above stay exact.
    pub sessions: BTreeMap<String, SessionLoss>,
}

impl Stats {
    fn record(&mut self, project: &str, session: Option<&str>, loss: Loss, now_us: u64) {
        self.projects.entry(project.to_string()).or_default().add(&loss);
        if let Some(k) = session {
            let e = self.sessions.entry(k.to_string()).or_insert_with(|| SessionLoss { project: project.to_string(), ..Default::default() });
            e.loss.add(&loss);
            e.last_us = now_us;
        }
        while self.sessions.len() > MAX_SESSION_ENTRIES {
            let oldest = self.sessions.iter().min_by_key(|(_, v)| v.last_us).map(|(k, _)| k.clone()).unwrap();
            self.sessions.remove(&oldest);
        }
    }
    pub fn project(&self, id: &str) -> Loss {
        self.projects.get(id).copied().unwrap_or_default()
    }
    pub fn session(&self, key: &str) -> Option<Loss> {
        self.sessions.get(key).map(|s| s.loss)
    }
}

/// The project an event belongs to, resolved exactly like the collector resolves sessions.
pub fn project_of(e: &Event) -> String {
    match &e.cwd {
        Some(c) => crate::registry::project_id(&crate::state::repo_root(c)),
        None => UNATTRIBUTED.to_string(),
    }
}

fn session_key(e: &Event) -> String {
    format!("{}:{}", e.provider.as_str(), e.session_id)
}

fn open_private(path: &Path, append: bool) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.is_dir() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Run `f` while holding the spool lock.
fn locked<T>(dir: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    ensure_dir(dir)?;
    let lock = open_private(&dir.join(LOCK), true)?;
    lock.lock()?;
    let r = f();
    drop(lock);
    r
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        let mut f = open_private(&tmp, false)?;
        f.write_all(bytes)?;
        f.sync_data()?;
    }
    fs::rename(&tmp, path)
}

pub fn load_stats(dir: &Path) -> Stats {
    fs::read(dir.join(STATS)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Caller holds the lock.
fn update_stats(dir: &Path, f: impl FnOnce(&mut Stats)) -> std::io::Result<()> {
    let mut st = load_stats(dir);
    f(&mut st);
    write_atomic(&dir.join(STATS), &serde_json::to_vec(&st)?)
}

/// Parse a spool line back into a sanitized event.
fn parse_line(line: &[u8]) -> Option<Event> {
    serde_json::from_slice::<Event>(line).ok()?.sanitize().ok()
}

/// Account for lines dropped from the spool (overflow). Caller holds the lock.
fn record_dropped(st: &mut Stats, lines: &[&[u8]], now_us: u64) {
    for l in lines {
        match parse_line(l) {
            Some(e) => st.record(&project_of(&e), Some(&session_key(&e)), Loss { overflow: 1, ..Default::default() }, now_us),
            None => st.record(UNATTRIBUTED, None, Loss { overflow: 1, ..Default::default() }, now_us),
        }
    }
}

/// Keep an event the collector could not take. Durable (fsync) before returning.
/// If the spool is full, the oldest events are dropped and counted.
pub fn spool_event(dir: &Path, e: &Event, cap: u64, now_us: u64) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(e)?;
    line.push(b'\n');
    locked(dir, || {
        let path = dir.join(SPOOL);
        if line.len() as u64 > cap {
            return update_stats(dir, |st| record_dropped(st, &[&line[..line.len() - 1]], now_us));
        }
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size + line.len() as u64 > cap {
            // Drop the oldest whole lines until the new one fits.
            let data = fs::read(&path)?;
            let mut lines: Vec<&[u8]> = data.split(|b| *b == b'\n').filter(|l| !l.is_empty()).collect();
            let mut kept: u64 = lines.iter().map(|l| l.len() as u64 + 1).sum();
            let mut n = 0;
            while kept + line.len() as u64 > cap && n < lines.len() {
                kept -= lines[n].len() as u64 + 1;
                n += 1;
            }
            let dropped: Vec<&[u8]> = lines.drain(..n).collect();
            update_stats(dir, |st| record_dropped(st, &dropped, now_us))?;
            let mut rest = Vec::with_capacity(kept as usize);
            for l in &lines {
                rest.extend_from_slice(l);
                rest.push(b'\n');
            }
            write_atomic(&path, &rest)?;
        }
        let mut f = open_private(&path, true)?;
        f.write_all(&line)?;
        f.sync_data()
    })
}

/// The collector refused this event (4xx): it is not retried, only counted.
pub fn record_rejected(dir: &Path, e: &Event, now_us: u64) -> std::io::Result<()> {
    locked(dir, || update_stats(dir, |st| st.record(&project_of(e), Some(&session_key(e)), Loss { rejected: 1, ..Default::default() }, now_us)))
}

/// A batch taken from the spool. Apply its events, make them durable, then `ack` it.
#[derive(Debug)]
pub struct Batch {
    pub events: Vec<Event>,
    pub unreadable: u64,
    path: PathBuf,
}

/// Take the next batch: a leftover `spool.draining` (crash before ack) first, else the spool.
pub fn take(dir: &Path) -> std::io::Result<Option<Batch>> {
    let draining = dir.join(DRAINING);
    if !draining.exists() {
        let moved = locked(dir, || {
            let spool = dir.join(SPOOL);
            if fs::metadata(&spool).map(|m| m.len() > 0).unwrap_or(false) {
                fs::rename(&spool, &draining)?;
                Ok(true)
            } else {
                Ok(false)
            }
        })?;
        if !moved {
            return Ok(None);
        }
    }
    let mut events = Vec::new();
    let mut unreadable = 0;
    for line in BufReader::new(File::open(&draining)?).split(b'\n') {
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match parse_line(&line) {
            Some(e) => events.push(e),
            None => unreadable += 1,
        }
    }
    Ok(Some(Batch { events, unreadable, path: draining }))
}

/// Acknowledge a batch whose events are now durable in the event log. Unreadable lines are
/// counted first (a crash in between may count them twice — never zero times).
pub fn ack(dir: &Path, b: Batch, now_us: u64) -> std::io::Result<()> {
    if b.unreadable > 0 {
        locked(dir, || update_stats(dir, |st| st.record(UNATTRIBUTED, None, Loss { unreadable: b.unreadable, ..Default::default() }, now_us)))?;
    }
    fs::remove_file(&b.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Kind, Provider, CONTRACT_VERSION};
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);
    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("wfl-spool-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        d
    }
    fn ev(sid: &str, i: u64) -> Event {
        Event {
            v: CONTRACT_VERSION,
            event_id: format!("{sid}-{i}"),
            ts_us: i,
            provider: Provider::Claude,
            session_id: sid.into(),
            cwd: Some("/nonexistent-wfl/a".into()),
            wo_env: None,
            agent_pid: None,
            agent_start: None,
            kind: Kind::Stop,
        }
    }
    fn line_len(e: &Event) -> u64 {
        serde_json::to_vec(e).unwrap().len() as u64 + 1
    }

    #[test]
    fn spool_take_ack_roundtrip_in_order() {
        let d = tmp();
        for i in 1..=5 {
            spool_event(&d, &ev("s", i), DEFAULT_MAX_BYTES, 0).unwrap();
        }
        let b = take(&d).unwrap().unwrap();
        assert_eq!(b.events.iter().map(|e| e.ts_us).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        ack(&d, b, 0).unwrap();
        assert!(take(&d).unwrap().is_none(), "empty after ack");
        assert_eq!(load_stats(&d), Stats::default(), "nothing lost");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            spool_event(&d, &ev("s", 6), DEFAULT_MAX_BYTES, 0).unwrap();
            assert_eq!(fs::metadata(d.join(SPOOL)).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn unacknowledged_batch_is_taken_again_first() {
        let d = tmp();
        spool_event(&d, &ev("s", 1), DEFAULT_MAX_BYTES, 0).unwrap();
        let first = take(&d).unwrap().unwrap(); // "crash": never acked
        spool_event(&d, &ev("s", 2), DEFAULT_MAX_BYTES, 0).unwrap();
        drop(first);
        let again = take(&d).unwrap().unwrap();
        assert_eq!(again.events.iter().map(|e| e.ts_us).collect::<Vec<_>>(), [1], "leftover batch first");
        ack(&d, again, 0).unwrap();
        let next = take(&d).unwrap().unwrap();
        assert_eq!(next.events.iter().map(|e| e.ts_us).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn overflow_drops_oldest_and_counts_exactly() {
        let d = tmp();
        let one = line_len(&ev("a", 10));
        let cap = one * 4; // room for exactly 4 events of this size
        for i in 10..16 {
            spool_event(&d, &ev("a", i), cap, 7).unwrap(); // 6 events from session a
        }
        spool_event(&d, &ev("b", 20), cap, 8).unwrap(); // 1 more from b → 3 of a dropped in total
        let st = load_stats(&d);
        assert_eq!(st.session("claude:a").unwrap().overflow, 3);
        assert_eq!(st.session("claude:b"), None, "b's event was kept");
        let pid = crate::registry::project_id("/nonexistent-wfl/a");
        assert_eq!(st.project(&pid), Loss { overflow: 3, ..Default::default() });
        let b = take(&d).unwrap().unwrap();
        assert_eq!(b.events.iter().map(|e| e.ts_us).collect::<Vec<_>>(), [13, 14, 15, 20], "newest kept, in order");
        assert!(fs::metadata(&b.path).unwrap().len() <= cap);
    }

    #[test]
    fn torn_line_is_counted_unattributed_on_ack() {
        let d = tmp();
        spool_event(&d, &ev("s", 1), DEFAULT_MAX_BYTES, 0).unwrap();
        OpenOptions::new().append(true).open(d.join(SPOOL)).unwrap().write_all(b"{\"v\":1,\"event_id\":\"to").unwrap();
        let b = take(&d).unwrap().unwrap();
        assert_eq!((b.events.len(), b.unreadable), (1, 1));
        assert_eq!(load_stats(&d), Stats::default(), "not counted until acknowledged");
        ack(&d, b, 0).unwrap();
        assert_eq!(load_stats(&d).project(UNATTRIBUTED).unreadable, 1);
    }

    #[test]
    fn rejected_is_counted_not_spooled() {
        let d = tmp();
        record_rejected(&d, &ev("s", 1), 0).unwrap();
        assert!(take(&d).unwrap().is_none());
        assert_eq!(load_stats(&d).session("claude:s").unwrap().rejected, 1);
    }

    #[test]
    fn concurrent_writers_lose_nothing_within_capacity() {
        let d = tmp();
        std::thread::scope(|s| {
            for t in 0..8 {
                let d = &d;
                s.spawn(move || {
                    for i in 0..25 {
                        spool_event(d, &ev(&format!("t{t}"), i), DEFAULT_MAX_BYTES, 0).unwrap();
                    }
                });
            }
        });
        let b = take(&d).unwrap().unwrap();
        assert_eq!((b.events.len(), b.unreadable), (200, 0));
    }

    #[test]
    fn writers_racing_a_continuous_drainer_lose_nothing() {
        // The drainer renames the spool under the same lock writers hold for their whole
        // open-append-fsync, so every event lands either in a taken batch or in the next spool.
        let d = tmp();
        let done = std::sync::atomic::AtomicBool::new(false);
        let (mut got, mut batches) = (Vec::new(), 0);
        std::thread::scope(|s| {
            let writers: Vec<_> = (0..8)
                .map(|t| {
                    let d = &d;
                    s.spawn(move || {
                        for i in 0..500 {
                            spool_event(d, &ev(&format!("w{t}"), i), DEFAULT_MAX_BYTES, 0).unwrap();
                        }
                    })
                })
                .collect();
            let drainer = s.spawn(|| {
                let mut out = Vec::new();
                let mut n = 0;
                loop {
                    let finished = done.load(Ordering::SeqCst);
                    while let Some(b) = take(&d).unwrap() {
                        out.extend(b.events.iter().map(|e| e.event_id.clone()));
                        n += 1;
                        ack(&d, b, 0).unwrap();
                    }
                    if finished {
                        return (out, n);
                    }
                }
            });
            for w in writers {
                w.join().unwrap();
            }
            done.store(true, Ordering::SeqCst);
            (got, batches) = drainer.join().unwrap();
        });
        let unique: std::collections::BTreeSet<_> = got.iter().collect();
        assert_eq!((got.len(), unique.len()), (4000, 4000), "every event exactly once");
        assert!(batches > 10, "the race was exercised: only {batches} batches");
        assert_eq!(load_stats(&d), Stats::default(), "nothing counted as lost");
        assert!(!d.join(SPOOL).exists() && !d.join(DRAINING).exists());
    }
}
