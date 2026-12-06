//! Read-only scanner for CodeOS-style backlogs: `<repo>/backlog/<INITIATIVE>/WO-*.md`
//! (or `<repo>/maintenance/backlog/...` for Codeos itself). `_archive` and dot-folders are skipped.
//!
//! Status authority (per the initiative READMEs): the README table's `Status` column wins.
//! When a WO file's own status disagrees, we report a discrepancy instead of choosing silently.
//! Backlog status is displayed verbatim; it is never upgraded to "accepted".

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Statuses that close a work order, taken from the vocabulary used in the existing backlogs.
/// Anything not listed here (PENDING, Partial, IMPLEMENTED, unknown, missing) keeps the WO open.
pub const TERMINAL_STATUSES: &[&str] = &["DONE", "ACCEPTED", "CLOSED", "SUPERSEDED", "CANCELLED", "CANCELED", "WITHDRAWN"];

pub const BACKLOG_SUBDIRS: &[&str] = &["backlog", "maintenance/backlog"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, PartialOrd, Ord)]
pub struct WoKey {
    pub repo: String,
    pub initiative: String,
    pub wo: String,
}

impl WoKey {
    pub fn as_string(&self) -> String {
        format!("{}::{}::{}", self.repo, self.initiative, self.wo)
    }
    pub fn parse(s: &str) -> Option<WoKey> {
        let mut it = s.rsplitn(3, "::");
        let wo = it.next()?.to_string();
        let initiative = it.next()?.to_string();
        let repo = it.next()?.to_string();
        Some(WoKey { repo, initiative, wo })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkOrder {
    pub id: String,
    pub title: String,
    pub file: String,
    /// Exactly as written in the authoritative source.
    pub status_text: Option<String>,
    /// Upper-cased leading word of `status_text`, for comparisons.
    pub status: Option<String>,
    pub status_source: &'static str,
    pub terminal: bool,
    pub discrepancy: Option<String>,
    /// First paragraph of the WO's `## Deliverable` section, quoted (WO-P14). Scope, not status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliverable: Option<String>,
    /// Top-level items of its `## Acceptance criteria` section, quoted, first line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<String>,
}

/// Bounds on quoted WO scope.
const MAX_DELIVERABLE: usize = 140;
const MAX_CRITERIA: usize = 12;

#[derive(Debug, Clone, Serialize)]
pub struct Initiative {
    pub id: String,
    pub dir: String,
    pub active: bool,
    pub work_orders: Vec<WorkOrder>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    /// Stable id derived from the canonical repository path (`registry::project_id`).
    pub id: String,
    pub repo: String,
    pub name: String,
    pub backlog_dir: Option<String>,
    pub initiatives: Vec<Initiative>,
}

/// Extract a WO id at the start of `s` (which must begin with "WO-").
/// `WO-A3-snapshot` → `WO-A3`; `WO-01` → `WO-01`; `WO-CIF-01` → `WO-CIF-01`.
pub fn wo_id_at(s: &str) -> Option<String> {
    let rest = s.strip_prefix("WO-").or_else(|| s.strip_prefix("wo-"))?;
    let run: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    if run.is_empty() {
        return None;
    }
    let mut id = format!("WO-{}", run.to_ascii_uppercase());
    if run.chars().all(|c| c.is_ascii_alphabetic()) {
        let after = &rest[run.len()..];
        if let Some(num) = after.strip_prefix('-') {
            let digits: String = num.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                id.push('-');
                id.push_str(&digits);
            }
        }
    }
    Some(id)
}

/// All WO ids mentioned anywhere in `s`, in order, deduplicated.
pub fn find_wo_ids(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while let Some(pos) = s[i..].find("WO-") {
        let at = i + pos;
        let boundary = at == 0 || !(b[at - 1] as char).is_ascii_alphanumeric();
        if boundary {
            if let Some(id) = wo_id_at(&s[at..]) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        i = at + 3;
    }
    out
}

fn norm_status(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| c == '*' || c == '`')
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .find(|w| !w.is_empty())
        .unwrap_or("")
        .to_ascii_uppercase()
}

struct FileInfo {
    title: String,
    status_text: Option<String>,
    actionable: Option<bool>,
    deliverable: Option<String>,
    criteria: Vec<String>,
}

/// Lines of the `## <name>…` section (up to the next `## ` heading).
fn section<'a>(body: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in body.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            inside = h.trim().to_ascii_lowercase().starts_with(name);
            continue;
        }
        if inside {
            out.push(line);
        }
    }
    out
}

fn plain(s: &str, max: usize) -> String {
    let s: String = s.replace("**", "").replace('`', "");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        return s;
    }
    let cut: String = s.chars().take(max).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a))
}

/// WO-P14: the deliverable's first paragraph and the acceptance criteria's top-level items.
fn scope(body: &str) -> (Option<String>, Vec<String>) {
    let para: Vec<&str> = section(body, "deliverable").into_iter().skip_while(|l| l.trim().is_empty()).take_while(|l| !l.trim().is_empty()).collect();
    let deliverable = (!para.is_empty()).then(|| plain(&para.join(" "), MAX_DELIVERABLE));
    let criteria = section(body, "acceptance")
        .into_iter()
        .filter_map(|l| {
            let item = l.strip_prefix("- ").or_else(|| {
                let (n, rest) = l.split_once(". ")?;
                n.chars().all(|c| c.is_ascii_digit()).then_some(rest)
            })?;
            Some(plain(item, crate::event::MAX_LABEL))
        })
        .filter(|s| !s.is_empty())
        .take(MAX_CRITERIA)
        .collect();
    (deliverable, criteria)
}

fn parse_wo_file(text: &str) -> FileInfo {
    let mut status_text = None;
    let mut actionable = None;
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    match k.trim() {
                        "status" => status_text = Some(v.to_string()),
                        "actionable" => actionable = Some(v.eq_ignore_ascii_case("true")),
                        _ => {}
                    }
                }
            }
            body = &rest[end + 4..];
        }
    }
    let (deliverable, criteria) = scope(body);
    let mut title = String::new();
    for line in body.lines().take(60) {
        let t = line.trim();
        if title.is_empty() {
            if let Some(h) = t.strip_prefix("# ") {
                title = h.trim().to_string();
                continue;
            }
        }
        if status_text.is_none() {
            // "- **Status:** IMPLEMENTED — 2026-11-22"
            let l = t.trim_start_matches(['-', '*', ' ']);
            for p in ["**Status:**", "**Status**:", "Status:"] {
                if let Some(v) = l.strip_prefix(p) {
                    status_text = Some(v.trim().to_string());
                }
            }
        }
    }
    // "WO-A3 — Snapshot and Inspection" → "Snapshot and Inspection"
    if let Some(id) = title.strip_prefix("WO-").and_then(|_| wo_id_at(&title)) {
        let rest = title[id.len()..].trim_start_matches([' ', '—', '–', '-', ':', '·']).trim();
        if !rest.is_empty() {
            title = rest.to_string();
        }
    }
    FileInfo { title, status_text, actionable, deliverable, criteria }
}

/// Parse the README table: rows whose first cell names a WO, column titled exactly "Status".
fn parse_readme_statuses(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut status_col: Option<usize> = None;
    for line in text.lines() {
        let t = line.trim();
        if !t.starts_with('|') {
            status_col = None;
            continue;
        }
        let cells: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
        if cells.iter().all(|c| c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
            continue; // separator row
        }
        if let Some(col) = status_col {
            let first = cells.first().copied().unwrap_or("");
            let first = first.trim_start_matches(['[', '*', '`']);
            if let (Some(id), Some(st)) = (wo_id_at(first), cells.get(col)) {
                if !st.is_empty() {
                    out.push((id, st.to_string()));
                }
            }
        } else if let Some(col) = cells.iter().position(|c| c.eq_ignore_ascii_case("status")) {
            if cells.first().is_some_and(|c| c.eq_ignore_ascii_case("wo") || c.eq_ignore_ascii_case("work order")) {
                status_col = Some(col);
            }
        }
    }
    out
}

pub fn scan_initiative(dir: &Path) -> Option<Initiative> {
    let id = dir.file_name()?.to_str()?.to_string();
    let readme = fs::read_to_string(dir.join("README.md")).unwrap_or_default();
    let readme_status = parse_readme_statuses(&readme);
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|e| e == "md")
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("WO-"))
        })
        .collect();
    files.sort();
    let mut wos = Vec::new();
    for f in files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(wid) = wo_id_at(name) else { continue };
        let Ok(text) = fs::read_to_string(&f) else { continue };
        let info = parse_wo_file(&text);
        if info.actionable == Some(false) {
            continue;
        }
        let from_readme = readme_status.iter().find(|(i, _)| *i == wid).map(|(_, s)| s.clone());
        let (status_text, status_source) = match (&from_readme, &info.status_text) {
            (Some(r), _) => (Some(r.clone()), "readme"),
            (None, Some(s)) => (Some(s.clone()), "work_order"),
            (None, None) => (None, "none"),
        };
        let discrepancy = match (&from_readme, &info.status_text) {
            (Some(r), Some(s)) if norm_status(r) != norm_status(s) => {
                Some(format!("README says \"{r}\", work-order file says \"{s}\""))
            }
            _ => None,
        };
        let status = status_text.as_deref().map(norm_status).filter(|s| !s.is_empty());
        let terminal = status.as_deref().is_some_and(|s| TERMINAL_STATUSES.contains(&s));
        wos.push(WorkOrder {
            id: wid,
            title: info.title,
            file: f.to_string_lossy().into_owned(),
            status_text,
            status,
            status_source,
            terminal,
            discrepancy,
            deliverable: info.deliverable,
            criteria: info.criteria,
        });
    }
    if wos.is_empty() {
        return None;
    }
    let active = wos.iter().any(|w| !w.terminal);
    Some(Initiative { id, dir: dir.to_string_lossy().into_owned(), active, work_orders: wos })
}

pub fn canonical(p: &Path) -> String {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().into_owned()
}

pub fn scan_project(repo: &Path) -> Project {
    let repo_s = canonical(repo);
    let name = Path::new(&repo_s).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
    let backlog = BACKLOG_SUBDIRS.iter().map(|s| repo.join(s)).find(|p| p.is_dir());
    let mut initiatives = Vec::new();
    if let Some(b) = &backlog {
        if let Ok(rd) = fs::read_dir(b) {
            let mut dirs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_dir()
                        && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('_') && !n.starts_with('.'))
                })
                .collect();
            dirs.sort();
            initiatives.extend(dirs.iter().filter_map(|d| scan_initiative(d)));
        }
    }
    Project { id: crate::registry::project_id(&repo_s), repo: repo_s, name, backlog_dir: backlog.map(|b| b.to_string_lossy().into_owned()), initiatives }
}

/// Child directories of `root` that contain a backlog.
pub fn discover_projects(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(root)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir() && BACKLOG_SUBDIRS.iter().any(|s| p.join(s).is_dir()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wo_ids() {
        assert_eq!(wo_id_at("WO-A3-snapshot-and-inspection.md").as_deref(), Some("WO-A3"));
        assert_eq!(wo_id_at("WO-01-triggers.md").as_deref(), Some("WO-01"));
        assert_eq!(wo_id_at("WO-CIF-01 — Triggers").as_deref(), Some("WO-CIF-01"));
        assert_eq!(find_wo_ids("Implement WO-A3: export; see WO-B1 and xWO-9"), vec!["WO-A3", "WO-B1"]);
    }

    #[test]
    fn key_roundtrip() {
        let k = WoKey { repo: "/a/b".into(), initiative: "BASELINE".into(), wo: "WO-A3".into() };
        assert_eq!(WoKey::parse(&k.as_string()), Some(k));
    }

    #[test]
    fn status_normalization() {
        assert_eq!(norm_status("Done (owner page check open)"), "DONE");
        assert_eq!(norm_status("IMPLEMENTED — 2026-11-22"), "IMPLEMENTED");
        assert_eq!(norm_status("**Accepted**"), "ACCEPTED");
    }

    #[test]
    fn work_order_scope_is_quoted_from_its_sections() {
        let text = "---\nstatus: PENDING\n---\n# WO-X1 — Title\n\n## Deliverable\n\nSafe, **bounded** sources selected\nand retained.\n\nSecond paragraph ignored.\n\n## Acceptance criteria\n\n**Mandatory:**\n1. Both searches are `recorded`.\n   continuation line ignored\n2. Private addresses are refused.\n- A bullet item.\n  - nested ignored\n\n## Results\n1. not a criterion\n";
        let f = parse_wo_file(text);
        assert_eq!(f.deliverable.as_deref(), Some("Safe, bounded sources selected and retained."));
        assert_eq!(f.criteria, ["Both searches are recorded.", "Private addresses are refused.", "A bullet item."]);
        let none = parse_wo_file("# WO-X2 — No sections\n");
        assert!(none.deliverable.is_none() && none.criteria.is_empty());
    }
}
