# WorkFlow Live

A local dashboard that passively shows agents (Claude Code, Codex) working through CodeOS work orders. Each WO's blocks come from the agent's own reported plan. The dashboard is one-way: it never instructs agents, makes no LLM calls and never writes to governed CodeOS files.

See `charter.md` for the concept and `docs/WO-00-spike-findings.md` for what the installed agent versions actually emit.

## Build

```sh
cargo build --release      # target/release/workflowlive (~1 MB), target/release/wfl-hook (~0.4 MB)
cargo test
```

## Run (pilot: EvidenceAtlas)

```sh
./target/release/workflowlive --project /home/rimo/projects/EvidenceAtlas
# open http://127.0.0.1:8765
```

- `--project PATH` can be repeated. `--projects-root PATH` scans every child folder that has `backlog/` or `maintenance/backlog/`. With no flags it scans `~/projects`.
- `workflowlive sim --cwd /home/rimo/projects/EvidenceAtlas --wo WO-B1` sends a simulated session.
- `workflowlive scan --project PATH` prints what the backlog scanner sees.

## Connect Claude Code (project-level)

```sh
./target/release/wfl-hook install-claude /home/rimo/projects/EvidenceAtlas    # writes .claude/settings.local.json
./target/release/wfl-hook status-claude /home/rimo/projects/EvidenceAtlas
./target/release/wfl-hook uninstall-claude /home/rimo/projects/EvidenceAtlas  # removes only our entries
```

- The installer keeps all existing settings and hooks and writes a `.wfl-backup` copy first.
- It installs async hooks for lifecycle and plan events only: `SessionStart`, `UserPromptSubmit`, `PostToolUse` (TaskCreate/TaskUpdate/TodoWrite), `TaskCreated`, `TaskCompleted`, `Notification`, `Stop` and `SessionEnd`.

To link a session to a work order, start the agent with `WFL_WORK_ORDER=WO-B1 claude`, or `BASELINE/WO-B1` if the ID is ambiguous. The link is resolved in this order:

1. `WFL_WORK_ORDER`, which is authoritative.
2. A WO ID in the first plan item, if it names exactly one active WO in that repo.
3. Otherwise the session is unassigned. The dashboard can assign it manually.

A conflicting ID is flagged, and the existing link is never switched silently.

## What the dashboard does and does not claim

| Shown | Meaning |
|---|---|
| Reported in progress / complete | The agent said so through its task tool. This is not verification or acceptance. |
| Turn ended · waiting for you | `Stop` was received. The session is **not** finished. |
| Waiting for input | A permission or notification prompt was received. |
| No recent events / Disconnected | Silence. Shown as unknown, never as failed. Active blocks become dashed. |
| Backlog: … | The status quoted verbatim from the initiative README, which is authoritative. A disagreeing WO file shows a ⚠. |
| Unstructured activity | The session reported no plan, so no blocks are invented. |

Initiatives are shown only while at least one WO is not terminal (`DONE`, `ACCEPTED`, `CLOSED`, `SUPERSEDED`, `CANCELLED`, `WITHDRAWN`). `_archive` is never scanned.

## Data, privacy and security

- Data lives in `~/.local/share/workflowlive/` (override with `WFL_DATA_DIR`). The port is 8765 (override with `WFL_PORT`).
- `events.jsonl` stores sanitized events only: ids, task labels (≤140 chars), tool names and timestamps. It never stores prompts, task descriptions, commands, tool output or transcripts.
- The log is checkpointed into `state.json` and rotated at 4 MB. Torn lines are skipped on replay. Sessions are kept for 7 days.
- The server binds to 127.0.0.1 only.
  - `POST /events` and `/assign` require the bearer token in `token` (mode 0600).
  - The Host header is checked (anti DNS-rebinding) and so is Origin (anti CSRF).
  - Bodies are limited to 64 KB, and a strict CSP is applied.
  - All labels are rendered as text.
- The hook fails open: it always exits 0 and prints nothing. Measured: ~2 ms per call when the server is up or down, and at most ~155 ms when the server is hung.

## Status

| WO | State |
|---|---|
| WO-00 Feasibility spike | Done: `docs/WO-00-spike-findings.md` |
| WO-01 Contract + collector | Done: 25 tests |
| WO-02 Dashboard + SSE | Done: verified in headless Chromium |
| WO-03 Claude adapter | Verified with a real headless Claude session in a scratch repo. Pending: an interactive and VS Code session in EvidenceAtlas. |
| WO-04 Codex adapter | Normalizer ready. Blocked on facts: `update_plan` is not exposed in codex 0.172, and hooks need persisted trust. |
| WO-05 Multi-project + resilience | Multi-project scanning and recovery work. Pending: run against all projects, and soak-test RAM/CPU. |
