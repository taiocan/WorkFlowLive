---
artifact_type: work_order
id: WO-P14
status: DEPLOYED
actionable: true
---

# WO-P14 — Activity-based blocks

PRODUCT · usability need shown in daily use · After: P13

## Need

Codex has no plan tool, so its card shows only "Unstructured activity · last tool: Bash", even during hours of work. The dashboard should visualise what WorkFlow Live actually observes, without reconstructing what the agent intends.

## Deliverable

The hook classifies each observed tool call into one of six fixed categories and sends only the category.

| Category | Examples |
|---|---|
| Explore | Read, search, list |
| Implement | Write, edit, patch |
| Build | Compile, package |
| Test | Test, lint, validate |
| Git | Git operations |
| Other | Unrecognised or ambiguous |

- A small deterministic classifier with a fixed vocabulary (tool name, or program and first subcommand of a shell command). Compound commands whose parts disagree are Other. The command is inspected in memory and discarded; only the category is transmitted or stored.
- Event contract: optional `category` on activity events; older events stay readable.
- Collector: consecutive activities of the same category are merged; bounded per session.
- UI reuses the block row, with five rules:
  1. Native plan blocks when available.
  2. Otherwise observed activity blocks.
  3. Consecutive activities of the same category are merged.
  4. The latest eight blocks per execution segment are kept.
  5. Only the latest block is animated, and only while current activity supports it. Historical activity is never shown as completed planned tasks.
- Claude's hook matcher is not widened; Claude plan visualisation is unchanged.

## Acceptance criteria

1. Real Codex activity produces meaningful horizontal blocks without agent cooperation.
2. Existing Claude plan visualisation is unchanged.
3. No command content is transmitted or persisted (privacy test).
4. Existing history remains readable; storage remains bounded.
5. Hooks remain fail-open and within existing performance limits.
6. Unknown activity is never presented as known (Other is shown as Other).
7. Regression tests (classifier, state, view, isolated real-binary) plus one legitimate Codex session after deployment.

## Exclusions

Shell-command semantic interpretation beyond the fixed vocabulary, project-specific rules, inferred plans, percentages, command history or feeds, new panels, architecture mapping.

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
