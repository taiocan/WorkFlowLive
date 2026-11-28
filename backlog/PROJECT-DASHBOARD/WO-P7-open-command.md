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

**Security follow-up: collector authentication (review of P7, 2026-11-28).**

- **The gap.** Ordinary hook events were POSTed to `127.0.0.1:<port>` with the bearer token, with no check of who was listening. A foreign process holding the port would receive both events and the token. A recognizable `/health` answer is not proof of identity either.
- **The fix.** It adds no new infrastructure.
  - The collector also serves `POST /events` and `GET /health` on a Unix socket, `<data_dir>/collector.sock`. The socket is 0600; the collector sets the data dir to 0700 before binding, and the stale socket is replaced under the single-instance lock.
  - Hooks deliver **only** to that socket and send **no token**.
  - The auto-start probe and `workflowlive open` identify the collector through the same socket. Only this user can create a socket in that directory, so an answer there is our collector.
  - The TCP port now carries only the dashboard, `/assign` and `sim` (still token-protected).
  - `open` uses a TCP `/health` probe only to report that a foreign program holds the port.
- **Regression test** `tests/autostart.rs` `hooks_never_send_events_or_credentials_to_a_foreign_listener`. A foreign listener holds the configured port and answers 202 to everything, and the token file holds a known value.
  1. With no collector, a whole session goes through the hooks: a start, 5 tasks and a stop.
  2. A real collector then runs on another port while the hooks keep the squatted port configured.
  - Result: the foreign listener received **nothing**. All 8 tasks reached the real collector through the spool and direct delivery. PASS.
- **Mutation check.** Putting back TCP+token delivery makes the test fail. The listener then receives `POST /events … Authorization: Bearer t0ken-must-never-leak…`.
- **Other tests changed.** The P6 foreign-service test now asserts that the TCP listener receives no requests at all. The spool rejection test uses a stand-in socket that answers 422. The race test hides the socket by renaming it, so hooks spool while the collector drains: 176 drains interleaved with 800 writes, every event exactly once.
- **Hook latency** (release, socket delivery, 300 calls each): SessionStart median 1.96 ms, p99 2.81 ms; other events median 1.64 ms, p99 2.40 ms; first SessionStart, which starts the collector, 3.27 ms. Well under the 20 ms limit.
- **Pilot.** `./install.sh` was re-run and relinked the hooks. The collector was restarted through `workflowlive open`. `collector.sock` is `srw-------`, the data dir is 700, and EvidenceAtlas `git status` is clean.

**Review follow-up (2026-11-28).**

- **Private directory from the first write.** `config::secure_dir` creates the data dir as 0700, or tightens an existing looser one to 0700, and fails if it can't. It is now called by every writer before its first write: the hook spool, the registry update used by the installer, the auto-start claim, the store and the collector.
- **Tests.**
  - `first_spooled_event_makes_a_loose_data_dir_private`: a 0775 dir becomes 0700 on the hook's first spool, and the spool file is 0600. A brand-new dir created by the hook is 0700. No collector ever ran.
  - `installer_registration_makes_the_data_dir_private`: the same holds for registration.
- **Trust boundary, documented in the README.** The socket's 0600 permissions in a 0700 dir authenticate *the local user*, not the `workflowlive` executable. Any process running as that user is trusted, as it can already read the token and data. This is not a cryptographic collector identity. Other users, web pages and TCP-port squatters are excluded.
