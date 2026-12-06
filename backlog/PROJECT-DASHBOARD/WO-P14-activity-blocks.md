---
artifact_type: work_order
id: WO-P14
status: DEPLOYED
actionable: true
---

# WO-P14 — Activity-based blocks

PRODUCT · usability need shown in daily use · After: P13

## Need

The dashboard must answer the charter's questions: what is the agent working on; which parts of the WO are complete; what remains. Codex reports no plan, and the first P14 design (observed-activity blocks) failed in use (see Results). Revised design approved by the user on 2026-12-06 as a rendered concept.

## Deliverable

Each session shows three separate layers: WO scope quoted from the WO file, the agent's own plan or end-of-turn words, and a compact observed-activity line.

| Layer | Source | Shown |
|---|---|---|
| Work order scope | WO file | Deliverable (first paragraph, ≤140 chars) and acceptance criteria (collapsed). Never tracked or ticked off. |
| Agent | the agent | Plan blocks exactly as before. Otherwise "No structured plan reported" and its end-of-turn summary, labelled "Last reported summary · end of turn HH:MM": first paragraph of `last_assistant_message`, ≤139 chars, stored. |
| Observed | hooks | One muted line per segment: "Last observed activity: <kind> · <how long ago>". No counters, no blocks, no animation. *(Amended 2026-12-06 by user decision; previously a line of counts.)* |

- Hooks observe Claude's native file tools (Read, Edit, Write, MultiEdit, NotebookEdit, Grep, Glob) and Codex `apply_patch`; inputs and outputs are never kept.
- The first design's observed blocks are removed.

## Acceptance criteria

1. The rendered page separates WO scope, agent-reported content and observed activity, and matches the approved concept.
2. The user judges the dashboard informative in ordinary development with Claude and Codex.
3. Claude plan visualisation is unchanged.
4. No command, file content, prompt or message text beyond the bounded summary is stored (privacy test).
5. Counts never claim more than was counted: the window starts at the first counted observation. *(Since the 2026-12-06 amendment no counts are shown, so this criterion no longer applies to the page; the stored per-segment counts still keep their window.)*
6. Hooks stay fail-open and within performance limits; existing history stays readable.

## Exclusions

Transcript reading, inferred progress or plans, percentages, project-specific rules, command history or feeds, new panels, additional LLM calls, architecture mapping.

## Final E2E acceptance (ordinary development, P13 + P14)

- Two concurrent Codex sessions remain independent when one closes.
- Activity blocks reflect actual exploration, implementation, build, testing and Git operations.
- Consecutive activities merge correctly and the eight-block limit works.
- Historical activity is not presented as completed planned work.
- Claude's structured workflow visualisation is unaffected.
- Codex emits `SessionEnd` on exit (or the session shows Waiting/Unknown, never failed).

The open question is now whether the dashboard gives meaningful insight in everyday use; that is assessed through use before any further improvement. Further development is limited to observed operational defects.

## Results

Status: **DEPLOYED — AWAITING LIVE-USE VERIFICATION** (implemented and deployed; not yet operationally demonstrated).

- **Implemented (`c037d18`):** `src/activity.rs` classifier; optional `category` on activity events; bounded runs in the collector (64 per session, dropped counted); view `plan_source`/`activity`/`activity_earlier`; UI observed blocks with no status, current only while working. Claude's hook matcher is unchanged.
- **Tests:** classifier table (including compound, heredoc and ambiguous commands), merge/bounds/legacy state, per-segment view and the latest-8 rule, plan precedence, and a real-binary Codex test whose privacy check finds no command, prompt or output text in `events.jsonl` or `state.json`; hook time within limits.
- **Deployment (2026-12-06 18:41):** rollback checkpoint `~/.local/share/workflowlive-rollback-20261206-184119` (binaries, data, hook files, SHA256SUMS). Compatibility check: old and new collectors on separate copies of production data (own data dirs and ports, auto-start off) gave identical state and retention views for all three projects, apart from the new fields. Installed hashes match the build: workflowlive `bc7bae05…`, wfl-hook `e5368bdc…`, wfl `f479a678…` (unchanged). After the collector restart, production views matched the pre-restart snapshot.
- **Live check:** production events now carry a category and no command text. Sessions recorded before deployment have no categories and keep their previous display.
- **Pending (legitimate use):** acceptance 1 in the next real Codex session in EvidenceAtlas, with the user's observation of the page.

### Observed in use (2026-12-06, session `01a23f9f`, EvidenceAtlas)

- **Informativeness: FAIL (user observation).** The card showed alternating Explore / Other blocks; the user judged it "doesn't seem very useful". Correctness of classification and rendering was as designed.
- **Cause analysis (read-only):** Codex 0.174 runs tools in code mode: each call is a JavaScript snippet calling `tools.exec_command` (often several commands at once) or `tools.write_stdin` (polling a long-running process). Running the real classifier over the 487 shell commands in this session's own Codex log gave Other 388 (80%), Explore 92, Git 3, Test 2, Implement 2. Production since deployment: Other 27 of 38 (71%). Main sources of Other:
  - `write_stdin` polls of a running process: 130;
  - compound commands mixing read-only steps with Git or project tools (the disagreement rule);
  - project tools (CodeOS workflow check/qualify, reviewer) and `python3` scripts, which a fixed generic vocabulary cannot name (project-specific rules are excluded by design).
- **Assessment:** the work in this session is mostly reading and running verification, so even a better generic classifier would show mainly "Explore … Test". Observed tool categories have a low ceiling for insight; what the agent is working on is known only to the agent.
- Disposition is the user's decision; nothing changed.

### GUI review against intent (2026-12-06, rendered pages of the production state)

The rendered EvidenceAtlas, WorkFlowLive and Codeos pages were reviewed against the deliverable. Findings (recorded, not fixed):

1. **Observed activity looks like reported progress.** The current observed block uses the blue border and moving dot that the legend defines as "Agent reported in progress… the moving dot marks an active phase". The footer says "Blocks show what agents reported through hooks", and the legend has no entry for observed activity. This contradicts rule 5 (never present observed activity as planned or reported work).
2. **Claude sessions without a plan show a distorted picture.** Claude's hook observes only Bash (the matcher was deliberately not widened), so Read/Edit/Write are invisible. Session `a6510e35` implemented P13/P14 for hours, yet its blocks show only Other / Git / Explore and never Implement. This fails the intent "blocks reflect actual exploration, implementation, build, testing and Git".
3. **Codex: Other dominates** (see above). `write_stdin` polls create Other blocks between real commands, so the row alternates Explore / Other.
4. **Blocks carry no weight or time.** One call and fifty calls render identically; times are only in a tooltip. Even correct categories say little about the course of the work.
5. Claude plan rendering on the Codeos and EvidenceAtlas pages is unchanged (as intended).

### Reopened (2026-12-06): objective unmet

- **Charter conflict.** `charter.md` §4: the workflow "must reflect the actual work-order execution plan rather than classify individual programming commands", and "if no structured plan is available, show an unstructured activity state". Observed-activity *blocks* contradicted the charter. The essential questions are the charter's: what is the agent working on; which parts of the WO are complete; what remains.
- **Correction to the cause analysis above.** Matching timestamps in the Codex log against production events showed that `write_stdin` polls mostly fire **no** hook event. The live "Other" comes from real commands a generic vocabulary cannot name (`python3`, CodeOS tools, mixed commands), not from polling. The 130 polls counted earlier were in the Codex log, not in hook events.
- **Native signals found:** both agents' `Stop` hook carries `last_assistant_message` (the agent's own turn summary). Codex `apply_patch` is a separate tool our `Bash` matcher misses. Claude Read/Edit/Write are invisible only because of the matcher. Codex exposes no plan or goal to hooks.
- **Next:** a rendered concept separating specified WO scope, agent-reported progress and observed technical activity, approved by the user before production code. The failure evidence above is kept.

### Revised design: implemented and deployed (2026-12-06)

Status: **DEPLOYED — AWAITING LIVE-USE VERIFICATION**. Acceptance criterion 2 (the user judges it informative) can only be met in ordinary use; passing tests is not acceptance.

- **Concept gate:** a rendered concept built from real data was approved by the user, including storing the bounded turn summary.
- **Implemented (`497cecc`):** WO scope extraction, the `Stop` turn summary, per-segment counts with a counting window, Claude file-tool and Codex `apply_patch` matchers, and the three-layer UI. The observed blocks are removed.
- **Rendered verification before deployment:** an isolated collector on a copy of production data (own dir, port and socket; auto-start off), fed real-shape payloads through the real hook binaries (the real Codex segment's commands and closing message; Claude Read/Edit/Bash/Stop). The real UI was rendered headlessly and compared with the concept. This found two gaps, both fixed before deployment:
  - counts claimed the whole segment although counting began at deployment (now "since <first counted observation>");
  - "last: implement" wording (now the same words as the counts).
  Contamination check: no test session in production.
- **Deployment (19:40):** rollback `~/.local/share/workflowlive-rollback-20261206-194026` (binaries, data, all hook files). Old and new collectors on copies gave identical views apart from the intended fields; production views were unchanged after the restart; installed hashes match (workflowlive `7b69ef2d…`, wfl-hook `5a535d5f…`, wfl `2886064f…`). Hooks re-installed in all three projects: only the matchers changed. Codex asks for hook review at its next start.
- **Pending (ordinary use):** whether Codex reports `apply_patch` under one of the installed names; and the user's judgement of informativeness with Claude and Codex.

### Simplification by user decision (2026-12-06, 21:22)

The user reviewed the revised design: the three-layer model is right, but not every layer deserves equal prominence. Decisions: keep WO title and objective, criteria collapsed, the native plan, the last summary when no plan exists, session status, and the last observed activity with its timestamp; **remove the operation counters**; **stop expanding the activity classification**.

- **Change (UI only):** the observed line is now "Last observed activity: file edit · 12s ago"; labels are "No structured plan reported" and "Last reported summary · end of turn HH:MM" (the time is when the agent ended that turn, not when the line was rendered). Footer and README updated. The collector still stores the per-segment counts; they are no longer shown. Removing them from storage would be another redesign cycle, which the user ruled out.
- **Summary privacy:** already covered: first paragraph only, ≤139 chars, sanitized; nothing else of the message is stored (privacy test in `tests/activity.rs`; README privacy table).
- **Rendered verification:** the real UI rendered headlessly from saved production state (EvidenceAtlas and WorkFlowLive) matched the user's preferred layout before deployment. All test suites pass.
- **Deployment (21:22):** rollback `~/.local/share/workflowlive-rollback-20261206-212247` (previous collector `7b69ef2d…`, state). New collector `7308088d…`; hooks and `wfl` unchanged (not rebuilt into place). The served `app.js` equals the repository's.
- **Permanent rules (user, 2026-12-06):** prefer native information over inferred information; never duplicate authoritative project data; never introduce agent interference for observability; never confuse observed activity with verified progress; never add a visual element without identifiable user value.
- **Implementation stopped.** Further changes only when actual usage justifies them. Status stays DEPLOYED — AWAITING LIVE-USE VERIFICATION until the user judges the page informative.

### Closure of development (2026-12-06, user decision)

- `3658143` pushed after an inspected privacy check. P14 development stopped; status stays DEPLOYED — AWAITING LIVE-USE VERIFICATION.
- **Residual privacy risk:** truncating the turn summary to 139 characters limits exposure but does not guarantee confidentiality. Documented in README; no filtering subsystem.
- **Operational acceptance:** record actual deficiencies observed in normal development, not speculative improvements. The stored counters stay; no collector refactor or further testing without a demonstrated need.
