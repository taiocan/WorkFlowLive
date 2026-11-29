---
artifact_type: work_order
id: WO-P9
status: IN_PROGRESS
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

### Run 1 — 24 h soak: FAILED — cause identified

The original verdict is kept as recorded. The acceptance criteria were not redefined.

**Build under test.** The `~/.local/bin` binaries installed at 2026-11-28 08:48:17. That is the working tree committed 27 s later as `119746a` (Unix-socket delivery).
- It does **not** include `26a07b3` (data dir private from the first write) or WO-P11.
- How this was established: the install time, plus strings inside the binaries (`collector.sock` is present; `cannot secure` and `now working on` are absent).
- sha256: `wfl-hook` `ff3098907cea549dcc1d9c1c8f3dde3f41782dd2094690257a4e13634d065e82`, `workflowlive` `86e6c218c428e82ddb84752085dc67fc94d78cda9b7ea98a5484da9dabf6ef82`.

**Configuration.** Production defaults: 2,000-session cap, hourly prune, 4 MB log.
- Harness `tools/soak.py` at `26f155c`, port 8790.
- 3 projects (EvidenceAtlas, Codeos, WorkFlowLive), up to 6 concurrent sessions.
- Cycles of 40 min active and 20 min idle; `kill -9` about every 45 min.
- Evidence is frozen (read-only) in `~/.local/share/workflowlive-p9/soak-24h`, with `soak-24h.MANIFEST.sha256`.

**Period.** 2026-11-28 13:01:52 to 2026-11-29 13:04:06.

| Measure | Result | Criterion |
|---|---|---|
| Sessions started / verified / mismatched | 5,679 / 5,677 / **2** | every session verified |
| Hook calls / failures | 56,476 / 0 | |
| Lost events (spool overflow, unreadable, rejected) | 0 | counters accurate |
| `kill -9` / recovered restarts | 20 / 20 | recovery |
| Isolation checks / failures | 143 / 0 | no project page shows another project's sessions |
| Soak collector RSS | max 18.6 MB (plateau about 13 MB once the cap filled at about 9 h) | ≤ 25 MB |
| Real collector RSS | max 3.7 MB, flat | ≤ 25 MB |
| Idle CPU (soak collector) | 0.07 % average | about 0 % |
| Soak data on disk | 8–12.3 MB, rotating | documented bounds |
| Hook latency p99 (hourly windows) | max 12.8 ms | ≤ 20 ms |
| Prompt or description text stored | none | |

**Finding F1: cap eviction of recent unlinked sessions, without a trace.** Both mismatches have one cause, and neither involves a lost event:
- From about 9 h on, sessions linked to active WOs alone filled the 2,000-session cap. The cap evicts never-linked sessions first, whatever their age, and such evictions were not recorded.
- **F1a (05:39):** a 5-second session ended in the same second as a planned `kill -9`. All 4 events reached the log and were applied after the restart. The startup prune then evicted the session, and the verifier found nothing.
- **F1b (11:24):** a session reported 3 tasks, but the dashboard showed 1, complete and with no warning.
  - Its collector had started right after a `kill -9` at 10:22:12, and its 360th tick (the hourly prune) fell at about 11:22:03.
  - That prune ran in the 1.6 s between the session's task creations and its first status update, and evicted it.
  - The later events re-created the session with only task 1. History was missing, and the page didn't say so.

### Remediation (commits `09d74ab`, `cd91f8f`, `c9e91f5`)

Principle: bounded history is acceptable; silently missing history is not.
- **Recent sessions protected.** A session active in the last 24 h is never evicted while there are at most 2,200 sessions (the hard cap), whatever its WO link. The hard cap overrides the protection; above it, ended sessions go first and live ones last. It is also enforced on ingest.
- **Eviction evidence.**
  - Every eviction is counted per WO, or per project for unassigned sessions. The counts are exact and durable, and survive restarts, crash replay and log rotation without double counting.
  - Each eviction also leaves a per-session record. The last 5,000 records are kept, and how many were dropped is reported.
  - Counters are bounded to 512 repositories plus one shared counter, which every project page shows.
- **Disclosure.**
  - The project page shows "N older unassigned session(s) … removed by the storage limit".
  - A session re-created after eviction (F1b) is marked "History incomplete".
  - `GET /p/<id>/retention` gives the evidence for one project only.
- **Verification.**
  - `soak.py` sorts every session into retained, evicted (it has its own record) or missing (a failure), and audits all sessions at the end.
  - The run fails if eviction records expired, or, with `--expect-eviction`, if no eviction, restart or rotation happened.
  - It writes `BUILD.json` (commit, dirty files, binary sha256, effective configuration).
- **Constraint (permanent).** The harness registers projects only in its own data dir and never touches project hook files. The 24 h harness rewrote them through `wfl-hook install-claude`; that path is gone.
- **Tests.**
  - Deterministic regressions for F1a (cap, crash, restart, startup prune), double counting, the record bound and isolation.
  - An end-to-end test with the real binary (cap, rotation, `kill -9`).
  - Each new rule was checked by breaking it on purpose: recent protection, re-eviction dedup, persistence and live-first.

