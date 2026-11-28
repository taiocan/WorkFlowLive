---
artifact_type: work_order
id: WO-P5
status: DONE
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

2026-11-28. Implemented in `src/spool.rs`. It is wired into the hook (`src/bin/wfl-hook.rs`) and the collector (`drain_spool` in `src/main.rs`), with the loss figures shown via `src/view.rs` and `ui/app.js`.

**Hook.**
- On 2xx the hook is done.
- On 4xx it records the event as `rejected` (counted, not retried).
- On no response, a timeout or a 5xx, it calls `spool_event`. This also applies when no token exists yet, which previously meant a silent loss.
- `spool_event` takes `spool.lock` (flock), appends one sanitized event line (mode 0600) and fsyncs.
- When the spool is full, it rewrites the spool without the oldest whole lines (atomic rename) and counts each dropped line against its project and session.

**Drain and acknowledgement.**
- The collector drains at startup (the first tick fires immediately) and every 10 s.
- `take` processes a leftover `spool.draining` first. Otherwise, under the lock, it renames `spool.jsonl` to `spool.draining`.
- The collector applies each event (deduplicated), then fsyncs `events.jsonl`, and only then calls `ack`, which deletes the batch.
- Checkpoints now fsync `state.json` before the rename.
- Unreadable lines are counted at `ack`. A crash between counting and deleting can count them twice, but never zero times.
- `Assign` events found in the spool are refused and counted, the same rule as `POST /events`.

**Display.**
- Each session carries `lost {overflow, unreadable, rejected}` and shows "History incomplete: N event(s) lost — reason".
- The project page shows its totals and the unattributed count.
- The overview shows only aggregate counts for directories that aren't enabled.
- Loss pings go only to projects whose own counters changed.

| Acceptance criterion | Evidence | Result |
|---|---|---|
| 1. A full session is recovered after the collector starts | `tests/spool.rs` `session_recorded_while_collector_down_is_recovered_completely`: 7 real hook calls with no collector (and no token yet) produce 7 spooled events. After the collector starts, the session is shown ended, with its 2 blocks and statuses and its env link. The spool is acknowledged. | PASS |
| 2. Overflow and torn lines give exact counts and badges | `overflow_is_counted_exactly_and_shown_on_the_session`: 61 events into a 4 KB spool give exactly (61 − kept) drops, shown on the session and the project, and the newest steps survive. A torn line shows as `unattributed_lost: 1`. Unit tests cover exact per-session counts and 8 concurrent writers losing nothing. | PASS |
| 3. kill -9 mid-drain then restart: no duplicates or gaps | Deterministic crash-point test (4 of 7 events already logged, batch not acknowledged): exactly 8 unique events. Live: 2,500 spooled events, 20 trials, every first kill landing mid-drain (1,135–1,924 events already logged), plus a second kill and a clean run. Every trial ended with 2,500 log events, 2,500 unique, 2,500 tasks. | PASS |
| 4. No raw payload in the spool | Spool content after hook calls containing `SECRET-PROMPT` / `SECRET-DESCRIPTION` contains neither. The spool holds only `Event` JSON. | PASS |

**Hook latency** (300 calls each, including process spawn):
- collector down (spool and fsync): median 1.70 ms, p99 2.61 ms;
- collector up: median 1.75 ms, p99 2.56 ms.

Both are within the existing budget.

**Also fixed:** the shared test helper (`tests/common`) now releases its probe port before starting the server.

**Pilot:** the collector was restarted on this build. The EvidenceAtlas hooks use the rebuilt `wfl-hook`, so events during a collector outage are now spooled. The current pilot data shows no losses.

**Concurrency check (review follow-up, 2026-11-28).** The risk: a hook appends to the spool after the collector has renamed and read it, and the event is deleted with the drained file.

- **Protocol.** Writers acquire `spool.lock` *before* opening `spool.jsonl`, and they append, fsync and close before releasing it. `take` renames only while holding the same lock. A writer therefore either finishes before the rename, or opens a fresh `spool.jsonl` after it. It never writes to a taken batch.
- **Unit stress** (`writers_racing_a_continuous_drainer_lose_nothing`): 8 writer threads × 500 events race a thread that takes and acknowledges batches continuously. Result: all 4,000 collected, each exactly once, more than 10 batches, no recorded losses, no files left. PASS.
- **Real processes** (`tests/spool.rs` `real_hooks_racing_a_draining_collector_lose_nothing`): 8 parallel streams × 100 real `wfl-hook` processes spool into the data dir that a real collector drains every 100 ms (the `WFL_TICK_MS` test setting). Result: **99 drains interleaved with the writes**, 800 log events and 800 unique, all 8 sessions complete with 100 blocks each, no losses, spool fully drained. PASS.
- **Mutation check.** With writers opening the spool before taking the lock (the reviewed race), the unit stress test fails with only 1,446 of 4,000 events surviving. The test detects the failure mode, and the real code is not affected by it.
