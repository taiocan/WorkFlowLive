---
artifact_type: work_order
id: WO-P8
status: PENDING
actionable: true
---

# WO-P8 — Resume Continuity

PRODUCT · After: P1

## Deliverable

A `/resume`d session continues where its dashboard history left off, or is shown honestly as a new, unlinked session.

## Work

- If WO-P1 shows that `/resume` keeps the `session_id`, close this WO with no code. The reopen logic in `state.rs` and its test already cover that case.
- Otherwise, link the new id to the previous one only through evidence present in the hook payload. Never guess. Without evidence the session stays unassigned, and one click assigns it.

## Acceptance criteria

1. A resumed session keeps its WO association and earlier blocks, or appears unassigned with its reason.
2. A session is never linked to a previous one without payload evidence.

## Exclusions

Transcript parsing.

## Results
