---
artifact_type: work_order
id: WO-P7
status: DONE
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

2026-11-28. Implemented `open` in `src/main.rs`, `relink` in `src/bin/wfl-hook.rs` and `install.sh`. It reuses `src/launch.rs` (identity probe, throttled detached start) from WO-P6.

- **`workflowlive open [DIR]`.**
  - It resolves `DIR` (default: the current directory) to its canonical git root and looks it up in the registry.
  - It probes the port (`GET /health`):
    - another program → exit 1 with an explanation;
    - nothing → start `workflowlive serve` detached (setsid, null stdio) and wait up to 5 s for it to answer.
  - It then waits up to 15 s for `/p/<id>/state` to return 200, because a just-registered project appears on the next rescan.
  - It prints `WorkFlow Live — <name>` and the link. It never launches a browser.
  - Bare `workflowlive` inside an enabled project runs `open`; anywhere else it still runs `serve`.
- **Install.** `install.sh` builds, copies the binaries to `~/.local/bin` (copy then rename, so a running process is unaffected) and runs `wfl-hook relink`. For every registered project, `relink` re-runs install for each agent whose hooks are present. That keeps all other settings, including the task-tools setting.

| Acceptance criterion | Evidence | Result |
|---|---|---|
| 1. `! workflowlive open` in a session prints a working link to the current project page | `tests/open.rs`: run from a subdirectory with no collector → exit 0, the last line is exactly `http://127.0.0.1:<port>/p/<id>`, one collector started, the link returns 200. Live: in EvidenceAtlas, `workflowlive` from `~/.local/bin` (on PATH) started the collector and printed `http://127.0.0.1:8765/p/evidenceatlas-a5a52649` in 0.10 s. The page shows WO-B1 with its 3 + 2 earlier sessions. | PASS |
| 2. Running it twice starts no second collector | `open`, then bare `workflowlive`: same link, start-attempt counter unchanged, still 1 collector. Live: a second `open` reused pid 1091219. | PASS |
| 3. In an unregistered directory it changes nothing and explains | Exit 1, empty stdout, stderr says "not enabled" and gives the `wfl-hook install-claude` command. No collector, no registry created. | PASS |
| — | A port held by another program | Exit 1, "used by another program", no start attempted. | PASS |
| — | A project registered while the collector runs | `open` waits for the rescan and then prints its link. | PASS |

- **Pilot.**
  - `./install.sh` installed the binaries.
  - `relink` re-pointed EvidenceAtlas's 8 Claude and 5 Codex hooks to `/home/rimo/.local/bin/wfl-hook`. The task-tools setting was kept, and EvidenceAtlas `git status` is clean.
  - The hand-started pilot collector (an old binary without `/health`) was stopped. `workflowlive open` started its replacement from `~/.local/bin`, in its own session.
