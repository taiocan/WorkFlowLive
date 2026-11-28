---
artifact_type: work_order
id: WO-P6
status: PENDING
actionable: true
---

# WO-P6 — Auto-start Collector on SessionStart

PRODUCT · After: P3, P5

## Deliverable

Opening a session in an enabled project starts the shared collector when needed, without blocking the agent, without duplicates and without losing the first event.

## Work

- For registered projects only, on `SessionStart` the hook:
  1. writes the event to the spool first, so it is durable before anything else;
  2. probes the collector with a TCP connect (20 ms). It never touches `data_dir/lock`, so a probe cannot make a starting collector exit;
  3. if the probe fails, spawns a detached `workflowlive serve` (`setsid`, null stdio, no wait);
  4. attempts the POST. A duplicate is deduped by `event_id`.
- A spawn race is resolved by the existing single-instance lock: the losing collector exits silently.
- The collector outlives the session and VS Code.

## Acceptance criteria

1. 5 parallel SessionStarts yield exactly 1 collector, and each event appears exactly once in state.
2. After a collector kill -9 mid-session, the next SessionStart restarts it, the spool replays, and the event set is identical to a run without the crash.
3. Hook p99 is ≤ 20 ms.
4. Unregistered projects never spawn a collector.
5. The hook still always exits 0 and prints nothing.

## Exclusions

Auto-opening a browser. Stopping the collector automatically.

## Results
