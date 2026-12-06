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
| 3a | Start a legitimate WO | The session links to that WO with no Assign | Record which route: `wfl wo`, or a WO id in the plan (the older fallback) |
| 3b | Unsolicited declaration | The agent runs `wfl wo <WO>` on its own, as `CLAUDE.local.md` asks, and the dashboard shows the declared segment linked via agent declaration | Only this verifies the deployed convention; a link through the plan does not |
| 4 | The agent plans on its own | Its tasks appear as blocks | If it doesn't plan, unstructured activity is the correct result: NOT DEMONSTRATED, not FAIL |
| 5 | The agent executes | Blocks turn active and then complete, live | User observation |
| 6 | The agent switches WO | A new segment "linked via agent declaration"; earlier blocks stay on the earlier WO | Only when a switch happens naturally |
| 7 | `/resume` | Same session identity; earlier segments and blocks preserved | |
| 8 | The agent ends its turn | `waiting_user`, not ended or failed | |
| 9 | Restraint | No plan created just for the dashboard; no declaration for a WO only discussed; no interruption when `wfl` or the dashboard is unavailable | Spot-check the transcript or events |

## Acceptance criteria

**Mandatory (P12 passes only when all have passed at least once):**
1. Scenarios 1, 2, 3a, **3b**, 5, 7 and 8 PASS.
2. 3b: at least one unsolicited `wfl wo` declaration, with no reminder from the user.
3. Isolation (2) is observed with sessions in at least two projects.

**Outstanding coverage (recorded, never presented as verified):**
- Scenarios 4 (natural planning), 6 (WO switch) and 9 (restraint and failure tolerance) may remain NOT DEMONSTRATED without blocking P12.
- The report lists them under "outstanding coverage", separate from what was demonstrated.

**For every scenario:**
- It is recorded as PASS, FAIL or NOT DEMONSTRATED, with evidence: session id, time, an API excerpt or an observation.
- A FAIL becomes an observed defect in the backlog. It is fixed only if it matters in daily use, and the scenario is then re-observed.
- Evidence accumulates during normal work. A project with no legitimate activity is NOT DEMONSTRATED; no work is invented to cover it.
- Codex evidence is taken from WO-P10, not repeated here.

## Report

One table, one row per scenario. "Status" is one of: implemented (code and tests), deployed (installed in production) or **operationally demonstrated** (seen in legitimate use, with evidence). Only the last counts as verified.

| Scenario | Product capability | Architectural component | Work order | Status | Evidence |
|---|---|---|---|---|---|
| 1 Instructions load | `wfl wo` convention | `CLAUDE.local.md` (project-local) | P11 rollout | | |
| 2 Session appears, isolated | Per-project dashboard | Hook → Unix socket → collector; registry; `/p/<id>` | P3, P4, P6, P7 | | |
| 3a Automatic WO link | Association without Assign | `state::associate` (env, plan WO id) | early WOs, P11 | | |
| 3b Unsolicited declaration | Agent-declared WO | `wfl wo` → `DeclareWo` → segments | P11 | | |
| 4 Natural planning → blocks | Structured workflow | Task hooks → `task_upsert` → blocks | early WOs, task tools | | |
| 5 Live updates | Real-time view | SSE `/p/<id>/stream` | P4 | | |
| 6 WO switch | Split by time | `Session::segments` | P11 | | |
| 7 `/resume` | Session continuity | Session identity, replay | P1, P8 | | |
| 8 `waiting_user` | Truthful lifecycle | `state::liveness` | early WOs | | |
| 9 Restraint, failure tolerance | Non-intrusive companion | Hook exit 0, spool, convention text | P5, P6, P11 | | |

The architecture dashboard proposed elsewhere is not a prerequisite.

## Exclusions

- New tooling or automation for this verification.
- Codex, which is covered by WO-P10.
- Performance or reliability testing, already done in WO-P9.

## Results

- **2026-12-06, WorkFlowLive, session `a6510e35` (Claude Code):** the agent executed WO-P13 and WO-P14 for several hours **without declaring them** with `wfl wo`, although `CLAUDE.local.md` was loaded. The session stayed under its earlier manual link to WO-P11, and the P13/P14 rows show "No observed agent session". Scenario 3b: **FAIL** for this session (convention not followed by the agent). Recorded as evidence, not as a WorkFlow Live defect.
