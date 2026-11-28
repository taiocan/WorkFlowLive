---
artifact_type: work_order
id: WO-P11
status: PENDING
actionable: true
---

# WO-P11 — Agent-Declared Work Order (`wfl wo`)

PRODUCT · After: P9

## Deliverable

An agent can declare which work order it is working on now, for example `wfl wo WO-B2`, and the dashboard links the session accordingly. The link is agent-reported, not inferred, so the guarantee of truthful observability holds. This removes the manual Assign step when an agent moves to another WO in the same session.

## Work

- **Convention.** It follows the `wfl progress` convention, with no new channel:
  - `wfl wo <WO-ID | INITIATIVE/WO-ID>` declares the WO from now on;
  - `wfl wo --none` declares no WO.
  - `wfl` validates the arguments and prints an acknowledgement. It changes nothing by itself; the hook observes the command, as it does for `wfl progress`.
- **Hooks.**
  - Codex already observes Bash.
  - Claude needs `Bash` added to its `PostToolUse` matcher, and only the parsed WO reference is kept, never the command text.
  - Measure the latency impact; it must stay within the p99 ≤ 20 ms budget.
- **Event.** A new contract kind `DeclareWo { wo: Option<String> }`, timestamped, deduplicated by `tool_use_id`, and ordered like every other event.
- **Association precedence** (`state::associate`):
  1. manual assignment in the dashboard (the user always wins);
  2. the latest agent declaration;
  3. `WFL_WORK_ORDER`;
  4. a WO ID in the first plan item;
  5. unassigned.
  - A declaration naming a WO that is unknown, ambiguous or not active is not applied. It is shown as a conflict, and the previous link is kept.
- **Display.**
  - The session shows "linked via agent declaration".
  - A switch is never silent: the session carries its trail ("declared WO-B1 at 10:02, WO-B2 at 11:40").
  - The WO it left shows "session moved to WO-B2".
- **Design decision, recorded here before implementation:** does a switch move the *whole* session, including blocks reported before it, or only the blocks reported after it? Default proposal: the whole session moves and the trail is shown, which is simpler. Splitting by time is noted as an alternative.
- **Docs.** An optional snippet for `AGENTS.md` / `CLAUDE.md`, like `docs/progress-convention.md`. Each project decides whether to adopt it; nothing is added to governed CodeOS artifacts.

## Acceptance criteria

1. `wfl wo WO-B2` in a session linked to WO-B1 (env or plan) moves it to WO-B2, shown as "linked via agent declaration" with the trail visible.
2. A manual dashboard assignment overrides any declaration, before or after it.
3. A declaration of an unknown, ambiguous or inactive WO changes no link and is shown as a conflict.
4. `wfl wo --none` makes the session unassigned, with the reason "agent declared no work order".
5. Declarations survive restart and replay. An older declaration delivered late, for example from the spool, never overrides a newer one.
6. Project isolation holds: a declaration can only name a WO in the session's own project.
7. The hook stores no command text; a test asserts this.
8. Hook p99 stays ≤ 20 ms with the Claude Bash matcher enabled.

## Exclusions

Inferring the WO from file paths, branch names or prompts. Automatic switching without an explicit declaration.

## Results
