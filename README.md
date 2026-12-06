# WorkFlow Live

A local dashboard that passively shows agents (Claude Code, Codex) working through CodeOS work orders. Each WO's blocks come from the agent's own reported plan. The dashboard is one-way: it never instructs agents, makes no LLM calls and never writes to governed CodeOS files.

See `charter.md` for the concept and `docs/WO-00-spike-findings.md` for what the installed agent versions actually emit.

## Install

```sh
./install.sh     # cargo build --release, copy workflowlive / wfl-hook / wfl to ~/.local/bin (WFL_BIN_DIR overrides),
                 # then `wfl-hook relink`: re-point every registered project's hooks at the installed wfl-hook
cargo test
```

Re-run `./install.sh` after pulling changes. A running collector keeps its old binary until it restarts.

## Use

```sh
wfl-hook install-claude ~/projects/EvidenceAtlas --enable-task-tools   # enable a project once
```

Then, in VS Code: open the project, start or `/resume` a Claude session, and type:

```
! workflowlive open
```

- **What `open` does.** It prints the project's link, e.g. `http://127.0.0.1:8765/p/evidenceatlas-a5a52649`. Collection doesn't depend on running it.
  - It works from any subdirectory. Bare `workflowlive` inside an enabled project does the same.
  - It checks that a *WorkFlow Live* collector answers, starts one detached if none runs, and waits for the project page to exist.
  - It never opens a browser.
- **Failures exit 1 and change nothing.** This covers an unregistered directory (with instructions to enable it) and a port held by another program.
- **Other pages.** http://127.0.0.1:8765 lists the enabled projects. `workflowlive serve` runs a collector in the foreground; outside enabled projects, bare `workflowlive` does the same.

- **Auto-start.** When a session starts in an enabled project, the hook writes its `SessionStart` to the spool first.
  - It then checks whether a collector answers on the port, using a 20 ms TCP probe.
  - If none does, it starts `workflowlive serve` fully detached (own session, no terminal, no output) and returns without waiting.
  - If a delivery fails mid-session, for example because the collector crashed, the hook starts it again the same way. Start attempts are limited to one every 2 s.
  - Several simultaneous starts end with exactly one collector, because the single-instance lock decides and the others exit.
  - The collector keeps running after the editor closes.
  - Unregistered directories never start one.
  - `WFL_AUTOSTART=0` turns auto-start off.
  - It never opens a browser.

- **One page per project.** Each project page (`/p/<id>`, plus its `/state` and `/stream`) is built on the server from that project alone. Another project's sessions, labels and update notifications never reach it.
- **Assignment stays in its project.** The session and the work order must both belong to the page's project. Anything else is rejected with 404/422.
- **The overview (`/`) shows names and links only.** It never includes session data, and an unknown project id returns 404.

- **Only enabled projects are monitored.** Installing hooks registers the project in `projects.json` in the data directory, and the collector rereads that file every 10 s. Nothing is scanned implicitly.
- **Project ids are stable.** Each project has an id like `evidenceatlas-a5a52649`, derived from its canonical git root. Symlinks resolve to the same id, and two folders with the same name get different ids.
- **Unregistered directories are kept apart.** A session in a directory that isn't enabled is never attributed to any project; the dashboard only shows a count of such sessions.
- **History survives unregistering.** Unregistering a project keeps its event history, and the history reappears if the project is registered again.
- **A damaged registry is never overwritten.** Installs refuse, and the collector keeps its last good project list.
- **Flags add to the registry.** `--project PATH` (repeatable) and `--projects-root PATH` (every child folder with `backlog/` or `maintenance/backlog/`) are monitored in addition to the registered projects.
- `workflowlive sim --cwd ~/projects/EvidenceAtlas --wo WO-B1` sends a simulated session (it appears only if that directory is an enabled project).
- `workflowlive scan --project PATH` prints what the backlog scanner sees.

## Connect Claude Code (project-level)

```sh
wfl-hook install-claude ~/projects/EvidenceAtlas --enable-task-tools    # writes .claude/settings.local.json
wfl-hook status-claude ~/projects/EvidenceAtlas
wfl-hook uninstall-claude ~/projects/EvidenceAtlas  # removes only our entries
```

- Installing also registers the project. Uninstalling unregisters it once neither Claude's nor Codex's hooks remain. Concurrent installs are serialized by a lock, and the registry is replaced atomically.
- The installer keeps all existing settings and hooks and writes a `.wfl-backup` copy first. If the file isn't git-ignored, the installer adds it to the repo-local `.git/info/exclude`, so the project's `git status` stays clean and nothing committed changes.
- `--enable-task-tools` sets `CLAUDE_CODE_ENABLE_TODO_TOOLS=1` for the project. Claude Code 2.1.332 ships with its task tools **off**, even in interactive sessions, so without this flag Claude sessions show as unstructured. Uninstall removes the setting only if the installer added it.
- It installs hooks for `SessionStart`, `UserPromptSubmit`, `PostToolUse` (TaskCreate/TaskUpdate/TodoWrite, plus Bash to observe `wfl wo` and `wfl progress`; other commands give tool-name activity only), `TaskCreated`, `TaskCompleted`, `Notification`, `Stop` and `SessionEnd`.
- The hooks are **synchronous** (~2 ms each, capped at 155 ms). Claude kills async hooks when a session exits, which lost final events. With sync hooks, 3 of 3 normal exits delivered `SessionEnd`.

## Connect Codex (project-level)

```sh
wfl-hook install-codex ~/projects/EvidenceAtlas     # writes .codex/hooks.json
```

- Codex runs project hooks only after you review them once. Start `codex` in the project and choose "Trust all and continue".
- Codex (0.172–0.174) has no plan tool, so Codex sessions show no blocks. What they do show (WO-P14): the agent's own end-of-turn summary, and the last observed activity (kind of tool call and how long ago). The optional `wfl progress` convention still gives structured blocks; see `docs/progress-convention.md` and `docs/WO-04-codex-investigation.md`.
- Codex hooks run inside a shared `codex app-server`, so no process identifies one Codex session. A Codex session ends on its `SessionEnd` hook; without one, long silence shows as unknown (WO-P13).

To link a session to a work order, start the agent with `WFL_WORK_ORDER=WO-B1 claude`, or `BASELINE/WO-B1` if the ID is ambiguous. The link is resolved in this order:

1. `WFL_WORK_ORDER`, which is authoritative.
2. A WO ID in the first plan item, if it names exactly one active WO in that repo.
3. Otherwise the session is unassigned. The dashboard can assign it manually.

A conflicting ID is flagged, and the existing link is never switched silently.

**Switching WO within a session (optional).** When the agent runs `wfl wo WO-B2`, the session splits by time. The earlier segment stays under its WO, and new work appears under WO-B2. A dashboard Assign corrects one segment and always wins. See `docs/wo-declaration-convention.md`.

## What the dashboard does and does not claim

| Shown | Meaning |
|---|---|
| Reported in progress / complete | The agent said so through its task tool. This is not verification or acceptance. |
| Turn ended · waiting for you | `Stop` was received. The session is **not** finished. |
| Waiting for input | A permission or notification prompt was received. |
| No recent events / Unknown | Silence (unknown after 30 min). Shown as unknown, never as failed. Active blocks become dashed. |
| Session ended · agent process exited | No `SessionEnd` arrived, but the recorded agent process (pid + start time) is gone. Tasks keep their last reported status; any still in progress become *unknown*. |
| Reported blocked | The agent reported the step as blocked via `wfl progress`. |
| Backlog: … | The status quoted verbatim from the initiative README, which is authoritative. A disagreeing WO file shows a ⚠. |
| Work order scope | The deliverable and acceptance criteria quoted from the WO file. Never tracked or ticked off. |
| Agent · end of turn "…" | The agent's own closing message for its last turn, first paragraph, shortened. Its claim, not verified. |
| Last observed activity | Kind of the latest tool call (fixed vocabulary; unrecognised = other command) and how long ago. Activity, not progress. |
| Unstructured activity | No plan, no summary and no observed activity, so nothing is invented. |

Initiatives are shown only while at least one WO is not terminal (`DONE`, `ACCEPTED`, `CLOSED`, `SUPERSEDED`, `CANCELLED`, `WITHDRAWN`). `_archive` is never scanned.

## Data, privacy and security

Data lives in `~/.local/share/workflowlive/` (override with `WFL_DATA_DIR`). The port is 8765 (override with `WFL_PORT`).

**What is persisted.** Each line of `events.jsonl` is a sanitized contract event. It is never a raw hook payload.

| Kept | Never kept |
|---|---|
| Event, session and task ids; timestamps; provider | Prompts, and assistant messages beyond the turn summary |
| Working directory and `WFL_WORK_ORDER` value | Task **descriptions** (Claude sends them; dropped in the hook) |
| Task **subjects**/step labels (cleaned, ≤140 chars, ≤200 per session) | Shell commands, tool inputs and outputs (a command is classified in memory, then discarded) |
| Tool name (e.g. `Bash`) and activity category for activity | Transcripts and reasoning |
| The agent's turn summary: first paragraph of its closing message, ≤139 chars (WO-P14) | File paths, file contents and patches from file tools |
| Agent process id + start time | `wfl progress` command text (only the parsed labels and statuses) |
| The same sanitized events in `spool.jsonl` until drained; loss counters with session ids | Anything else in the spool: it holds only contract events |

**Residual risk (turn summary):** truncating to 139 characters limits exposure but does not guarantee confidentiality. If the agent's first paragraph contains something sensitive (a name, a secret, a path), that text is stored and shown. No content filter is applied; this is an accepted, documented risk.

A task label is the agent's own short title for a step. If a label itself is sensitive, it is stored like any other label.

**Bounds.**
- When `events.jsonl` reaches 4 MB, the state is checkpointed into `state.json` and the log moves to `events.prev.jsonl`. Disk use is about 8 MB of log plus the checkpoint. A 30,000-event stress test left 2.8 MB + 4.0 MB + 0.7 MB, and server RSS was 6 MB.
- The checkpoint is bounded by at most 2,200 sessions (2,000 normally, see below), at most 200 tasks per session, a 20,000-id dedup window and 5,000 eviction records.
- **Retention policy for sessions:**
  - A session linked to a WO in an **active** initiative is kept as long as it stays linked. After the link ends, it is kept for 7 more days. A link ends when the initiative closes, the project is unregistered, or the session is unlinked.
  - Every other session is kept for 7 days after its last event.
  - **Recent sessions are protected.** A session active within the last 24 hours is never evicted while there are at most 2,200 sessions, linked or not. You can still find a session, and assign it, the next day.
  - Above 2,000 sessions, the oldest of the other sessions are evicted first, in this order:
    1. sessions never linked to an active WO;
    2. sessions that were linked but no longer are;
    3. sessions of active WOs, as a last resort.
  - Only above 2,200 are recent sessions evicted too: the hard limit overrides the protection. Ended sessions go first and live ones last, oldest first within each group, whatever their link. The hard limit is enforced whenever a new session arrives, not only at the hourly prune.
  - **No eviction is silent.** Every eviction is counted where it belongs and survives restarts and log rotation without double-counting:
    - An evicted session of an active WO is counted on that WO, which shows "N older session(s) removed by the storage limit".
    - An evicted unassigned session is counted on its project, which shows "N older unassigned session(s) … removed by the storage limit". The per-project counter is exact. At most 512 projects (or directories) have their own counter. Beyond that they share one, and every project page shows the shared count, since it may include that project.
    - Each eviction also leaves a per-session record. The last 5,000 records are kept, and how many were dropped is reported too. Beyond that capacity, a session without a record can't be proven evicted, so a verification run must stay within it (`tools/soak.py` fails otherwise). `GET /p/<id>/retention` lists, for that project only, the sessions held and the evictions recorded, so a verifier can tell a retained session from a legitimately evicted one and from one missing without explanation.
    - A session that comes back after being evicted, through a late event, is marked "History incomplete: earlier activity … removed by the storage limit".
  - For tests, `WFL_MAX_SESSIONS`, `WFL_HARD_MAX_SESSIONS`, `WFL_RECENT_PROTECTION_S` and `WFL_LOG_MAX_BYTES` override these limits.
- **History.** Each WO shows its 3 newest sessions. "Show N earlier sessions" pages through the rest, 20 at a time, via `/p/<id>/history?wo=<key>&before=<ts>&limit=<n>`. The history route follows the same project isolation as the rest of the page.
- Torn lines are skipped on replay.

**Security.**
- The server binds to 127.0.0.1 only.
- **Hooks deliver over a Unix socket, `collector.sock`, in the data directory.** The socket is mode 0600 and the collector sets the directory to 0700, so only your user can create or connect to it. Its location therefore proves it is the collector, and hooks send no token at all. Neither events nor credentials go to the TCP port, so a program squatting on port 8765 receives nothing from hooks. Auto-start and `open` also identify the collector through this socket. One limit: socket paths are limited to about 100 characters, so keep `WFL_DATA_DIR` short.
- **Private data directory from the first write.** Every writer makes the data directory owner-only (`700`) before its first write: the hook's spool, the installer's registry update, the auto-start, and the collector. A looser existing directory is tightened, and a new one is created as `700`. This holds even if no collector has ever run.
- **Trust boundary: your own user account.** WorkFlow Live is a single-user, local tool.
  - The socket's permissions prove that whoever listens on it runs as your user, but not that it is the genuine `workflowlive` executable. There is no cryptographic identity for the collector.
  - Any process running as your user can read the token, the spool and the event log, and could stand in for the collector. That is the same trust you already give that user's other programs.
  - Other local users, web pages (Host and Origin checks, the token) and anything listening on the TCP port are kept out.
- On TCP, `POST /events` (used by `workflowlive sim`) and `/assign` (used by the dashboard) require the bearer token in `token` (mode 0600).
- Host is checked (anti DNS-rebinding) and Origin is checked (anti CSRF).
- Bodies are limited to 64 KB, a strict CSP is applied, and all labels are rendered as text.

**Fail-open.** The hook always exits 0 and prints nothing. Measured over 300 calls each, including process start-up: median 1.7 ms and p99 2.6 ms, whether the collector is up or down. When the collector hangs, a call takes at most ~155 ms.

**Events while the collector is down (spool).**
- If the hook can't deliver an event (no collector, a timeout, or a 5xx), it appends the already-sanitized event to `spool.jsonl`. The file is mode 0600, written under a lock and fsynced. The same happens when no token exists yet.
- The collector drains the spool at startup and every 10 s:
  1. it moves the spool to `spool.draining`;
  2. it applies the events and fsyncs the event log;
  3. only then does it delete `spool.draining`.
- A crash at any point replays the batch, and event-id dedup prevents duplicates. In 20 trials with `kill -9` mid-drain on 2,500 events, every recovery ended with exactly 2,500 unique events and no gaps.
- **Delivery is lossless only within 1 MB of spool.** When the spool is full, the oldest events are dropped. An event the collector refuses (4xx) is not retried. A line that can't be read back is skipped.
- Every such loss is counted in `spool-stats.json`, per project and per session, and shown:
  - the session gets "History incomplete: N event(s) lost — reason";
  - the project page shows its totals;
  - losses that can't be attributed to a project appear on every page.

## Status

| WO | State |
|---|---|
| WO-00 Feasibility spike | Done: `docs/WO-00-spike-findings.md` |
| WO-01 Contract + collector | Done. Adds progress events, agent-process reconciliation and a session cap. |
| WO-02 Dashboard + SSE | Done: verified in headless Chromium |
| WO-03 Claude adapter | Real headless sessions verified, including SIGKILL reconciliation. Interactive terminal (tmux TUI) session verified in EvidenceAtlas with `--enable-task-tools`: 3 tasks tracked through working → waiting_user → ended. VS Code panel session verified (WO-P1). |
| WO-04 Codex adapter | Investigation done. The convention is implemented and verified through the real hook. **Pending: a real Codex model run, blocked by the Codex usage limit until 2026-12-02.** |
| WO-05 Multi-project + resilience | Multi-project scanning, recovery and bounded storage verified. Continued in `backlog/PROJECT-DASHBOARD`. |

Current work is tracked in `backlog/PROJECT-DASHBOARD/README.md`.
