#!/usr/bin/env python3
"""WO-P9 multi-project soak.

Drives the *real* installed `wfl-hook` with synthetic but realistic Claude sessions in the given
(real) project directories, against a *separate* collector (its own data dir and port), so the
user's real dashboard is never polluted. The projects are registered only in the soak data dir.

Throughout the run it
  * runs up to --max-concurrent sessions at once, spread over all projects,
  * kills the soak collector with SIGKILL at random intervals (hooks spool and restart it),
  * verifies EVERY session through the HTTP API against exactly what was sent, and classifies a
    session it cannot find as legitimately evicted (it has its own eviction record in
    /p/<id>/retention) or unexplained missing (a failure),
  * audits every session once more at the end: retained, evicted (with a record), or missing,
  * checks project isolation (per-project pages, overview) periodically,
  * samples RSS / CPU / disk / loss counters every --sample-s seconds for the soak collector and
    for the user's real collector.

Outputs in --out: samples.csv, sessions.csv, events.log, summary.json (rewritten every sample).
Stop early by creating <out>/STOP.
"""
import argparse, csv, json, os, random, signal, subprocess, sys, threading, time, urllib.parse
from pathlib import Path

HOME = Path.home()
CLK = os.sysconf("SC_CLK_TCK")

p = argparse.ArgumentParser()
p.add_argument("--out", required=True)
p.add_argument("--projects", nargs="+", required=True)
p.add_argument("--hours", type=float, default=24)
p.add_argument("--port", type=int, default=8790)
p.add_argument("--max-concurrent", type=int, default=6)
p.add_argument("--start-every-s", type=float, default=10, help="mean seconds between session starts while active")
p.add_argument("--active-min", type=float, default=40)
p.add_argument("--idle-min", type=float, default=20)
p.add_argument("--kill-every-min", type=float, default=45, help="mean minutes between collector kills")
p.add_argument("--sample-s", type=float, default=60)
p.add_argument("--isolation-every-min", type=float, default=10)
p.add_argument("--verify-s", type=float, default=120, help="how long one session's verification may retry")
p.add_argument("--tail-s", type=float, default=130, help="wait after the load for the last verifications")
p.add_argument("--expect-eviction", action="store_true",
               help="accelerated run: fail unless sessions were evicted, the collector restarted after kills and the log rotated")
p.add_argument("--audit-only", action="store_true",
               help="only audit an existing --out (sessions.csv) against its data; writes AUDIT-POSTHOC, never RESULT")
p.add_argument("--bin", default=str(Path.home() / ".local/bin"), help="directory of the wfl-hook / workflowlive binaries under test")
p.add_argument("--collector-env", nargs="*", default=[], metavar="K=V",
               help="extra environment for the soak collector (inherited through the hook's auto-start), e.g. WFL_MAX_SESSIONS=150")
a = p.parse_args()

OUT = Path(a.out)
DATA = OUT / "data"
OUT.mkdir(parents=True, exist_ok=True)
os.chmod(OUT, 0o700)
BIN = Path(a.bin)
ENV = dict(os.environ, WFL_DATA_DIR=str(DATA), WFL_PORT=str(a.port))
ENV.pop("WFL_WORK_ORDER", None)
for kv in a.collector_env:
    k, _, v = kv.partition("=")
    if not k.startswith("WFL_") or k in ("WFL_DATA_DIR", "WFL_PORT"):
        raise SystemExit(f"--collector-env: {kv!r} is not an allowed WFL_ setting")
    ENV[k] = v
T0 = time.time()
END = T0 + a.hours * 3600
lock = threading.Lock()
stats = {"sessions_started": 0, "sessions_verified": 0, "sessions_evicted": 0, "sessions_mismatch": 0, "hook_calls": 0,
         "hook_failures": 0, "kills": 0, "restarts_seen": 0, "isolation_checks": 0, "isolation_failures": 0, "worker_errors": 0,
         "rotations_seen": 0}
hook_ms = []  # (t, ms)


def log(msg):
    line = f"{time.strftime('%Y-%m-%dT%H:%M:%S')} {msg}"
    with lock, open(OUT / "events.log", "a") as f:
        f.write(line + "\n")


def stopping():
    return time.time() >= END or (OUT / "STOP").exists()


def http(path, timeout=5):
    import http.client
    c = http.client.HTTPConnection("127.0.0.1", a.port, timeout=timeout)
    try:
        c.request("GET", path, headers={"Host": f"127.0.0.1:{a.port}"})
        r = c.getresponse()
        return r.status, r.read().decode()
    finally:
        c.close()


def scan_wos(proj):
    out = subprocess.run([str(BIN / "workflowlive"), "scan", "--project", proj], env=ENV, capture_output=True, text=True).stdout
    wos = []
    for pr in json.loads(out or "[]"):
        if pr["repo"] != str(Path(proj).resolve()):
            continue
        for i in pr["initiatives"]:
            if i["active"]:
                wos += [(i["id"], w["id"]) for w in i["work_orders"] if not w["terminal"]]
        return pr["id"], pr["repo"], wos
    raise SystemExit(f"{proj} not scanned")


# ---- collector processes --------------------------------------------------------------------
def collectors():
    soak, real = [], []
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            if open(f"/proc/{d}/comm").read().strip() != "workflowlive":
                continue
            st = open(f"/proc/{d}/stat").read().rsplit(")", 1)[1].split()
            if st[0] == "Z":
                continue
            env = open(f"/proc/{d}/environ", "rb").read().split(b"\0")
        except OSError:
            continue
        if f"WFL_DATA_DIR={DATA}".encode() in env:
            soak.append(int(d))
        elif not any(e.startswith(b"WFL_DATA_DIR=") for e in env):
            real.append(int(d))
    return soak, real


def proc_sample(pid):
    try:
        st = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        ticks = int(st[11]) + int(st[12])
        rss = next(int(l.split()[1]) for l in open(f"/proc/{pid}/status") if l.startswith("VmRSS:"))
        return ticks, rss
    except (OSError, StopIteration):
        return None


def dir_bytes(d):
    total, parts = 0, {}
    for f in Path(d).glob("*"):
        if f.is_file():
            n = f.stat().st_size
            total += n
            parts[f.name] = n
    return total, parts


# ---- hooks ------------------------------------------------------------------------------------
def hook(payload, wo=None):
    env = ENV if wo is None else dict(ENV, WFL_WORK_ORDER=wo)
    t = time.perf_counter()
    r = subprocess.run([str(BIN / "wfl-hook"), "claude"], input=json.dumps(payload).encode(), env=env, capture_output=True)
    ms = (time.perf_counter() - t) * 1000
    with lock:
        stats["hook_calls"] += 1
        hook_ms.append((time.time(), ms))
        if r.returncode != 0 or r.stdout:
            stats["hook_failures"] += 1


def run_session(n, pid, repo, wos):
    try:
        _run_session(n, pid, repo, wos)
    except Exception as e:  # a harness bug must never look like a quiet, healthy run
        with lock:
            stats["worker_errors"] += 1
        log(f"WORKER ERROR session {n}: {e!r}")


def _run_session(n, pid, repo, wos):
    sid = f"{n:08x}-soak-{random.getrandbits(32):08x}"
    wo = None
    if wos and random.random() < 0.5:
        init, w = random.choice(wos)
        wo = f"{init}/{w}"
    k = random.randint(0, 6)
    c = random.randint(0, k)
    ended = random.random() < 0.8
    cwd = repo
    pause = lambda: time.sleep(random.uniform(0.1, 2.0))
    base = {"session_id": sid, "cwd": cwd}
    hook({**base, "hook_event_name": "SessionStart", "source": "startup"}, wo); pause()
    hook({**base, "hook_event_name": "UserPromptSubmit", "prompt": "soak prompt (never stored)"}, wo); pause()
    for i in range(1, k + 1):
        hook({**base, "hook_event_name": "PostToolUse", "tool_name": "TaskCreate", "tool_use_id": f"{sid}-c{i}",
              "tool_input": {"subject": f"Step {i}", "description": "soak description (never stored)"},
              "tool_response": {"task": {"id": str(i), "subject": f"Step {i}"}}}, wo)
    pause()
    for i in range(1, c + 1):
        for status in ("in_progress", "completed"):
            hook({**base, "hook_event_name": "PostToolUse", "tool_name": "TaskUpdate", "tool_use_id": f"{sid}-u{i}-{status}",
                  "tool_input": {"taskId": str(i), "status": status}, "tool_response": {"success": True}}, wo)
            pause()
        if random.random() < 0.1:
            hook({**base, "hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "x"}, wo)
    hook({**base, "hook_event_name": "Stop"}, wo)
    if ended:
        pause()
        hook({**base, "hook_event_name": "SessionEnd", "reason": "prompt_input_exit"}, wo)
    exp = {"sid": sid, "short": sid[:8], "project": pid, "wo": wo, "tasks": k, "completed": c, "ended": ended, "done_at": time.time()}
    with lock:
        finished.append(exp)
    threading.Thread(target=verify, args=(exp,), daemon=True).start()


# ---- verification -------------------------------------------------------------------------------
wo_keys = {}  # (pid, "INIT/WO") -> key
finished = []  # every session the load produced (for the final audit)


def retention(pid):
    """(retained keys, evicted keys) of one project, from its own retention evidence."""
    code, body = http(f"/p/{pid}/retention")
    if code != 200:
        raise RuntimeError(f"retention {pid}: {code}")
    r = json.loads(body)
    return set(r["retained"]), {e["key"] for e in r["evictions"]}, r


def find_session(exp):
    pid = exp["project"]
    if exp["wo"]:
        key = wo_keys.get((pid, exp["wo"]))
        if key is None:
            code, body = http(f"/p/{pid}/state")
            if code != 200:
                return None
            for i in json.loads(body)["projects"][0]["initiatives"]:
                for w in i["work_orders"]:
                    wo_keys[(pid, f"{i['id']}/{w['id']}")] = w["key"]
            key = wo_keys.get((pid, exp["wo"]))
        code, body = http(f"/p/{pid}/history?" + urllib.parse.urlencode({"wo": key, "limit": 50}))
        if code != 200:
            return None
        sessions = json.loads(body)["sessions"]
    else:
        code, body = http(f"/p/{pid}/state")
        if code != 200:
            return None
        sessions = json.loads(body)["unassigned"]
    return next((s for s in sessions if s["session_short"] == exp["short"]), None)


def verify(exp):
    deadline = time.time() + a.verify_s  # covers a collector kill + restart + spool drain
    why = "not found"
    while time.time() < deadline:
        time.sleep(3)
        try:
            s = find_session(exp)
        except Exception as e:  # collector down right now
            why = f"api: {e}"
            continue
        if s is None:
            why = "not found"
            try:
                _, evicted, _ = retention(exp["project"])
            except Exception as e:
                why = f"not found; retention api: {e}"
                continue
            if f"claude:{exp['sid']}" in evicted:  # removed by the session cap, with its own record
                with lock:
                    stats["sessions_evicted"] += 1
                write_session(exp, "evicted", "eviction record")
                return
            continue
        blocks = s["blocks"]
        done = sum(1 for b in blocks if b["status"] == "completed")
        ok = len(blocks) == exp["tasks"] and done == exp["completed"] and ((s["liveness"] == "ended") == exp["ended"])
        ok = ok and s.get("lost") is None and (s["assoc_source"] == "env") == bool(exp["wo"])
        if ok:
            with lock:
                stats["sessions_verified"] += 1
            write_session(exp, "ok", "")
            return
        why = f"blocks={len(blocks)} done={done} liveness={s['liveness']} assoc={s['assoc_source']} lost={s.get('lost')}"
    with lock:
        stats["sessions_mismatch"] += 1
    write_session(exp, "MISMATCH", why)
    log(f"MISMATCH {exp} {why}")


def write_session(exp, result, detail):
    with lock:
        new = not (OUT / "sessions.csv").exists()
        with open(OUT / "sessions.csv", "a", newline="") as f:
            w = csv.writer(f)
            if new:
                w.writerow(["done_at", "project", "sid", "wo", "tasks", "completed", "ended", "result", "detail", "verified_after_s"])
            w.writerow([int(exp["done_at"]), exp["project"], exp["sid"], exp["wo"] or "", exp["tasks"], exp["completed"], exp["ended"], result, detail,
                        round(time.time() - exp["done_at"], 1)])


def isolation_check(projects):
    try:
        all_shorts = {}
        pages = {}
        for pid, repo, _ in projects:
            code, body = http(f"/p/{pid}/state")
            if code != 200:
                return
            pages[pid] = (repo, json.loads(body))
        code, ov = http("/projects")
        failures = []
        if "soak-" in ov:
            failures.append("overview contains session data")
        for pid, (repo, v) in pages.items():
            ss = list(v["unassigned"]) + [s for p_ in v["projects"] for i in p_["initiatives"] for w in i["work_orders"] for s in w["sessions"]]
            for s in ss:
                if s["repo"] != repo:
                    failures.append(f"{pid} shows a session of {s['repo']}")
                all_shorts.setdefault(s["session_short"], set()).add(pid)
        failures += [f"session {k} on pages {sorted(v)}" for k, v in all_shorts.items() if len(v) > 1]
        with lock:
            stats["isolation_checks"] += 1
            if failures:
                stats["isolation_failures"] += 1
        if failures:
            log(f"ISOLATION FAILURE {failures[:5]}")
    except Exception as e:
        log(f"isolation check skipped: {e}")


# ---- main loops -------------------------------------------------------------------------------
def active_now():
    cycle = (a.active_min + a.idle_min) * 60
    return ((time.time() - T0) % cycle) < a.active_min * 60


def load_loop(projects):
    n = 0
    running = []
    while not stopping():
        running = [t for t in running if t.is_alive()]
        if active_now() and len(running) < a.max_concurrent:
            pid, repo, wos = random.choice(projects)
            n += 1
            t = threading.Thread(target=run_session, args=(n, pid, repo, wos), daemon=True)
            t.start()
            running.append(t)
            with lock:
                stats["sessions_started"] += 1
        time.sleep(random.expovariate(1 / a.start_every_s))
    for t in running:
        t.join(timeout=60)


def kill_loop():
    while not stopping():
        time.sleep(random.expovariate(1 / (a.kill_every_min * 60)))
        if stopping():
            break
        soak, _ = collectors()
        for pid in soak:
            os.kill(pid, signal.SIGKILL)
            with lock:
                stats["kills"] += 1
            log(f"KILL -9 soak collector {pid} ({'active' if active_now() else 'idle'} phase)")


def sample_loop(projects):
    prev = {}
    last_iso = 0
    last_soak_pid = None
    last_prev = None  # identity of events.prev.jsonl: changes on every log rotation
    f = open(OUT / "samples.csv", "a", newline="")
    w = csv.writer(f)
    if f.tell() == 0:
        w.writerow(["t", "elapsed_h", "phase", "soak_pid", "soak_rss_kb", "soak_cpu_pct", "real_pid", "real_rss_kb", "real_cpu_pct",
                    "soak_disk_bytes", "real_disk_bytes", "spool_bytes", "lost_total", "sessions_started", "verified", "mismatch",
                    "kills", "hook_p50_ms", "hook_p99_ms"])
    while True:
        now = time.time()
        soak, real = collectors()
        row_proc = {}
        for name, pids in (("soak", soak), ("real", real)):
            pid = pids[0] if pids else None
            s = proc_sample(pid) if pid else None
            cpu = ""
            if s and prev.get(name) and prev[name][0] == pid:
                cpu = round(100 * (s[0] - prev[name][1]) / CLK / (now - prev[name][2]), 2)
            prev[name] = (pid, s[0], now) if s else None
            row_proc[name] = (pid or "", s[1] if s else "", cpu)
        if soak and last_soak_pid and soak[0] != last_soak_pid:
            with lock:
                stats["restarts_seen"] += 1
            log(f"collector running again as {soak[0]} (was {last_soak_pid})")
        last_soak_pid = soak[0] if soak else last_soak_pid
        try:
            stp = os.stat(DATA / "events.prev.jsonl")
            ident = (stp.st_ino, stp.st_mtime_ns)
            if ident != last_prev:
                with lock:
                    stats["rotations_seen"] += 1
                last_prev = ident
        except OSError:
            pass
        soak_disk, parts = dir_bytes(DATA)
        real_disk, _ = dir_bytes(HOME / ".local/share/workflowlive")
        try:
            ls = json.load(open(DATA / "spool-stats.json"))
            lost = sum(v["overflow"] + v["unreadable"] + v["rejected"] for v in ls["projects"].values())
        except (OSError, ValueError):
            lost = 0
        with lock:
            recent = sorted(ms for t, ms in hook_ms if t > now - 3600)
            del hook_ms[: max(0, len(hook_ms) - 200000)]
            st = dict(stats)
        p50 = round(recent[len(recent) // 2], 2) if recent else ""
        p99 = round(recent[int(len(recent) * 0.99) - 1], 2) if len(recent) >= 100 else ""
        w.writerow([int(now), round((now - T0) / 3600, 3), "active" if active_now() else "idle", *row_proc["soak"], *row_proc["real"],
                    soak_disk, real_disk, parts.get("spool.jsonl", 0), lost, st["sessions_started"], st["sessions_verified"],
                    st["sessions_mismatch"], st["kills"], p50, p99])
        f.flush()
        summary = {"started": T0, "now": now, "elapsed_h": round((now - T0) / 3600, 3), "stats": st, "lost_events": lost,
                   "soak_disk": parts, "hook_ms_last_hour": {"p50": p50, "p99": p99, "n": len(recent)}}
        (OUT / "summary.json").write_text(json.dumps(summary, indent=1))
        if now - last_iso > a.isolation_every_min * 60:
            isolation_check(projects)
            last_iso = now
        if stopping():
            break
        time.sleep(a.sample_s)


def ensure_collector():
    """The audit needs the collector: a kill late in an idle phase leaves none (no hook call
    is left to auto-start it). Start it the way the hook would, and wait for it."""
    if collectors()[0]:
        return
    subprocess.Popen([str(BIN / "workflowlive"), "serve"], env=ENV, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                     stderr=subprocess.DEVNULL, start_new_session=True)
    deadline = time.time() + 30
    while time.time() < deadline:
        try:
            if http("/health")[0] == 200:
                log("collector started for the final audit")
                return
        except OSError:
            pass
        time.sleep(0.5)
    log("collector did not start for the final audit")


def final_audit(projects):
    """Every session produced: retained, evicted with its own record, or missing (a failure).
    Also checks each project's unassigned-eviction counter against its records."""
    audit = {"retained": 0, "evicted": 0, "missing": 0, "counter_mismatch": 0, "records_dropped": 0}
    ensure_collector()
    try:
        ev = {pid: retention(pid) for pid, _, _ in projects}
    except Exception as e:
        audit["error"] = repr(e)
        log(f"AUDIT ERROR {e!r}")
        return audit
    with lock:
        done = list(finished)
    for exp in done:
        retained, evicted, _ = ev[exp["project"]]
        key = f"claude:{exp['sid']}"
        if key in retained:
            audit["retained"] += 1
        elif key in evicted:
            audit["evicted"] += 1
        else:
            audit["missing"] += 1
            log(f"AUDIT MISSING {exp}")
    for pid, (_, _, r) in ev.items():
        # Expired eviction records make "evicted" unprovable for the oldest sessions: a run
        # must stay within the record capacity to classify every session.
        audit["records_dropped"] = max(audit["records_dropped"], r["records_dropped"])
        unlinked = sum(1 for e in r["evictions"] if not e["linked"])
        # Exact while no record was dropped; otherwise the counter may only be larger.
        counted = r["unassigned_removed"] + r["unassigned_removed_unattributed"]
        if (r["records_dropped"] == 0 and r["unassigned_removed"] != unlinked) or counted < unlinked:
            audit["counter_mismatch"] += 1
            log(f"AUDIT COUNTER {pid}: unassigned_removed={r['unassigned_removed']} records={unlinked}")
    log(f"audit {json.dumps(audit)}")
    return audit


def build_info():
    """Commit, working-tree state, binary hashes and effective configuration of this run."""
    repo = Path(__file__).resolve().parent.parent
    git = lambda *c: subprocess.run(["git", "-C", str(repo), *c], capture_output=True, text=True).stdout.strip()
    return {"commit": git("rev-parse", "HEAD"), "dirty_files": len(git("status", "--porcelain").splitlines()),
            "bin": str(BIN), "wfl_hook_sha256": sha256(BIN / "wfl-hook"), "workflowlive_sha256": sha256(BIN / "workflowlive"),
            "collector_env": {k: v for k, v in ENV.items() if k.startswith("WFL_")}, "args": vars(a)}


def sha256(path):
    import hashlib
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def audit_only():
    with open(OUT / "sessions.csv") as f:
        for row in csv.DictReader(f):
            finished.append({"sid": row["sid"], "project": row["project"]})
    pids = sorted({e["project"] for e in finished})
    audit = final_audit([(pid, None, None) for pid in pids])
    audit["sessions_in_csv"] = len(finished)
    (OUT / "AUDIT-POSTHOC").write_text(json.dumps({"audit": audit, "build": build_info(), "at": time.strftime("%Y-%m-%dT%H:%M:%S")}, indent=1) + "\n")
    print(json.dumps(audit))
    for pid in collectors()[0]:
        os.kill(pid, signal.SIGTERM)


def main():
    # Register the projects in the soak data dir only, with the ids and canonical roots the
    # collector itself computes (`workflowlive scan`). The projects' own hook files are never
    # touched, so a build under test (--bin) cannot re-point the user's real hooks.
    projects = [scan_wos(proj) for proj in a.projects]
    DATA.mkdir(parents=True, exist_ok=True)
    os.chmod(DATA, 0o700)
    reg = {"v": 1, "projects": sorted(({"id": pid, "path": repo, "registered_us": int(time.time() * 1e6)} for pid, repo, _ in projects),
                                      key=lambda e: e["path"])}
    tmp = DATA / "projects.json.tmp.soak"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(reg, f, indent=2)
    os.replace(tmp, DATA / "projects.json")
    log(f"soak start: {a.hours} h, projects {[p[0] for p in projects]}, WOs {[len(p[2]) for p in projects]}, args {vars(a)}")
    info = build_info()
    (OUT / "BUILD.json").write_text(json.dumps(info, indent=1))
    log(f"build under test: {json.dumps(info)}")
    threads = [threading.Thread(target=load_loop, args=(projects,), daemon=True), threading.Thread(target=kill_loop, daemon=True)]
    for t in threads:
        t.start()
    sample_loop(projects)
    threads[0].join(timeout=120)
    time.sleep(a.tail_s)  # let the last verifications finish
    audit = final_audit(projects)
    with lock:
        st = dict(stats)
    lost = json.loads((OUT / "summary.json").read_text())["lost_events"]
    unverified = st["sessions_started"] - st["sessions_verified"] - st["sessions_evicted"] - st["sessions_mismatch"] - st["worker_errors"]
    failed = (st["worker_errors"] or st["hook_failures"] or st["sessions_mismatch"] or st["isolation_failures"] or lost
              or st["hook_calls"] == 0 or st["sessions_verified"] == 0 or unverified
              or audit.get("missing") or audit.get("counter_mismatch") or audit.get("error") or audit.get("records_dropped"))
    if a.expect_eviction and not (audit.get("evicted") and st["restarts_seen"] and st["rotations_seen"]):
        log(f"EXPECTED STRESS MISSING evicted={audit.get('evicted')} restarts={st['restarts_seen']} rotations={st['rotations_seen']}")
        failed = True
    verdict = "FAILED" if failed else "PASSED"
    log(f"soak end: {verdict} {json.dumps(st)} lost={lost} unverified={unverified} audit={json.dumps(audit)}")
    (OUT / "RESULT").write_text(f"{verdict}\n{json.dumps(st)}\nlost={lost} unverified={unverified}\naudit={json.dumps(audit)}\n"
                                f"build={json.dumps(info)}\n")
    for pid in collectors()[0]:
        os.kill(pid, signal.SIGTERM)


if __name__ == "__main__":
    audit_only() if a.audit_only else main()
