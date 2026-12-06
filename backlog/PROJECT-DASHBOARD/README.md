# PROJECT-DASHBOARD — Work Orders

Make WorkFlow Live **per project**: open VS Code, start or `/resume` a Claude (later Codex) session, and the project's own dashboard is up to date, including earlier work in its active initiatives.

## Guarantees (outrank every feature)

1. **Isolation:** a project dashboard never exposes another project's activity. This is enforced server-side for state, SSE, history and assignment.
2. **Observability:** missing, delayed, rejected or discarded events are never presented as complete history. Any loss is counted, its reason is recorded, and it is shown.

## Architecture (decided)

- **One collector, shared.** Data is partitioned by a stable `project_id`.
- **Opt-in project registry.** Only registered projects are monitored. `~/projects` is no longer scanned by default.
- **Auto-start on `SessionStart`,** for registered projects only. It is idempotent and non-blocking, and the single-instance lock guarantees one collector at most.
- **`workflowlive open`** is a convenience command that prints the project link. Collection never depends on it, and no browser is opened automatically.
- **No new services, databases or layers.** Hooks stay fail-open.

## Boundary

WorkFlow Live stays outside CodeOS governance. These WOs carry no Codeos gate lines, and nothing here writes to governed artifacts of other projects. This README uses the CodeOS backlog convention only so that WorkFlow Live can display its own backlog.

## Execution order

P1 → P3 → P4 → P2 → P5 → P6 → P7 → P8 (if needed) → P9 → P10 → P11 → P12 (alongside P10) → P13 → P14. P10's results are recorded after P13 is deployed. P2 and P5 can also proceed independently. `After` is planning order only.

## Work orders

| WO | Kind | Deliverable | After | Status |
|---|---|---|---|---|
| [WO-P1](WO-P1-vscode-pilot.md) | HUMAN+OPS | VS Code pilot verified | — | DONE |
| [WO-P2](WO-P2-wo-history-and-retention.md) | PRODUCT | WO history with a stated retention policy | — | DONE |
| [WO-P3](WO-P3-project-registry.md) | PRODUCT | Opt-in project registry with stable project IDs | — | DONE |
| [WO-P4](WO-P4-isolated-project-dashboard.md) | PRODUCT | Server-side isolated per-project dashboard | P3 | DONE |
| [WO-P5](WO-P5-durable-spool.md) | PRODUCT | Durable spool with explicit, measured loss | — | DONE |
| [WO-P6](WO-P6-auto-start.md) | PRODUCT | Auto-start collector on SessionStart | P3, P5 | DONE |
| [WO-P7](WO-P7-open-command.md) | PRODUCT | `workflowlive open` + install on PATH | P4, P6 | DONE |
| [WO-P8](WO-P8-resume-continuity.md) | PRODUCT | Resume continuity (only if P1 finds a defect) | P1 | CLOSED (not required) |
| [WO-P9](WO-P9-multi-project-soak.md) | OPS | Multi-project soak | P1–P8 | DONE (REMEDIATED — VERIFIED: run 1 FAILED — cause identified; remediation verified 2026-11-29) |
| [WO-P10](WO-P10-codex-live-run.md) | HUMAN+OPS | Codex live integration verification | P6 | PENDING |
| [WO-P11](WO-P11-agent-declared-wo.md) | PRODUCT | Agent-declared work order (`wfl wo`) | P9 | DONE (deployed 2026-11-29) |
| [WO-P12](WO-P12-operational-e2e-acceptance.md) | HUMAN+OPS | Operational E2E acceptance (Claude Code, verification only) | P11 rollout | PENDING |
| [WO-P13](WO-P13-codex-lifecycle-attribution.md) | PRODUCT | Correct Codex lifecycle attribution (observed defect) | P10 finding | DEPLOYED — AWAITING LIVE-USE VERIFICATION (2026-12-06) |
| [WO-P14](WO-P14-activity-blocks.md) | PRODUCT | Activity-based blocks (usability need) | P13 | DEPLOYED — AWAITING LIVE-USE VERIFICATION (revised design, 2026-12-06) |

This table is the only place WO status is kept, and front matter must match it.

## Exclusions

- Per-project storage folders (partitioning is logical, by `project_id`).
- Per-project processes and ports.
- Opening a browser automatically.
- Transcript backfill.

## Operational use (2026-12)

- **P9 and P11 are closed.** P9 is REMEDIATED — VERIFIED, with run 1 kept as FAILED — cause identified. P11 was deployed on 2026-11-29.
- **Production hooks** are permanent in Codeos, WorkFlowLive and EvidenceAtlas.
- **Installed, awaiting live-use verification (2026-12-04):**
  - The optional `wfl wo` convention, in a project-local, uncommitted `CLAUDE.local.md` in all three projects (excluded through `.git/info/exclude`; text in `docs/wo-declaration-convention.md`). Governed CodeOS files are unchanged.
  - Claude task tools turned on in Codeos and WorkFlowLive. EvidenceAtlas already had them.
  - Agents use the tools naturally. No plan is ever required for the dashboard.
- **Live-use verification** happens in the next legitimate session in each project, with no artificial pilots:
  - `/memory` lists `CLAUDE.local.md`;
  - an agent's `wfl wo` shows as a segment "linked via agent declaration";
  - task blocks appear when the agent plans.
- **WO-P10** (Codex live integration) is now eligible and stays separate from this rollout. Codex 0.173.0 still exposes no plan tool, so Codex sessions show as unstructured activity; that is an integration limitation.
- **WO-P12** (operational E2E acceptance, verification only) gathers evidence of the Claude Code journey during normal work. WorkFlow Live is fully operationally verified only when P10 and P12 are done.
- **After P10, maintenance mode:** no feature expansion. Changes only for defects or usability needs shown in everyday use.
- From here on, changes follow observed defects or demonstrated usability needs.
- **2026-12-06:** a real Codex session showed a lifecycle defect (shared app-server daemon → wrong agent process) and that unstructured Codex activity is uninformative in practice. These are addressed by WO-P13 and WO-P14, at the user's request.
- **Deployment of P13/P14 accepted (2026-12-06). Maintenance mode continues:** no further features, artificial test sessions or soak tests. Operational verification is completed through P10, P12, P13 and P14 during ordinary development, against three outcomes:
  - **Correctness:** independent Codex sessions do not affect each other's lifecycle status.
  - **Informativeness:** activity blocks give meaningful insight into ongoing work, not merely that something is happening. Correct classification and rendering alone do not demonstrate this; the user's judgement does.
  - **Non-interference:** neither agent needs extra instructions, permissions or manual actions solely for the dashboard.
- The Architecture Observability proposal stays separate, pending the corresponding CodeOS architecture definition.
