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

Status: implemented and deployed; **not yet operationally demonstrated**.

- **`SessionEnd` investigation:** confirmed. Codex 0.173 (TUI) and 0.174 (app-server) embed a `session-end.command.input` hook schema (`hook_event_name: "SessionEnd"`, `cwd`, `reason`) and a `hooks/src/events/session_end.rs` module. The Codex installer now includes `SessionEnd`; the normalizer already handled it. Whether Codex fires it when a TUI exits while the shared daemon keeps running is to be observed.
- **Implemented (`489c9c0`):** the ancestry walk stops at a shared host; for Codex the newest hook event decides the agent process. Tests: ancestry walk (unit), cross-session reconciliation, reconcile and Claude regressions, and a real-binary test under a fake shared host that fails without the fix.
- **Deployment (2026-12-06 18:41):** rollback checkpoint `~/.local/share/workflowlive-rollback-20261206-184119` (binaries, data, hook files, SHA256SUMS). Compatibility check: old and new collectors on separate copies of production data (own data dirs and ports, auto-start off) gave identical state and retention views for all three projects, apart from the new fields. Installed hashes match the build: workflowlive `bc7bae05…`, wfl-hook `e5368bdc…`, wfl `f479a678…` (unchanged). After the collector restart, production views matched the pre-restart snapshot.
- **Not yet applied:** re-installing EvidenceAtlas `.codex/hooks.json` with the `SessionEnd` entry. Changing the file makes Codex ask for hook review again, so it is done when the user next starts Codex, with the user's agreement.
- **Pending (legitimate use):** acceptance 1–3 and 5 in the next real Codex session.
