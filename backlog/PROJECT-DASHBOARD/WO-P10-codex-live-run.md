---
artifact_type: work_order
id: WO-P10
status: PENDING
actionable: true
---

# WO-P10 — Codex Live Run

HUMAN+OPS · After: P6; not before 2026-12-02 (Codex usage limit)

## Deliverable

A real Codex session observed through its hooks and the `wfl progress` convention.

## Work

- Start `codex` in EvidenceAtlas once and choose "Trust all and continue".
- Run a read-only task, using the `wfl progress` convention from `docs/progress-convention.md`.

## Acceptance criteria

1. Blocks appear from `wfl progress` reports; without them, unstructured activity is shown.
2. The exit, or a missing exit reconciled from the agent process, is reported truthfully.
3. No project files are changed.

## Exclusions

An inference engine for unstructured Codex activity.

## Results
