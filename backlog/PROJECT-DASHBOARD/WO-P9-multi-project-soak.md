---
artifact_type: work_order
id: WO-P9
status: DONE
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

### Verification of the remediation

All runs share one setup:
- separate data dir and port 8791; projects registered in the soak data dir only, with no project hook file touched;
- deliberately small limits so evictions repeat: `WFL_MAX_SESSIONS=150`, `WFL_HARD_MAX_SESSIONS=200`, `WFL_RECENT_PROTECTION_S=1200`;
- prune every 12 min (`WFL_TICK_MS=2000`), and a 256 KB log (`WFL_LOG_MAX_BYTES=262144`) so it rotates often;
- `kill -9` about every 6 min; 40 min active / 20 min idle cycles; up to 8 concurrent sessions.

Every run must pass all of these:
- no session is missing without its own eviction record;
- no mismatches, no lost events, no isolation failures;
- each counter equals its records, and no record was dropped;
- evictions, restarts and log rotations all actually happened.

| Run | Build | Verdict | Notes |
|---|---|---|---|
| Accelerated 3 h | `c9e91f5` | **FAILED** (harness) | 2,340/2,340 sessions verified, 0 lost, 22 kills, 27 rotations, 0 isolation failures. A `kill -9` in the last idle phase left no collector, so the final audit could not connect. A post-hoc diagnostic audit (`AUDIT-POSTHOC`, not used as a pass) found 150 retained, 2,190 evicted with records and 0 missing. The harness was fixed in `d4d430e`: the audit starts the collector. |
| Isolated P11 smoke test | `c9e91f5` binaries | **FAILED** 15/18 | Found F2: re-declaring a WO after a manual correction opened no new segment. Fixed in `a191998`. |
| Accelerated 2 h (first attempt) | `d4d430e` | superseded | Stopped when F2 changed the binaries. Kept as `accel-2h-superseded`. |
| Isolated P11 smoke test | `a191998` binaries | **PASSED** 18/18 | Transitions, historical attribution, manual precedence, re-declaration after a correction, resume, survival of `kill -9`, no command or prompt text stored, production never contacted. |
| **Accelerated 2 h** | **`92a8c3d`** (clean tree) | **PASSED** | Details below. |

**Details of the passing 2 h run:**
- 1,584/1,584 sessions verified, 0 mismatches, 0 lost events.
- Audit: 150 retained, 1,434 evicted with records, 0 missing, 0 counter mismatches, 0 records dropped.
- 19 kills, 17 restarts, 18 rotations, 0 isolation failures. A late kill again left no collector, and the audit started it.
- Collector RSS at most 11.5 MB; hook p99 at most 6.7 ms; disk at most 2.7 MB. Idle CPU averaged 0.43 % because of the 5× faster test tick (24 h run at the production tick: 0.07 %).

**Build that passed:** `wfl-hook` `22ef4610…5c89`, `workflowlive` `92a6ad19…9b992`, `wfl` `f479a678…a1fe`. The source is identical to `a191998`.

**Evidence:** `~/.local/share/workflowlive-p9/`. The run directories are read-only and have `*.MANIFEST.sha256` files.

### Deployment (2026-11-29)

1. **Rollback checkpoint:** `~/.local/share/workflowlive-rollback-20261129-182410`. It holds the old binaries, the full data dir (production collector stopped cleanly first), every project hook file and backup, and the git excludes, with sha256 for each.
2. **State compatibility:** the old and new collector, each on a copy of the checkpoint, reconstruct identical shown sessions, blocks, sources, earlier counts, "removed by limit" counters and paginated histories for all 3 projects. The new counters start at 0.
3. **P9 changes restored**, after re-checking that the current files differed from the backups only by P9 changes:
   - Codeos `settings.local.json` and `.git/info/exclude` are byte-identical to the backups. Our installer's `settings.local.json.wfl-backup` was removed, after checking it held only our hooks. Codeos `git status` is clean.
   - `WorkFlowLive/.claude`: only our two files were removed, then the folder itself, which was empty.
   - The registry was restored from its backup.
4. **Installed** the passing build from `target/release`; the installed hashes equal the tested ones. Production hooks were installed in Codeos, WorkFlowLive and EvidenceAtlas with `wfl-hook install-claude`, then relinked (approved for permanent use).
5. **Hook configuration checked in all 3 projects:**
   - all 8 events, each once, pointing at `~/.local/bin/wfl-hook`;
   - the `PostToolUse` matcher includes `Bash`;
   - other settings (`permissions`, `env`) and other hooks are preserved;
   - the EvidenceAtlas Codex hook points at the same binary;
   - no hook file is visible to git.
6. **Production collector** started by `workflowlive open`, which printed the link and opened no browser. All 3 project views are identical to the pre-deployment snapshot. Delivery checked over the production socket with an unregistered-directory event: 5 ms, counted only, on no project page.
7. **Non-interruption:** the hook exits 0, silently, in 4–5 ms, on garbage or empty input, a damaged registry with no collector, and an unwritable data dir.

**Rollback procedure:**
1. Stop the collector.
2. Copy the failed deployment's data dir aside (`~/.local/share/workflowlive-failed-<ts>`).
3. Put back the binaries, `data/` and the project hook files from the checkpoint, and restart with `workflowlive open`.
4. Disclose the gap: events received between the deployment and the rollback are only in the preserved failed-deployment data. The old binary cannot read P11's `declare_wo` events, so the data dir is restored rather than kept.

