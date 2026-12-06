---
artifact_type: work_order
id: WO-P13
status: PENDING
actionable: true
---

# WO-P13 — Correct Codex lifecycle attribution

PRODUCT · observed defect · After: P10 finding (2026-12-06)

## Finding

Codex 0.174 runs its hooks inside one shared `codex app-server` daemon, started by whichever Codex TUI was launched first. `procinfo::agent_process` skips the host but keeps walking upward, so every Codex event records that first TUI as its agent process. In the observed EvidenceAtlas session (`01a23f9f`), all 323 events carried the pid of a Codex TUI running in another project. Consequences:

- closing the session's own Codex never ends it;
- closing the unrelated Codex would wrongly end it ("agent process exited").

## Deliverable

Codex sessions are no longer tied to a shared background process.

| Available evidence | Dashboard behaviour |
|---|---|
| Reliable native session-end event | Ended |
| Verified session-specific process termination | Ended |
| Recent activity | Working |
| Explicit end of turn (`Stop`) | Waiting for user |
| Prolonged silence without reliable evidence | Unknown (existing "disconnected" state, relabelled) |

## Scope

1. Investigate whether native `SessionEnd` exists for Codex (binary, docs, schema). Add it to the Codex installer only if confirmed. Otherwise accept Unknown; no process-discovery mechanism is built.
2. Hook: when the ancestry walk meets a host (`app-server`, `exec-server`), record no agent process.
3. Collector: for Codex only, the newest event decides the agent process, and an event without one clears it. This retires pids already recorded from the daemon. Claude's rule is unchanged.
4. UI: the long-silence label reads "Unknown · no events for 30 min". The API value is unchanged.

Known gap: a session whose stale pid exits before it sends its next post-deploy event may still be reconciled once. Recorded, not engineered around.

## Acceptance criteria

1. Closing one Codex session cannot change another session's status.
2. Codex events produced under a shared host carry no agent process.
3. A Codex session ends only on a native end event or verified termination of its own process; otherwise it shows Waiting or Unknown, never failed.
4. Claude lifecycle and reconciliation behaviour are unchanged (regression tests).
5. Regression tests (unit and isolated real-binary) plus one legitimate Codex session after deployment, with evidence read-only from production.

## Exclusions

Process discovery for Codex TUIs, new configuration, Claude changes.

## Results
