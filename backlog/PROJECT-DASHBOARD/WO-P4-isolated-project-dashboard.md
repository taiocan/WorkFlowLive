---
artifact_type: work_order
id: WO-P4
status: PENDING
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
