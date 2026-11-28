---
artifact_type: work_order
id: WO-P5
status: PENDING
actionable: true
---

# WO-P5 — Durable Spool with Explicit Loss Accounting

PRODUCT · After: —

## Deliverable

Events produced while the collector is unavailable are kept and replayed. When capacity limits force a loss, it is counted, its reason is recorded and it is shown. Lossless collection is never claimed beyond those limits.

## Work

- Spooling:
  - When the POST fails, the hook appends the sanitized event to `data_dir/spool.jsonl` (mode 0600, append under `flock`).
  - Rejected events (4xx) are not spooled; they increment `rejected`.
- Acknowledged drain:
  1. The collector, under `flock`, renames the spool to `spool.draining`.
  2. It applies the events and appends them to `events.jsonl` with fsync.
  3. Only then does it delete `spool.draining`.
  - A crash in between replays the drain. Event-id dedup makes replay idempotent.
- Capacity is 1 MB, and the oldest events are dropped first. `spool-stats.json` (0600) persists `dropped_overflow`, `dropped_unreadable` (torn lines) and `rejected`, per `project_id` and with the affected `session_id`s.
- Display:
  - Affected sessions show "History incomplete: N events lost (reason)".
  - The project page shows its totals.
  - The README states that collection is lossless only within spool capacity.
- The hook latency budget is unchanged: about 2 ms typical, at most 155 ms.

## Acceptance criteria

1. With the collector down, a full session is recovered after it starts.
2. Overflow and torn lines produce exact counts and the matching badges.
3. kill -9 during a drain, followed by a restart, leaves no duplicate and no missing events.
4. No raw payload is ever written to the spool.

## Exclusions

Unbounded buffering. Retrying rejected events.

## Results
