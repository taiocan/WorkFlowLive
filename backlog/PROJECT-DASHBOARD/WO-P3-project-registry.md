---
artifact_type: work_order
id: WO-P3
status: PENDING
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
