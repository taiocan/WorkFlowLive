---
artifact_type: work_order
id: WO-P10
status: PENDING
actionable: true
---

# WO-P10 — Codex Live Integration Verification

HUMAN+OPS · After: P6; not before 2026-12-02 (Codex usage limit). Eligible since 2026-12-02.

## Deliverable

Evidence of what the native Codex integration does in a real session in EvidenceAtlas, the one project with Codex hooks. Any gap is recorded as an integration limitation, not as a WorkFlow Live defect.

## Scope (bounded, verification only)

- **Native session detection:** a Codex session started in EvidenceAtlas appears on the EvidenceAtlas page within seconds, with no step beyond the one-time hook trust.
- **Project isolation:** the session appears on no other project page and not on the overview.
- **WO association,** through the existing mechanisms only:
  - `WFL_WORK_ORDER` in the environment, if the user starts Codex that way;
  - otherwise a dashboard Assign.
  - Codex reads `AGENTS.md`, not `CLAUDE.local.md`, so the `wfl wo` convention does not reach it, and it is deliberately not added.
- **Lifecycle:** working while it runs, `waiting_user` after each turn (`Stop`), and an exit that is reported, or reconciled from the agent process when Codex sends no end event.
- **Structured planning:** re-checked on the installed version (see Pre-run findings). If it is still unavailable, the session must show as **unstructured activity**, which is the truthful representation.

## Work

1. Start `codex` in EvidenceAtlas once and choose "Trust all and continue" when it says the hooks need review.
2. Do one piece of legitimate work, the user's choice. No reminder to report progress; `wfl progress` stays optional and is not used.
3. Afterwards, collect the evidence read-only from the production collector (`/p/<id>/state`, `/p/<id>/history`, the event log) together with the user's observation of the page.

## Acceptance criteria

1. The session is detected and shown only on the EvidenceAtlas page.
2. The WO association is correct through `WFL_WORK_ORDER` or one Assign, and survives a collector restart.
3. The lifecycle is truthful: working, then `waiting_user` after a turn, then ended or reconciled after exit. Never "failed".
4. Without a native plan tool, unstructured activity is shown. No inferred blocks, no progress.
5. WorkFlow Live changes no project file, and the hooks never block or slow the session noticeably.

Each criterion is recorded as PASS, FAIL or NOT DEMONSTRATED, with evidence.

## Exclusions

- An inference engine for unstructured Codex activity.
- Additional LLM calls.
- Mandatory reporting conventions.
- Codex hooks in other projects.

## Pre-run findings (2026-12-04, read-only, `codex-cli 0.173.0`)

- **No plan tool.** `codex debug prompt-input` lists `exec`, `functions`, the agent/messaging tools, `clock`, `sleep` and `request_user_input`. There is **no `update_plan`**, and `codex features list` has no plan-tool flag. Structured planning is still unavailable, and this is an **integration limitation**. The normalizer keeps its `update_plan` snapshot support in case the tool returns.
- **Possible `SessionEnd` support.** The binary now contains the hook event name `SessionEnd`, while 0.172 fired only `SessionStart`, `UserPromptSubmit`, `PostToolUse` and `Stop`. Its support is not verified, and no hook is added speculatively; exit reconciliation from the agent process covers lifecycle either way.

## Live-run findings (2026-12-06, session `01a23f9f`, read-only)

- **Shared-daemon attribution (defect → WO-P13).** Codex 0.174 runs hooks inside one shared `codex app-server` daemon started by the first Codex TUI. All 323 events recorded that TUI (running in another project) as the agent process, so exit reconciliation would end the wrong session and never this one.
- **Agent-declared WO.** At 10:01 Codex ran `wfl wo WO-B1` itself, giving a segment "linked via agent declaration". Codex does not read `CLAUDE.local.md`; the source of this declaration is not yet explained and is recorded as observed, not as a verified route.

## Results
