---
artifact_type: work_order
id: WO-P14
status: PENDING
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

## Results
