---
artifact_type: work_order
id: WO-P12
status: PENDING
actionable: true
---

# WO-P12 — Operational E2E Acceptance (Claude Code)

HUMAN+OPS · verification only · After: P11 rollout (2026-12-04). It runs alongside P10; Codex evidence comes from WO-P10 and is not repeated here.

## Deliverable

Evidence that the installed product delivers its value during ordinary development in VS Code, without the user changing habits.

Earlier work showed that the components work: unit, integration and end-to-end tests, soak, crash recovery, the isolated P11 smoke test and the installation checks. This WO checks the user journey with the real installation.

## Conditions

- Use the installed production binaries, hooks and `CLAUDE.local.md` exactly as deployed, with Claude Code in VS Code.
- Use legitimate development work only. No simulated events, no dedicated test sessions.
- Never remind the agent to run `wfl wo` or to plan. Make no manual Assign during the automatic-association scenarios; an Assign made later for other reasons is recorded, not hidden.
- Collect evidence read-only from the production collector (`/p/<id>/state`, `/p/<id>/history`, `events.jsonl`, e.g. `declare_wo` and `task_upsert` events). Add the user's observation for what only a person can see, such as live updates on the page.

## Scenarios

| # | Scenario | Expected | Notes |
|---|---|---|---|
| 1 | Instructions load | `/memory` lists `CLAUDE.local.md` | Once per project |
| 2 | Start a session | It appears on the correct project page, and on no other page | |
| 3 | Start a legitimate WO | The session links to that WO with no Assign | Record whether through `wfl wo` or a WO id in the plan |
| 4 | The agent plans on its own | Its tasks appear as blocks | If it doesn't plan, unstructured activity is the correct result: NOT DEMONSTRATED, not FAIL |
| 5 | The agent executes | Blocks turn active and then complete, live | User observation |
| 6 | The agent switches WO | A new segment "linked via agent declaration"; earlier blocks stay on the earlier WO | Only when a switch happens naturally |
| 7 | `/resume` | Same session identity; earlier segments and blocks preserved | |
| 8 | The agent ends its turn | `waiting_user`, not ended or failed | |
| 9 | Restraint | No plan created just for the dashboard; no declaration for a WO only discussed; no interruption when `wfl` or the dashboard is unavailable | Spot-check the transcript or events |

## Acceptance criteria

1. Every scenario is recorded as PASS, FAIL or NOT DEMONSTRATED, with evidence (session id, time, API excerpt or observation).
2. Scenarios 1–3, 5, 7 and 8 PASS at least once, and isolation (2) is observed with sessions in at least two projects.
3. A FAIL becomes an observed defect in the backlog. It is fixed only if it matters in daily use, and the scenario is then re-observed.
4. Evidence accumulates during normal work. A project with no legitimate activity is NOT DEMONSTRATED; no work is invented to cover it.

## Exclusions

- New tooling or automation for this verification.
- Codex, which is covered by WO-P10.
- Performance or reliability testing, already done in WO-P9.

## Results
