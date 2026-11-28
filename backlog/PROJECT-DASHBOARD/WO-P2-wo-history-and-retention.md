---
artifact_type: work_order
id: WO-P2
status: DONE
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

2026-11-28. Implemented in `src/state.rs` (`prune`, `prune_with_cap`, `evicted_for`), `src/view.rs` (`history`, WO counts), `src/main.rs` (`/p/<id>/history`) and `ui/app.js`.

- **Retention.**
  - On each prune, a session linked to an active WO gets `ts_active_link` set to now.
  - Expiry is computed from `max(last event, last manual change, last active link)` plus 7 days. Active-WO history is therefore kept for as long as the WO stays active, plus a 7-day grace period after the link ends.
  - Prune now runs after the backlog scan, because it needs to know which WOs are active.
- **Eviction under the 2,000 cap.** Sessions go in tier order, oldest first within each tier:
  1. sessions never linked;
  2. sessions linked once but no longer;
  3. sessions of active WOs.
  - Tier-3 evictions are recorded in `State.evicted`, keyed by session. Replaying the log and evicting the same session again therefore never double-counts it.
  - A session that becomes present again is no longer counted as removed.
  - The record is itself capped at 10,000 entries. If that cap is ever hit, counts are shown as "at least N".
- **Paging.**
  - The project view adds `earlier_count`, `removed_by_limit` and `removed_is_lower_bound` per WO.
  - `/p/<id>/history?wo=&before=&limit=` returns pages of up to 50 sessions, newest first, with a `next_before` cursor.
  - A WO of another project returns 422, an unknown project 404, and a missing `wo` 400.
- **UI.**
  - A "Show N earlier sessions" toggle pages 20 at a time, with "Show more" for the rest.
  - An expanded WO stays expanded across live updates.
  - Removed history shows as a warning on the WO.

| Acceptance criterion | Evidence | Result |
|---|---|---|
| 1. 4th and later sessions reachable | `history_pages_reach_every_session_once`: 7 sessions, 3 shown, pages of 3 return s4…s1 each exactly once, and no other project's session appears. Pilot: WO-B1 shows 3 sessions and 2 earlier ones (`589b2e56` and `254bd9d9` with their 4-step plans), checked in headless Chromium. | PASS |
| 2. Survive restart and checkpoint | `history_and_eviction_records_survive_checkpoint_and_replay`: checkpoint, then more log events, then replay gives the same history and an eviction count of 1, not 2. | PASS |
| 3. Eviction order unit-tested | `cap_evicts_by_tier_and_records_active_history_loss`: tier 1 goes first even when it is the newest session, then tier 2, then the oldest tier 3. `retention_keeps_active_history_then_grace_period` covers expiry. | PASS |
| 4. Removed active history visible | The same test shows `removed_by_limit = 1` on the WO and no double count after replay; the UI warning is in place. | PASS |

- **Bug caught by the tests.** Every linked session gets the same `ts_active_link` (now), so the first ordering evicted tier 3 alphabetically. Ordering now uses each session's own last activity.
- **Isolation.** `tests/isolation.rs` was extended: history for A's WO contains no B data, B's WO via A returns 422, an unknown project 404, and a missing `wo` 400.
