# Work-order declaration convention: `wfl wo` (optional)

Use this convention when an agent moves from one work order to another inside the same session. It's optional: without it, a session keeps the WO it started with (`WFL_WORK_ORDER` or its plan), and you correct it with **Assign** in the dashboard.

WorkFlow Live never edits your project instructions. To adopt the convention, put this block where the agent reads its local instructions. The recommended place is a project-local, uncommitted `CLAUDE.local.md` in the project root, excluded from git through `.git/info/exclude`. That keeps governed project files such as CodeOS's `CLAUDE.md` and `AGENTS.md` unchanged. `AGENTS.md`, `CLAUDE.md` or the WO prompt also work where the project allows it.

```markdown
## Work-order declaration (WorkFlow Live, optional)
WorkFlow Live is a passive observability dashboard with no governance or execution authority:
a declaration never starts, completes, approves or accepts anything, and the project's own
rules (CodeOS) always take precedence.
- When you start executing a work order, or intentionally switch to another one in this
  session, declare it once with a shell command: `wfl wo WO-B2` (use `INITIATIVE/WO-B2` if the
  id exists in several initiatives). This includes executing an authorized review or planning
  work order.
- Do not declare a work order that is only mentioned or discussed.
- Use `wfl wo --none` only when you intentionally leave work-order context, never just because
  a turn or reply ends. Earlier work stays attributed to its work order.
- If declaring would need extra permission, user approval or escalation, skip it. If `wfl` is
  unavailable or fails, continue normally: do not retry, investigate or report it. Never
  interrupt development for the dashboard.
- Use task or plan tools only when they help the work itself, never just for the dashboard.
```

**What happens.**
- **The session splits by time.** The declaration ends the current *execution segment* and starts a new one in the same session.
- **Earlier work stays where it was done.** The earlier segment keeps its blocks and last reported statuses under its WO, marked "segment ended · switched to WO-B2". New blocks appear under WO-B2, "linked via agent declaration".
- **A task belongs to the segment it was created in.** A late update to an earlier task does not follow the switch.
- **A switch is not completion.** It does not imply completion or CodeOS acceptance.
- **Bad declarations are flagged, not guessed.** An id that is unknown, ambiguous, not active, or in another project leaves the new segment unassigned, with the reason and a conflict note.
- **Manual corrections are per segment.** A dashboard Assign or unlink corrects one segment only, and it always wins over that segment's declaration. It never blocks a later switch: a subsequent `wfl wo` opens a new segment that follows the new declaration. That includes re-declaring the WO the correction replaced, because after the correction it is a switch. Without a correction, repeating the current declaration opens no new segment.

**What gets recorded.** Only the parsed WO reference and the time. The command text and its output are never stored.

**Requirements.**
- `wfl` must be on the agent's `PATH` (`./install.sh` puts it in `~/.local/bin`).
- Claude's hooks must include the `Bash` matcher. `wfl-hook install-claude` sets this up, and `./install.sh` re-links existing projects.
