# Progress-reporting convention (optional)

Use this for agents that have no native plan tool, which today means Codex 0.172. Claude Code doesn't need it, because its Task tools are observed directly.

WorkFlow Live never edits your project instructions. If you want structured Codex workflows, paste this block into the place where you give the agent its context, such as the project's `AGENTS.md` or the WO prompt:

```markdown
## Progress reporting (WorkFlow Live)
When `wfl` is available, report execution progress with shell commands. They have no other effect.
- After you have planned the work order: `wfl progress --plan "<step 1>" "<step 2>" ...`
- When you start a step:   `wfl progress --step "<step>" --status active`
- When you finish a step:  `wfl progress --step "<step>" --status done`
- If a step is blocked:    `wfl progress --step "<step>" --status blocked`
Use the same step wording each time. Add steps with --plan if the plan changes.
```

`wfl` must be on the agent's `PATH`, for example `~/.local/bin/wfl` → `target/release/wfl`.

What gets recorded: the step labels (≤140 characters) and their statuses, and nothing else from the command. If the agent ignores the convention, the session shows "Unstructured activity". Nothing is ever inferred.
