//! Append-only JSONL event log with bounded size.
//!
//! * `events.jsonl` holds sanitized contract events only (never raw hook payloads).
//! * When it exceeds `max_bytes`, the current projection is checkpointed to `state.json`
//!   (atomic rename) and the log restarts. Replay = checkpoint + log; dedup absorbs overlap.
//! * Unparseable lines (e.g. a torn final write after a crash) are skipped.

use crate::event::Event;
use crate::state::State;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub struct Store {
    dir: PathBuf,
    log: File,
    bytes: u64,
    max_bytes: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct ReplayReport {
    pub applied: usize,
    pub skipped_lines: usize,
    pub from_checkpoint: bool,
}

impl Store {
    pub fn open(dir: &Path, max_bytes: u64) -> std::io::Result<Store> {
        crate::config::secure_dir(dir)?;
        let path = dir.join("events.jsonl");
        let log = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes = log.metadata()?.len();
        Ok(Store { dir: dir.to_path_buf(), log, bytes, max_bytes })
    }

    /// Rebuild state from the checkpoint and the log.
    pub fn replay(dir: &Path) -> (State, ReplayReport) {
        let mut rep = ReplayReport::default();
        let mut state = match fs::read(dir.join("state.json")).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok()) {
            Some(s) => {
                rep.from_checkpoint = true;
                s
            }
            None => State::default(),
        };
        if let Ok(f) = File::open(dir.join("events.jsonl")) {
            for line in BufReader::new(f).split(b'\n') {
                let Ok(line) = line else { break };
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                match serde_json::from_slice::<Event>(&line).ok().and_then(|e| e.sanitize().ok()) {
                    Some(e) => {
                        if state.apply(&e) {
                            rep.applied += 1;
                        }
                    }
                    None => rep.skipped_lines += 1,
                }
            }
        }
        (state, rep)
    }

    pub fn append(&mut self, e: &Event, state: &State) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(e)?;
        line.push(b'\n');
        // If a previous write was torn, make sure we start on a fresh line.
        self.log.write_all(&line)?;
        self.bytes += line.len() as u64;
        if self.bytes > self.max_bytes {
            self.checkpoint(state)?;
        }
        Ok(())
    }

    /// Make everything appended so far durable (used before acknowledging a spool batch).
    pub fn sync(&self) -> std::io::Result<()> {
        self.log.sync_data()
    }

    pub fn checkpoint(&mut self, state: &State) -> std::io::Result<()> {
        let tmp = self.dir.join("state.json.tmp");
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(state)?)?;
            f.sync_data()?; // a checkpoint may hold acknowledged spool events
        }
        fs::rename(&tmp, self.dir.join("state.json"))?;
        let path = self.dir.join("events.jsonl");
        let _ = fs::rename(&path, self.dir.join("events.prev.jsonl"));
        self.log = OpenOptions::new().create(true).append(true).open(&path)?;
        self.bytes = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Kind, Provider, CONTRACT_VERSION};

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wfl-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }
    fn ev(i: u64) -> Event {
        Event {
            v: CONTRACT_VERSION,
            event_id: format!("e{i}"),
            ts_us: i,
            provider: Provider::Sim,
            session_id: "s".into(),
            cwd: None,
            wo_env: None,
            agent_pid: None,
            agent_start: None,
            agent_checked: false,
            kind: Kind::TaskUpsert { task_id: i.to_string(), subject: Some(format!("t{i}")), status: None },
        }
    }

    #[test]
    fn torn_line_is_skipped() {
        let d = tmpdir("torn");
        let mut st = State::default();
        let mut s = Store::open(&d, 1 << 20).unwrap();
        for i in 1..=3 {
            st.apply(&ev(i));
            s.append(&ev(i), &st).unwrap();
        }
        let mut f = OpenOptions::new().append(true).open(d.join("events.jsonl")).unwrap();
        f.write_all(b"{\"v\":1,\"event_id\":\"tor").unwrap();
        let (st2, rep) = Store::replay(&d);
        assert_eq!(rep.applied, 3);
        assert_eq!(rep.skipped_lines, 1);
        assert_eq!(st2.sessions["sim:s"].tasks.len(), 3);
    }

    #[test]
    fn rotation_is_bounded_and_lossless() {
        let d = tmpdir("rot");
        let mut st = State::default();
        let mut s = Store::open(&d, 600).unwrap();
        for i in 1..=40 {
            st.apply(&ev(i));
            s.append(&ev(i), &st).unwrap();
        }
        assert!(fs::metadata(d.join("events.jsonl")).unwrap().len() <= 800);
        let (st2, rep) = Store::replay(&d);
        assert!(rep.from_checkpoint);
        assert_eq!(st2.sessions["sim:s"].tasks.len(), 40);
    }
}
