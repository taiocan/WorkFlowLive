---
artifact_type: work_order
id: WO-P1
status: DONE
actionable: true
---

# WO-P1 — VS Code Pilot

HUMAN+OPS · After: —

## Deliverable

Evidence that a Claude Code session started from the VS Code panel in EvidenceAtlas is observed as truthfully as a terminal session.

## Work

- In VS Code, open EvidenceAtlas, open the Claude Code panel and start a new conversation.
- Give it a read-only task: "Review the F-0002 draft against WO-B1. Identify only material gaps or inconsistencies. Do not modify files, execute implementation steps or create commits. Report your findings."
- On the dashboard, find the session under **Unassigned sessions** and choose **Assign → WO-B1**.
- Then `/exit`, start again with `/resume`, and record the observed `session_id` and `SessionStart.source` (these are needed by WO-P8).

## Acceptance criteria

1. The VS Code session is detected automatically.
2. Manual assignment to WO-B1 works.
3. Plan blocks appear if Claude creates a plan; otherwise unstructured activity is shown.
4. Session completion or exit is reported accurately.
5. No project files are changed (EvidenceAtlas `git status` is clean).

## Exclusions

Any code change. Codex (WO-P10).

## Results

2026-11-28. The session ran in the Claude Code VS Code panel in EvidenceAtlas (Claude Code 2.1.332). Session `0a913f9d`, agent pid 954178.

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | Detected automatically | PASS | `session_start` and `prompt_submit` arrived without `WFL_WORK_ORDER`, so the session was shown under Unassigned. |
| 2 | Manual assignment | PASS | `assign` → `EvidenceAtlas::BASELINE::WO-B1`. The dashboard shows "linked via manual". |
| 3 | Blocks or unstructured | PASS | The session created no tasks, so it showed "Unstructured activity" and "Turn ended · waiting for you". |
| 4 | Exit reported | PASS | Both exits arrived as `session_end` with reason `prompt_input_exit`, sent by Claude's own hook, so no reconciliation was needed. |
| 5 | No files changed | PASS | EvidenceAtlas `git status --short` was empty before and after. |

**Resume behaviour.** This answers the question WO-P8 depends on. The steps were `/exit`, then a new panel session, then `/resume` of the same conversation:
1. The new panel first opens a placeholder session (`f9088395`, pid 969402) with `session_start`.
2. Resuming ends that placeholder with `session_end` reason **`resume`**.
3. The original id **`0a913f9d` starts again** (`session_start`, same pid 969402).
4. `/exit` then ends `0a913f9d` with reason `prompt_input_exit`.

Findings:
- **`/resume` keeps the `session_id`.** The manual association to WO-B1 survived without any action. `SessionStart.source` is not stored by design; the replacement is visible as reason `resume` on the placeholder's `session_end`. WO-P8 can therefore close with no code.
- **Observation:** the placeholder `f9088395` shows as an empty, ended, unassigned session. It is noise, but it is reported truthfully. A possible small refinement: hide a session that ended with reason `resume` and recorded no activity.
- **Observation:** Claude Code keeps one task list (`~/.claude/tasks/claude-config/`) shared by every session. The VS Code panel therefore displayed 19 leftover tasks from earlier pilot test runs. The dashboard correctly did not attribute them to this session, because it attributes only task events the session itself emitted.

**Verdict: P1 passes.**
