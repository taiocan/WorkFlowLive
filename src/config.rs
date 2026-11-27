//! Local paths, port and the ingestion token.

use std::fs;
use std::io::Read;
use std::path::PathBuf;

pub const DEFAULT_PORT: u16 = 8765;

pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("WFL_DATA_DIR") {
        return PathBuf::from(d);
    }
    if let Ok(x) = std::env::var("XDG_DATA_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("workflowlive");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/share/workflowlive")
}

pub fn port() -> u16 {
    std::env::var("WFL_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT)
}

pub fn token_path() -> PathBuf {
    data_dir().join("token")
}

/// Read the token (hook side). Never creates one.
pub fn read_token() -> Option<String> {
    let t = fs::read_to_string(token_path()).ok()?;
    let t = t.trim().to_string();
    (t.len() >= 32).then_some(t)
}

/// Read or create the token (server side), mode 0600.
pub fn ensure_token() -> std::io::Result<String> {
    if let Some(t) = read_token() {
        return Ok(t);
    }
    let dir = data_dir();
    fs::create_dir_all(&dir)?;
    let mut buf = [0u8; 24];
    fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    let token: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let path = token_path();
    let tmp = dir.join("token.tmp");
    {
        use std::io::Write;
        #[cfg(unix)]
        let mut f = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?
        };
        #[cfg(not(unix))]
        let mut f = fs::File::create(&tmp)?;
        f.write_all(token.as_bytes())?;
    }
    fs::rename(&tmp, &path)?;
    Ok(token)
}
