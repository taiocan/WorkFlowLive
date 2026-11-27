# WO-00 — Feasibility spike findings (2026-11-27)

Tested against the versions installed on this machine: Claude Code 2.1.332, codex-cli 0.172.0.
Raw captures were taken in scratch projects with a logging hook. Nothing here was inferred from documentation alone.

## Claude Code 2.1.332

| Question | Finding |
|---|---|
| Plan events | **Incremental.** The `TaskCreate` tool returns `tool_response.task.id` (`"1"`, `"2"`, …) plus `subject`. `TaskUpdate` input has `{taskId, status}`, and its response has `statusChange {from, to}` (`pending → in_progress → completed`). There is no full-snapshot event. |
| Dedicated hook events | `TaskCreated {task_id, task_subject, task_description}` and `TaskCompleted {task_id, …}` fire. Nothing fires for `in_progress`; that change is visible only through `PostToolUse` on `TaskUpdate`. |
| Task tool availability | **Off by default, both headless and interactive** (an interactive TUI was verified via tmux). They turn on with `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`, which can also be set in the project's `settings.local.json` `env` block (`wfl-hook install-claude --enable-task-tools`). With task tools on, an interactive session showed live `in_progress` → completed, then "waiting for you", then ended. |
| Session identity | Every payload has `session_id` (UUID) and `cwd`. Some also carry `prompt_id`. `SessionStart.source` takes values such as `startup`. |
| Lifecycle | `SessionStart`, `UserPromptSubmit`, `Stop` (end of each turn, **not** end of the session), `SessionEnd {reason}`. |
| Env propagation | `WFL_WORK_ORDER` from the launching shell is visible to hooks. |
| Async delivery | `"async": true` works: a 6 s hook added ~0 s (sync: +5 s). **However**, async hook processes are killed when a headless session exits (the write never happened). So the hook must finish in milliseconds, and the last events (`Stop`/`SessionEnd`) may be lost. |
| Decision (follow-up) | Hooks are installed **synchronously**, since the hook takes ~2 ms and is capped at 155 ms. 3 of 3 normal exits then delivered `SessionEnd`. When a session dies without one (SIGKILL, crash, Codex usage-limit error), the collector reconciles it from the recorded agent process (pid + start time): the session becomes *ended* and an in-progress task becomes *unknown*. |
| Ordering | Hook timestamps are ordered in the capture. With async delivery, the arrival order is not guaranteed, so ordering uses a per-session hook-side `seq` / timestamp. |

## Codex 0.172.0

| Question | Finding |
|---|---|
| Hooks | `features.hooks` = stable/on. Hooks defined in **config.toml form** (`[hooks]` / `-c hooks.X=[…]`) fire: `SessionStart`, `UserPromptSubmit`, `PostToolUse`, `Stop`. A project `.codex/hooks.json` in an untrusted scratch dir did **not** fire. |
| Hook trust | Codex requires **persisted hook trust** for hooks (there is a `--dangerously-bypass-hook-trust` flag). Installation must therefore include a one-time trust step by the user. |
| Session identity | `session_id` (UUIDv7), `turn_id`, `cwd`, `transcript_path`. |
| Plan events | **`update_plan` is not exposed as a tool** in this setup. The tool list is `exec`, `functions`, `spawn_agent`, `wait`, …, and `update_plan` appears only in prompt text ("If update_plan is available…"). None of your Codex sessions from 0.169–0.172 contain an `update_plan` call. Older sessions (Aug 2026) show it as a **full snapshot**: `{explanation?, plan: [{step, status}]}`, with **no step IDs**. |
| Consequence | Codex sessions will appear as **unstructured activity** until a plan tool is available. The adapter keeps support for `update_plan` snapshots, matching steps by normalized text and then position, but this cannot be relied on today. |

## Not yet verified

- VS Code extension sessions (Claude and Codex). These must be checked by hand during the pilot, because the GUI can't be driven from here. The VS Code Claude extension runs the same `claude` binary (`anthropic.claude-code-2.1.332`) and reads the same project settings.

## Contract decisions taken from this spike

1. There are two plan event kinds:
   - `plan_snapshot`: Codex-style, a full list with no IDs.
   - `task_upsert`: Claude-style, an ID plus whichever fields changed.
2. The hook binary does no blocking work beyond a single local POST with a ~150 ms timeout. It is registered `async` in Claude. It never fails the agent.
3. A `session_end` event that never arrives is normal. Sessions that go silent become `idle` after N minutes and then `disconnected`. They are never shown as `failed`.
4. `Stop` = "turn ended, waiting for user". It does not mean the session is complete.
5. Backlog status is shown verbatim, e.g. "Done (backlog)". Formal acceptance belongs to `codeos-workflow status` (EvidenceAtlas README) and is never inferred.
