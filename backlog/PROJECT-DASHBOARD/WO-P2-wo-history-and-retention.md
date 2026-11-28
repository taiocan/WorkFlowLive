---
artifact_type: work_order
id: WO-P2
status: PENDING
actionable: true
---

# WO-P2 — WO History and Retention Policy

PRODUCT · After: —

## Deliverable

Every observed session of a WO in an active initiative stays reachable within a clearly stated retention policy. Where the policy removes history, the dashboard says so.

## Work

- Retention policy, documented in the project README and enforced in `state.rs` `prune`:
  - Sessions linked to a WO in an active initiative are kept while it stays active, plus 7 days.
  - Other sessions are kept for 7 days.
  - Under the 2,000-session cap, eviction proceeds in this order:
    1. unassigned sessions, oldest first;
    2. sessions of inactive initiatives, oldest first;
    3. sessions of active initiatives, only as a last resort.
  - Each tier-3 eviction increments a persisted per-WO counter.
- The view shows the 3 newest sessions per WO plus `earlier_count`.
- Pagination: `GET /p/<project_id>/history?wo=<key>&before=<ts>&limit=20`, behind a "Show earlier sessions" toggle.

## Acceptance criteria

1. The 4th and later sessions of a WO can be reached through pagination.
2. They survive a restart and a checkpoint rotation.
3. The eviction order is unit-tested.
4. Any eviction of active-initiative history shows on its WO as "N older sessions removed by the storage limit".

## Exclusions

A separate archive store. Raising the session cap.

## Results
