//! Opt-in project registry: the explicit list of projects WorkFlow Live monitors (WO-P3).
//!
//! * `data_dir/projects.json` maps a stable `project_id` to a canonical repository root.
//! * The id is derived from the canonical path alone, so it is stable across re-registration and
//!   two projects with the same folder name never collide.
//! * Updates are serialized with an exclusive lock on `projects.lock` and published by an atomic
//!   rename, so concurrent installs/uninstalls never lose an entry and readers never see a torn file.
//! * A registry that cannot be parsed is never overwritten: updates refuse, and the collector keeps
//!   the last good list.
//! * Unregistering only removes the entry. Event history is untouched and reappears on re-registration.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const REGISTRY_VERSION: u32 = 1;
const FILE: &str = "projects.json";
const LOCK: &str = "projects.lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    /// Canonical repository root (git root, symlinks resolved).
    pub path: String,
    pub registered_us: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    pub v: u32,
    pub projects: Vec<Entry>,
}

impl Registry {
    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.projects.iter().find(|e| e.path == path)
    }
}

/// Stable id for a canonical repository path: `<slug>-<8 hex of FNV-1a(path)>`.
pub fn project_id(canonical_path: &str) -> String {
    let base = Path::new(canonical_path).file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut slug = String::new();
    for c in base.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 24 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "project" } else { slug };
    let mut h: u32 = 0x811c9dc5;
    for b in canonical_path.bytes() {
        h = (h ^ b as u32).wrapping_mul(0x01000193);
    }
    format!("{slug}-{h:08x}")
}

/// The canonical root a directory is registered under: its git root, symlinks resolved.
/// Same resolution as session cwds (`state::repo_root`), so both sides always agree.
pub fn canonical_root(dir: &Path) -> String {
    crate::state::repo_root(&dir.to_string_lossy())
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Read the registry. Missing file → empty. Unreadable or unparseable → `Err` (never "empty",
/// so a damaged file can't silently unregister everything).
pub fn load(data_dir: &Path) -> Result<Registry, String> {
    let p = file(data_dir);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Registry { v: REGISTRY_VERSION, projects: vec![] }),
        Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
    };
    let r: Registry = serde_json::from_str(&text).map_err(|e| format!("{} is not a valid registry ({e}); not touching it", p.display()))?;
    if r.v != REGISTRY_VERSION {
        return Err(format!("{} has unsupported version {}", p.display(), r.v));
    }
    Ok(r)
}

/// Apply `f` to the registry under the exclusive update lock and publish atomically.
/// Returns whatever `f` returns; nothing is written if `f` reports no change.
fn update<T>(data_dir: &Path, f: impl FnOnce(&mut Registry) -> (T, bool)) -> Result<T, String> {
    crate::config::secure_dir(data_dir).map_err(|e| format!("cannot secure {}: {e}", data_dir.display()))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(LOCK))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| format!("cannot lock registry: {e}"))?;
    let mut reg = load(data_dir)?;
    let (out, changed) = f(&mut reg);
    if changed {
        let tmp = data_dir.join(format!("{FILE}.tmp.{}", std::process::id()));
        let body = serde_json::to_string_pretty(&reg).map_err(|e| e.to_string())? + "\n";
        {
            #[cfg(unix)]
            let mut fh = {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)
            }
            .map_err(|e| e.to_string())?;
            #[cfg(not(unix))]
            let mut fh = fs::File::create(&tmp).map_err(|e| e.to_string())?;
            fh.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
            fh.sync_all().map_err(|e| e.to_string())?;
        }
        fs::rename(&tmp, file(data_dir)).map_err(|e| e.to_string())?;
        if let Ok(d) = fs::File::open(data_dir) {
            let _ = d.sync_all();
        }
    }
    drop(lock); // released here (also on any early return above)
    Ok(out)
}

/// Register `dir` (resolved to its canonical root). Returns the entry and whether it was new.
pub fn register(data_dir: &Path, dir: &Path, now_us: u64) -> Result<(Entry, bool), String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let path = canonical_root(dir);
    update(data_dir, |reg| {
        if let Some(e) = reg.get(&path) {
            return ((e.clone(), false), false);
        }
        let e = Entry { id: project_id(&path), path: path.clone(), registered_us: now_us };
        reg.projects.push(e.clone());
        reg.projects.sort_by(|a, b| a.path.cmp(&b.path));
        ((e, true), true)
    })
}

/// Unregister `dir`. Returns the removed entry, if it was registered. History is kept.
pub fn unregister(data_dir: &Path, dir: &Path) -> Result<Option<Entry>, String> {
    let path = canonical_root(dir);
    update(data_dir, |reg| match reg.projects.iter().position(|e| e.path == path) {
        Some(i) => (Some(reg.projects.remove(i)), true),
        None => (None, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wfl-reg-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn repo(parent: &Path, name: &str) -> PathBuf {
        let d = parent.join(name);
        fs::create_dir_all(d.join(".git")).unwrap();
        d
    }

    #[test]
    fn ids_are_stable_valid_and_collision_free_for_same_basename() {
        let a = project_id("/home/x/one/app");
        let b = project_id("/home/x/two/app");
        assert_ne!(a, b, "same basename, different paths");
        assert!(a.starts_with("app-") && a.len() == "app-".len() + 8);
        assert_eq!(a, project_id("/home/x/one/app"), "deterministic");
        assert!(crate::event::valid_id(&project_id("/p/Ünï code  Repo!")));
        assert!(project_id("/").starts_with("project-"));
    }

    #[test]
    fn register_unregister_roundtrip_is_idempotent() {
        let data = tmp("data");
        let root = tmp("projects");
        let ea = repo(&root, "EvidenceAtlas");
        assert_eq!(load(&data).unwrap().projects.len(), 0, "missing file → empty");
        let (e, new) = register(&data, &ea, 1).unwrap();
        assert!(new);
        let (e2, new2) = register(&data, &ea.join("."), 2).unwrap();
        assert!(!new2 && e2 == e, "re-registering is a no-op and keeps the original entry");
        // A subdirectory registers its repository root.
        fs::create_dir_all(ea.join("src")).unwrap();
        assert!(!register(&data, &ea.join("src"), 3).unwrap().1);
        assert_eq!(unregister(&data, &ea).unwrap(), Some(e.clone()));
        assert_eq!(unregister(&data, &ea).unwrap(), None);
        let (e3, _) = register(&data, &ea, 4).unwrap();
        assert_eq!(e3.id, e.id, "same path → same id after re-registration");
    }

    #[test]
    fn symlinked_dir_resolves_to_the_same_project() {
        let data = tmp("data");
        let root = tmp("projects");
        let real = repo(&root, "real");
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (a, _) = register(&data, &link, 1).unwrap();
        let (b, new) = register(&data, &real, 2).unwrap();
        assert!(!new);
        assert_eq!(a, b);
        assert_eq!(a.path, fs::canonicalize(&real).unwrap().to_string_lossy());
        // A session cwd through the link resolves to the registered path.
        assert_eq!(crate::state::repo_root(&link.join(".").to_string_lossy()), a.path);
    }

    #[test]
    fn installer_registration_makes_the_data_dir_private() {
        use std::os::unix::fs::PermissionsExt;
        let data = tmp("data");
        fs::set_permissions(&data, fs::Permissions::from_mode(0o775)).unwrap();
        let root = tmp("projects");
        register(&data, &repo(&root, "a"), 1).unwrap();
        assert_eq!(fs::metadata(&data).unwrap().permissions().mode() & 0o777, 0o700);
        let fresh = data.join("nested/new");
        register(&fresh, &root.join("a"), 1).unwrap();
        assert_eq!(fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn damaged_registry_is_never_overwritten() {
        let data = tmp("data");
        let root = tmp("projects");
        fs::write(file(&data), "{ not json").unwrap();
        assert!(load(&data).is_err());
        assert!(register(&data, &repo(&root, "a"), 1).is_err());
        assert!(unregister(&data, &root.join("a")).is_err());
        assert_eq!(fs::read_to_string(file(&data)).unwrap(), "{ not json", "left exactly as found");
    }

    #[test]
    fn concurrent_updates_lose_nothing() {
        let data = tmp("data");
        let root = tmp("projects");
        let dirs: Vec<PathBuf> = (0..24).map(|i| repo(&root, &format!("p{i:02}"))).collect();
        // Register all concurrently, then unregister every odd one concurrently.
        std::thread::scope(|s| {
            for d in &dirs {
                let data = &data;
                s.spawn(move || register(data, d, 1).unwrap());
            }
        });
        assert_eq!(load(&data).unwrap().projects.len(), 24);
        std::thread::scope(|s| {
            for d in dirs.iter().skip(1).step_by(2) {
                let data = &data;
                s.spawn(move || unregister(data, d).unwrap().unwrap());
            }
        });
        let reg = load(&data).unwrap();
        let names: Vec<_> = reg.projects.iter().map(|e| Path::new(&e.path).file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(names, (0..24).step_by(2).map(|i| format!("p{i:02}")).collect::<Vec<_>>());
        assert!(fs::read_dir(&data).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp.")), "no temp files left");
    }
}
