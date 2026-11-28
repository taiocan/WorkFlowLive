---
artifact_type: work_order
id: WO-P1
status: PENDING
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
