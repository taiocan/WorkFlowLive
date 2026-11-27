# WO-04: Codex structured progress (bounded investigation, 2026-11-27)

The goal is structured workflow blocks for Codex sessions without an inference engine. Approaches were tried in order of preference.

## 1. Native structured events / session metadata: **not available in codex 0.172**

| Checked | Result |
|---|---|
| Tool list in your sessions and in `codex debug prompt-input` | `exec`, `functions` (code mode, nested `exec_command` only), agent/messaging tools. **No `update_plan`.** |
| Feature flags (`codex features list`) | There is no plan-tool flag. Disabling `code_mode`/`code_mode_only` does not bring `update_plan` back. |
| Model catalog (`codex debug models`) | Every model, including your default `gpt-6.2-sol`, declares `tool_mode: code_mode_only`. The plan tool is unavailable **by model design**, not by configuration. |
| Rollout files (`~/.codex/sessions`) | Contain commands, messages and reasoning only, with no plan items. Reasoning is out of bounds: the charter says we never show what the model is thinking. |
| Historical sessions (Aug 2026) | `update_plan` existed then, as full snapshots with no step IDs. The normalizer still supports it in case it returns. |

## 2. CodeOS execution-plan artifacts: **rejected as a status source**

WO files have a `## Work` section, but it lists scope bullets rather than ordered execution steps. `.codeos/06-workflow` holds decisions, verifications and evidence sets, not plans. Turning commands into step statuses would require inference, which the plan rules out.

## 3. Optional progress convention: **implemented**

```sh
wfl progress --plan "Prepare SQLite projection" "Rust export" "Tests"
wfl progress --step "Rust export" --status active      # active | done | pending | blocked
```

How it works, based on what was verified in Codex 0.172:

- Codex fires `PostToolUse` with `tool_name: "Bash"` and the full `tool_input.command` for every shell command, including code-mode `exec_command` calls.
- The hook runs **outside the agent sandbox**. The sandbox blocks network for commands (`CODEX_SANDBOX_NETWORK_DISABLED`), so `wfl` itself sends nothing. It only validates the arguments and prints an acknowledgement.
- The hook recognizes `wfl progress …` only at a command start: at the beginning of the command or after `;`, `&&`, `||` or `|`. It keeps only the parsed step labels and statuses. Every other command contributes just the tool name (`Bash`) for liveness, and **its text is never stored** (verified: 0 occurrences in the log).
- Step identity is the normalized label, so re-reporting a step updates it. Declaring the plan again never resets status. Inserted steps are appended, and a stale report never overwrites a newer one.
- `blocked` is an agent-reported status, shown in amber.

**Costs:**
- **No LLM calls and no CodeOS changes.**
- One short instruction must reach the agent. See `docs/progress-convention.md`; you decide where it goes, e.g. `AGENTS.md` or the prompt.
- Each shell command costs one ~2 ms hook call.

**Accuracy:** high when the agent follows the convention. Without it, the session stays "Unstructured activity", which is truthful.

## 4. Inference from files and commands: not pursued (low accuracy)

## Installation (verified)

- `wfl-hook install-codex <project>` writes `<project>/.codex/hooks.json`. Codex loads project hooks only for **trusted projects**; EvidenceAtlas is already trusted.
- Codex also requires **hook trust**. Until you approve, the hooks are skipped silently. Start `codex` in the project once and choose *"Trust all and continue"* when it says the hooks need review.

## Verification status

| Check | Result |
|---|---|
| Installed project hooks fire in a real Codex session; session linked via `WFL_WORK_ORDER` | ✅ |
| A real Codex session that died on an error without sending `Stop` was reconciled to *ended* via process exit | ✅ |
| Progress convention through the real `wfl-hook codex` using the exact Codex `PostToolUse` payload shape: plan, active → done, chained commands, blocked, no command text stored | ✅ |
| A real Codex model following the convention end to end | ⏳ Your Codex account hit its usage limit until 2026-12-02. Rerun then. |
