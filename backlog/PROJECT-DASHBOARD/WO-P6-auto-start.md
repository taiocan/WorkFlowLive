---
artifact_type: work_order
id: WO-P6
status: DONE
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

2026-11-28. Implemented in `src/bin/wfl-hook.rs` (`observe`, `is_registered`, `collector_up`, `autostart`).

- **SessionStart in a registered project.** The hook runs these steps:
  1. `spool_event`, which is durable (fsync) before anything else;
  2. a TCP probe of the collector port with a 20 ms timeout. It never touches `data_dir/lock`;
  3. if the probe fails, `autostart` and return;
  4. if the probe succeeds, a POST for immediate display. The spooled copy is deduplicated when the spool drains.
- **Starting the collector.**
  - The hook spawns the sibling `workflowlive serve` with `setsid` (its own session and process group, no controlling terminal) and null stdio, and never waits for it.
  - The single-instance lock settles a race: the collectors that lose exit.
  - A stamp file limits start attempts to one every 2 s, so a collector that can't start is not respawned on every event.
- **Addition beyond the original scope** (noted in the review request): when a delivery fails with no response for a registered project, `autostart` also runs. A collector that crashes mid-session then comes back without waiting for a new session. It is still non-blocking, rate-limited and limited to registered projects.
- **Opt-out:** `WFL_AUTOSTART=0`. The P5 spool tests use it, because they control when a collector runs. The P5 rejection test now uses a non-SessionStart event, since SessionStart is spooled before posting.
- **Acceptance** (`tests/autostart.rs`, real binaries):

| # | Criterion | Evidence | Result |
|---|---|---|---|
| 1 | 5 parallel SessionStarts give exactly 1 collector, each event once | One collector process for the data dir (checked via /proc), 5 sessions shown, 5 unique log events. Repeated 10×, 10 passes | PASS |
| 2 | kill -9 mid-session, then restart and replay with an identical event set | 3 tasks delivered live → kill -9 → 3 more tasks spooled, and the failed delivery restarts the collector → a 2nd SessionStart. Result: 8 log events, 8 unique, 6 blocks, no losses, 1 collector | PASS |
| 3 | Hook p99 ≤ 20 ms | Debug: median 3.4 ms, p99 4.5 ms, 4.8 ms on the spawning call. Release: median 2.25 ms, p99 3.0 ms for SessionStart, 3.2 ms for the spawning call (collector listening 2 ms later), p99 2.55 ms for other events | PASS |
| 4 | Unregistered projects never start a collector | A SessionStart and a task event in an unregistered dir: no collector process and the port closed after 1 s | PASS |
| 5 | Hook still exits 0 and prints nothing | Asserted on every hook call in the suite | PASS |
| — | Collector outlives VS Code | Stand-in "editor" process group runs the hook, then receives SIGHUP and SIGKILL as a group. The collector keeps serving, in its own session, and shows the session | PASS |

- **Pilot.** The EvidenceAtlas hooks use the rebuilt `target/release/wfl-hook`. From now on, a session started while no collector is running starts one.

**Review safeguards (2026-11-28).** Both now live in `src/launch.rs`, which the hook and the upcoming `workflowlive open` share.

1. **Collector identity.**
   - The probe is now `GET /health`, and the collector must answer `200 workflowlive-collector v1`. Something else listening on the port counts as `Other`, not as the collector.
   - In that case the hook keeps the event spooled and never POSTs, so the token is never sent to a foreign service. A start attempt can't bind and exits.
   - Test `a_foreign_service_on_the_port_is_not_mistaken_for_the_collector`: the foreign listener received only `GET /health` and no `Bearer`; 1 start attempt; no collector left running; the event is in the spool. PASS.
2. **Throttling across processes.**
   - The old check-then-write on a timestamp let concurrent hooks each decide to start.
   - `claim_start` now takes a **non-blocking** lock on `autostart.lock`. While holding it, it checks the 2 s window and increments a persistent attempt counter in `autostart.stamp`. Losers return immediately and never wait.
   - Unit test: exactly 1 of 32 concurrent claims wins. Process test `start_throttle_holds_across_concurrent_hook_processes`: 20 concurrent failing hook processes give **1** start attempt, 1 collector, and all 20 events shown. PASS.

Not changed: other events still POST without an identity check, which keeps the normal path to a single round trip. A foreign service squatting on the port could therefore receive those events and the local token. This exposure predates P6. Closing it would need a probe before every POST; that was left as is and is noted here.
