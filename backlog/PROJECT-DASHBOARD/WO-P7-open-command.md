---
artifact_type: work_order
id: WO-P7
status: PENDING
actionable: true
---

# WO-P7 — Open Command and Install

PRODUCT · After: P4, P6

## Deliverable

From any session in an enabled project, one command prints the link to that project's up-to-date dashboard.

## Work

- `workflowlive open`, also the default when run inside a registered project:
  - resolves the `project_id` from cwd;
  - ensures the collector is running, the same way as WO-P6;
  - prints `http://127.0.0.1:8765/p/<id>`;
  - never launches a browser.
- An install step puts `workflowlive`, `wfl-hook` and `wfl` in `~/.local/bin`, and the installed hooks reference that path.
- An unregistered cwd prints how to enable the project and exits non-zero.

## Acceptance criteria

1. `! workflowlive open` in a VS Code Claude session prints a working link to the current project page.
2. Running it twice starts no second collector.
3. In an unregistered directory it changes nothing and explains how to enable the project.

## Exclusions

Slash-command or extension packaging.

## Results
