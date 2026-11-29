---
artifact_type: work_order
id: WO-P11
status: DONE
actionable: true
---

# WO-P11 — Agent-Declared Work Order (`wfl wo`)

PRODUCT · After: P9

## Deliverable

An agent can declare which work order it is working on now, for example `wfl wo WO-B2`, and the dashboard links the session accordingly. The link is agent-reported, not inferred, so the guarantee of truthful observability holds. This removes the manual Assign step when an agent moves to another WO in the same session.

## Decision (2026-11-28)

**Split by time.** Moving the whole session would attribute WO-B1's work to WO-B2 and distort the execution record.

- `wfl wo WO-B2` closes the current execution segment and opens a new WO-B2 segment within the same agent session. The session's identity does not change.
- The WO-B1 segment keeps its blocks with their last reported statuses and shows "segment ended · switched to WO-B2". WO-B2 receives what is reported from then on.
- A switch implies neither completion nor CodeOS acceptance.
- **Two separate operations:**

| Operation | Semantics |
|---|---|
| `wfl wo WO-B2` (agent) | Starts a new segment from that moment (prospective) |
| Dashboard Assign / unlink (user) | Corrects one segment's association (retrospective) |

- **A task belongs to the segment it was created in.** Late updates to it stay with that segment and do not follow the current WO.
- **Lean implementation.** The declaration is an event in the existing JSONL journal, and segments are derived from it. There is no new storage.

## Work

- **Convention** (like `wfl progress`):
  - `wfl wo <WO-ID | INITIATIVE/WO-ID>` and `wfl wo --none`.
  - `wfl` validates the arguments and prints an acknowledgement.
  - The hook observes the command and keeps only the parsed WO reference, never the command text.
- **Hooks.** Codex already observes Bash. Claude's `PostToolUse` matcher gains `Bash`; other Bash calls produce only tool-name activity. The latency impact must stay within p99 ≤ 20 ms.
- **Contract.**
  - New event kind `declare_wo { wo: Option<String> }`.
  - `assign` gains an optional `segment` (the segment's start time; absent means the first segment, which is backward compatible).
  - A task records the time it was first seen, `created_ts`.
- **Segments.**
  - Boundaries are the declarations in timestamp order. A repeated identical declaration adds no boundary.
  - Segment association:
    - the first segment: manual correction, then `WFL_WORK_ORDER`, then a WO ID in the first plan item;
    - later segments: manual correction for that segment, then the declared WO.
    - A manual correction never carries into a later segment, so it cannot disable a subsequent intentional `wfl wo` transition (review correction, 2026-11-28).
    - A repeated identical declaration opens no new segment, unless that segment was manually corrected before it: then the repeat is a transition away from the corrected WO. The isolated P11 smoke test found this case on 2026-11-29; it is covered by `redeclaring_after_a_manual_correction_is_a_transition`.
  - An unknown, ambiguous, inactive or other-project WO leaves that segment unassigned. The reason and a conflict note are shown.
  - `--none` leaves it unassigned with the reason "agent declared no work order".
- **Display.**
  - A session appears once per segment, under that segment's WO.
  - A closed segment shows its time range and "segment ended · switched to …". Its blocks still reported in progress or blocked are shown as last-known state.
  - Assign and unlink act on the segment shown.
- **Retention and history** work per segment. A session counts as linked if any segment is; evictions are recorded per segment and its WO.
- **Docs.** An optional snippet for `AGENTS.md` / `CLAUDE.md`. Nothing is added to governed CodeOS artifacts.

## Acceptance criteria

1. In a session linked to WO-B1, running `wfl wo WO-B2` makes the earlier blocks stay under WO-B1, in a closed segment that shows the switch. Later blocks appear under WO-B2 as "linked via agent declaration".
2. An update to a WO-B1 task that arrives after the switch stays in the WO-B1 segment.
3. A dashboard assignment corrects only the segment it was made on, before or after declarations.
4. A declaration of an unknown, ambiguous, inactive or other-project WO leaves its segment unassigned with the reason and a conflict. `wfl wo --none` leaves it unassigned with "agent declared no work order".
5. Segments survive restart and replay. A declaration delivered late, for example from the spool, takes its true place in time.
6. The hook stores no command text; a test asserts this.
7. Hook p99 stays ≤ 20 ms with the Claude Bash matcher enabled.

## Exclusions

Inferring the WO from file paths, branch names or prompts. Automatic switching without an explicit declaration.

## Results
2026-11-28. Implemented with the decided split-by-time semantics:

- **Contract** (`src/event.rs`): `declare_wo`, and `assign.segment`.
- **Parsing:** `src/progress.rs` (`find_wo_in_command`, `valid_wo_ref`) and `src/normalize.rs`.
- **Segments, tasks and association** (`src/state.rs`):
  - `Session::segments`, derived from `declarations` in time order;
  - `Task::created_ts`, the earliest report;
  - `associate_segment`, with per-segment `manual_seg`;
  - retention and eviction records per segment.
- **Views:** a session appears once per segment, and history is per segment (`src/view.rs`).
- **`/assign`:** checks the segment (`src/main.rs`).
- **Commands:** `wfl wo` (`src/bin/wfl.rs`), and Claude's `PostToolUse` matcher now includes `Bash` (`src/bin/wfl-hook.rs`).
- **UI:** segment chip, "Segment ended · switched to … at …", "linked via agent declaration", and segment-scoped Assign/unlink.
- **Docs:** `docs/wo-declaration-convention.md`.
- **Compatibility:** sessions without declarations have one segment and behave exactly as before. All previous tests pass unchanged, and older state files load because every new field has a default.

| # | Criterion | Evidence | Result |
|---|---|---|---|
| 1 | Earlier blocks stay under WO-B1 in a closed segment; later ones under WO-B2, "linked via agent declaration" | `declaration_splits_the_session_and_late_updates_stay_in_their_segment`. End to end (`tests/declare.rs`): real hook, a Claude Bash call `wfl wo WO-A3 && …`, and the real collector. WO-B1 shows "Read ✓, Draft ✓" with "switched to WO-A3"; WO-A3 shows the new block via `agent` | PASS |
| 2 | A late update stays in its original segment | The same tests: "Draft" completed after the switch stays under WO-B1. A task still "in progress" in a closed segment shows as last reported state | PASS |
| 3 | A dashboard assignment corrects only its own segment | `manual_correction_applies_to_its_segment_only`. End to end: `/assign` with `segment` moves only that segment (202); an unknown segment returns 404 | PASS |
| 3a | A manual assignment does not block a later declared transition | `manual_assignment_does_not_block_a_later_declared_transition`; fails when a later segment inherits the session's manual link (mutation check) | PASS |
| 4 | Unknown, ambiguous, inactive or other-project WO → unassigned with reason and conflict; `--none` → "agent declared no work order" | `unresolvable_or_empty_declarations_leave_their_segment_unassigned`, including a WO that exists only in another project | PASS |
| 5 | Survives restart and replay; late declarations take their true place in time | `segments_take_their_true_place_in_time_and_survive_replay`: out-of-order delivery of declarations and tasks, a repeated identical declaration, and a checkpoint round-trip | PASS |
| 6 | No command text stored | Unit (`wo_declaration_from_bash_keeps_no_command_text`) and end to end: the event log has `declare_wo` but neither the command nor its output | PASS |
| 7 | Hook p99 ≤ 20 ms with Claude's Bash matcher | Release, 300 calls each: ordinary Bash p50 1.63 / p99 2.44 ms; `wfl wo` p50 1.68 / p99 2.46 ms | PASS |

- **Retention:** `evicting_a_split_session_is_recorded_for_every_wo_it_touched`.
- **Mutation checks:** both failed as expected. Dropping the segment filter failed 3 tests; letting a late update move a task failed the split test.
- **Not yet deployed.** `./install.sh` was deliberately not run because the P9 soak is using the installed binaries. Run it after the soak: it installs the new binaries and re-links the hooks so Claude sessions also observe Bash.

**Deployment (2026-11-29).**
- An isolated smoke test with the candidate binaries first found F2 (re-declaring after a manual correction), fixed in `a191998`.
- It then passed 18/18 with the build that also passed the accelerated soak.
- That build was deployed in production (see WO-P9).

