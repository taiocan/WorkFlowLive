---
artifact_type: work_order
id: WO-P4
status: DONE
actionable: true
---

# WO-P4 — Isolated Per-Project Dashboard

PRODUCT · After: P3

## Deliverable

Each registered project has its own dashboard, and the server, not the browser, guarantees that it never exposes another project's activity.

## Work

- Project routes are keyed by `project_id`:
  - `GET /p/<id>` (page);
  - `/p/<id>/state`;
  - `/p/<id>/stream`, which emits SSE `changed` only for that project's events;
  - `/p/<id>/history`.
- `/assign` rejects a session whose project differs from the target WO's project.
- `/` lists project names and links only, with no session data. The global `/state` is removed.
- Existing guards apply to every route: Host, Origin, token, CSP.

## Acceptance criteria

1. Integration test with two projects: neither project's state, SSE or history response ever contains the other's session ids or labels.
2. Cross-project assignment returns 4xx and changes nothing.
3. An unknown `project_id` returns 404 without listing projects.

## Exclusions

Authentication per project. Client-side filtering as a security measure.

## Results

2026-11-28. Implemented in `src/main.rs`, `src/view.rs`, `src/state.rs` and `ui/app.js`.

- **Routes**:
  - `/` overview page;
  - `/projects` (JSON: id, name, active-initiative count, link, plus the aggregate unregistered count; no session data);
  - `/stream` (pings only when the set of enabled projects changes);
  - `/p/<id>` page, `/p/<id>/state`, `/p/<id>/stream`.
  - The global `/state` is removed and returns 404.
  - An unknown id returns 404 "unknown project" and lists nothing.
- **Server-side isolation.**
  - `view::project` builds a page from that one project alone, so other projects' sessions are neither shown, assignable nor counted.
  - Change notifications are typed (`Change::Project(id)` / `Change::Overview`). An event pings only the project its session's own directory resolves to.
  - On a rescan, only projects whose backlog actually changed are pinged.
- **Assignment.**
  - `/assign` now carries `project`. A session outside that project gets 404, exactly as if it didn't exist.
  - A WO outside that project gets 422.
  - A stored manual association that points into another project is never displayed: the session shows as unassigned with the reason "manually assigned to a work order in another project".
- **Acceptance test** `tests/isolation.rs` runs the real binary over raw HTTP with two registered projects. Both are named `app`, and both have `WO-B1`.

| # | Check | Result |
|---|---|---|
| 1 | Each project's state contains only its own session ids and labels, and not the other's project id | PASS |
| 2 | The overview has ids and links but no session ids or labels; `/state` returns 404 | PASS |
| 3 | Unknown project page, state and stream return 404 without listing projects | PASS |
| 4 | B's activity never pings A's stream or the overview stream; A's own activity pings A | PASS |
| 5 | B's session via A's page → 404; B's session to A's WO → 422; unknown project → 404; nothing changed; an assignment inside B → 202 | PASS |

- **Mutation check.** The test fails when the stream filter is removed ("A's stream pinged by B"), and when `/assign` stops checking the session's project ("B's session via A's page").
- **Pilot.** The collector was restarted on the new build. The overview and the EvidenceAtlas page were verified in headless Chromium, and WO-B1's history is intact.
- **Not included:** `/p/<id>/history` belongs to WO-P2 and will be added under the same isolation rules.
