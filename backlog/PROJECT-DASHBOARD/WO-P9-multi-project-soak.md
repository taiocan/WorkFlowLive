---
artifact_type: work_order
id: WO-P9
status: PENDING
actionable: true
---

# WO-P9 — Multi-Project Soak

OPS · After: P1–P8

## Deliverable

Evidence that the shared collector stays bounded, isolated and truthful across several enabled projects over a day of use.

## Work

- Enable EvidenceAtlas, Codeos (`maintenance/backlog`) and WorkFlowLive.
- Run concurrent sessions over 24 h, with at least one collector kill -9 and one machine-idle period.

## Acceptance criteria

1. RSS ≤ 25 MB, and idle CPU about 0%.
2. Recovery after kill -9 with loss counters accurate.
3. Disk use stays within the documented bounds.
4. Isolation re-checked: no project page contains another project's sessions.

## Exclusions

Remote or multi-user use.

## Results
