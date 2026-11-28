//! Finding and starting the collector — shared by the hook (auto-start, WO-P6) and
//! `workflowlive open` (WO-P7).
//!
//! * `probe` asks the collector's Unix socket in the data dir (`GET /health`). Only this user can
//!   create that socket, so an answer there *is* our collector — no port, no token involved.
//! * `probe_tcp` only tells whether something else holds the dashboard port.
//! * `start_detached` is throttled across all processes: a start is only attempted by whoever
//!   wins a non-blocking lock and finds no attempt in the last `START_BACKOFF`. The collector's
//!   own single-instance lock still settles any remaining race.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

/// Body of `GET /health`. Checked by `probe`.
pub const HEALTH_BODY: &str = "workflowlive-collector v1";
pub const START_BACKOFF: Duration = Duration::from_secs(2);
const STAMP: &str = "autostart.stamp";
const LOCK: &str = "autostart.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// A WorkFlow Live collector answered.
    Ours,
    /// Something else holds the port (or answered nonsense).
    Other,
    /// Nothing listens.
    Nothing,
}

/// The collector's ingestion socket: `<data_dir>/collector.sock` (0600, in a 0700 dir).
pub fn socket_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("collector.sock")
}

fn health<S: Read + Write>(mut s: S, host: &str) -> Probe {
    let req = format!("GET /health HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return Probe::Other;
    }
    let mut buf = Vec::new();
    let _ = s.take(1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    if text.starts_with("HTTP/1.1 200") && text.contains(HEALTH_BODY) {
        Probe::Ours
    } else {
        Probe::Other
    }
}

/// Is our collector running for this data dir? Asked over its Unix socket only.
pub fn probe(data_dir: &Path, timeout: Duration) -> Probe {
    let Ok(s) = std::os::unix::net::UnixStream::connect(socket_path(data_dir)) else { return Probe::Nothing };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    health(s, "localhost")
}

/// What holds the dashboard TCP port: our collector, something else, or nothing.
/// Never sends anything but `GET /health`.
pub fn probe_tcp(port: u16, timeout: Duration) -> Probe {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(s) = TcpStream::connect_timeout(&addr, timeout) else { return Probe::Nothing };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    health(s, &format!("127.0.0.1:{port}"))
}

/// Claim the right to attempt a start now. True for at most one caller per `START_BACKOFF`
/// across all processes; increments the persistent attempt counter in `autostart.stamp`.
pub fn claim_start(data_dir: &Path) -> bool {
    if crate::config::secure_dir(data_dir).is_err() {
        return false;
    }
    let Ok(lock) = OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join(LOCK)) else { return false };
    if lock.try_lock().is_err() {
        return false; // another process is deciding right now
    }
    let stamp = data_dir.join(STAMP);
    let recent = fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < START_BACKOFF);
    if recent {
        return false;
    }
    let n: u64 = fs::read_to_string(&stamp).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    fs::write(&stamp, format!("{}\n", n + 1)).is_ok()
    // lock released on drop
}

/// Number of start attempts ever claimed (for tests and diagnostics).
pub fn start_attempts(data_dir: &Path) -> u64 {
    fs::read_to_string(data_dir.join(STAMP)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

/// Start `exe serve` fully detached: its own session (no terminal, no signals from the caller's
/// process group), null stdio, never waited for. Returns whether a start was attempted.
pub fn start_detached(exe: &Path, data_dir: &Path) -> bool {
    if !exe.is_file() || !claim_start(data_dir) {
        return false;
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve")
        .current_dir(if data_dir.is_dir() { data_dir } else { Path::new("/") })
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: setsid is async-signal-safe and touches no Rust state.
        unsafe {
            cmd.pre_exec(|| {
                setsid();
                Ok(())
            });
        }
    }
    cmd.spawn().is_ok() // reparented to init when the caller exits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_claims_allow_one_start_per_backoff() {
        let d = std::env::temp_dir().join(format!("wfl-launch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let wins: usize = std::thread::scope(|s| {
            let hs: Vec<_> = (0..32).map(|_| s.spawn(|| claim_start(&d))).collect();
            hs.into_iter().map(|h| h.join().unwrap() as usize).sum()
        });
        assert_eq!(wins, 1, "exactly one of 32 concurrent claims wins");
        assert!(!claim_start(&d), "still inside the backoff");
        assert_eq!(start_attempts(&d), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn probe_tells_a_foreign_service_from_nothing() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut b = [0u8; 256];
                let _ = c.read(&mut b);
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
            }
        });
        assert_eq!(probe_tcp(port, Duration::from_millis(200)), Probe::Other);
        h.join().unwrap();
        assert_eq!(probe_tcp(port, Duration::from_millis(50)), Probe::Nothing);
    }
}
