---
artifact_type: work_order
id: WO-P3
status: DONE
actionable: true
---

# WO-P3 — Project Registry

PRODUCT · After: —

## Deliverable

Only projects explicitly enabled for WorkFlow Live are monitored, each identified by a stable, collision-free `project_id`.

## Work

- `data_dir/projects.json` maps `project_id` to a canonical git-root path. The id is a slug plus 8 hex digits of an FNV hash of the canonical path.
- `wfl-hook install-claude|install-codex` registers the project and `uninstall-*` removes it. Existing settings are preserved, as today.
- The collector monitors the registry plus any `--project` flags and reloads every 10 s. With no flags it no longer scans `~/projects`; `--projects-root` stays an explicit option.
- A cwd outside every registered project is never attributed to any project. The overview shows only an aggregate count of such sessions.

## Acceptance criteria

1. An unregistered project is invisible.
2. A newly registered project appears within 10 s.
3. A symlinked cwd resolves to the same `project_id`.
4. Two projects with the same basename get distinct ids.

## Exclusions

Per-project storage folders. Opening dashboards.

## Results

2026-11-28. Implemented in `src/registry.rs`. It is wired into the collector (`Sources` in `src/main.rs`), the view (`src/view.rs`) and the installer (`src/bin/wfl-hook.rs`).

- **Registry format.** `data_dir/projects.json` (v1, mode 0600) holds `{id, path, registered_us}` per project.
  - `id` = `<slug>-<FNV-1a-32(path) hex>`.
  - `path` = canonical git root, resolved the same way as session cwds (`state::repo_root`).
- **Atomic, concurrent-safe updates.**
  - Each update takes an exclusive `flock` on `projects.lock`, then reads, applies the change, writes a temporary file, fsyncs it, renames it into place and fsyncs the directory.
  - Readers never take the lock and always see a whole file.
  - A registry that can't be parsed is never overwritten: install and uninstall refuse before touching any settings, and the collector keeps its last good list.
- **Install and uninstall.** `install-*` registers the project. `uninstall-*` unregisters it only when no hooks from either agent remain. Event history is never deleted.
- **Collector.**
  - It monitors the registry plus any `--project` / `--projects-root` flags, reloaded on every 10 s rescan.
  - With no flags it no longer scans `~/projects`.
  - Running with no arguments used to panic. This was found and fixed during this WO.
- **Isolation.**
  - A session is attributed only to the project its own directory resolves to.
  - Sessions from unregistered directories are counted (`unregistered_sessions`) and never shown or exposed.
  - They are excluded even if they name a WO that exists in another project.
- **Tests (all pass).**
  - Unit tests: id stability and validity, same basename giving distinct ids, idempotent register and unregister, subdirectory resolving to its root, symlink resolving to the same id and the same session repo, a damaged registry left byte-for-byte intact, 24 concurrent registrations and 12 concurrent unregistrations losing nothing.
  - View tests: an unregistered session is counted but never routed or exposed; history survives unregistering and reappears on re-registration.
- **Live test** (isolated data directory, port 8799, real binaries):

| Check | Result |
|---|---|
| Fresh start, no flags | 0 projects, with a hint to enable one |
| Session in an unregistered repo | Not shown, counted as 1 |
| Register `one/app` | Visible after 8.3 s, within the 10 s rescan |
| Register `two/app` (same basename) | Distinct ids `app-0acada0d` and `app-42a069f3`; the earlier session moved under its own project |
| Session cwd and install through a symlink | Resolved to `one/app` ("already registered") |
| 12 parallel installs, then 6 parallel uninstalls | Exactly the 6 expected entries; no temp files left |
| Uninstall, then reinstall | Hidden and counted, then restored with its history |
| Damaged registry | Install refused with no settings written; collector kept its last good list |

- **Pilot migration.**
  - EvidenceAtlas was registered by re-running `install-claude`, which kept the task-tools setting.
  - The pilot collector was restarted with no flags.
  - Existing WO-B1 history is intact.
  - EvidenceAtlas `git status` is still clean.

Not in scope, left for WO-P4: cross-project manual assignment between two *registered* projects is not yet rejected server-side, and `/state` is still global (it contains only registered projects).
