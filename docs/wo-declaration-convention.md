# Work-order declaration convention: `wfl wo` (optional)

Use this convention when an agent moves from one work order to another inside the same session. It's optional: without it, a session keeps the WO it started with (`WFL_WORK_ORDER` or its plan), and you correct it with **Assign** in the dashboard.

WorkFlow Live never edits your project instructions. To adopt the convention, paste this block where you give the agent its context, for example `AGENTS.md`, `CLAUDE.md` or the WO prompt:

```markdown
## Work-order declaration (WorkFlow Live)
When `wfl` is available and you start working on a different work order in this session, declare it
with a shell command first. It has no other effect.
- `wfl wo WO-B2`            (use `INITIATIVE/WO-B2` if the id exists in several initiatives)
- `wfl wo --none`           (when you stop working on any work order)
Declare only when you actually switch. Never declare a work order you are not working on.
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
