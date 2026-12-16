#!/usr/bin/env python3
"""Parallel watchdog for shoya project shelves (stdlib only, tiny footprint).

Runs every 2-3h via ops/systemd/honya-watchdog.timer and performs:

1. Process/lock check: every shelf project (subdir with PROJECT.md, one
   level under the shelf root) carrying a `.honya.lock` file
   ({pid, mode, started_at} — format owned by the Rust lane):
   live PID (kill(pid,0)) = running run; dead PID = stale lock, removed.
2. debug.log scan: error / rate-limit repetition inside the window.
3. Disk + shelf sanity: free space, readable project dirs, writable config.
4. Optional model_rotator hook: --with-rotator runs
   ops/model_rotator.py check-and-rotate as a subprocess.
5. Status: atomic per-project <proj>/.honya-watchdog.json (plus the
   watchdog-status.json alias the WebUI shelf scan reads) and one
   global <configdir>/watchdog-status.json (tmp + rename).

Exit codes: 0 ok (a removed stale lock is ok, reported as note),
1 warnings, 2 errors. Never touches src/ or web_ui/.
"""

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone

TAIL_BYTES = 512 * 1024
TS_RX = re.compile(r"\[(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2})(Z?)")
ERROR_RX = [re.compile(p, re.IGNORECASE) for p in (
    r"✕", r"status[=:]\s*[45]\d\d\b", r"\bfailed\b", r"\btraceback\b",
    r"rate[\s_\-]*limit|rate_limit_exceeded|\bquota\b|http\s+429\b",
    r"connection (refused|reset|timed out)|timed out|timeout",
)]
WARN_FREE_BYTES = 5 * 1024**3
ERR_FREE_BYTES = 1 * 1024**3

def line_ts(line):
    """Epoch seconds of a leading [timestamp], or None (Z = UTC, else local)."""
    m = TS_RX.search(line)
    if not m:
        return None
    try:
        dt = datetime.strptime(m.group(1), "%Y-%m-%d %H:%M:%S")
    except ValueError:
        return None
    if m.group(2):
        dt = dt.replace(tzinfo=timezone.utc)
    return dt.timestamp()


def honya_dir():
    # Unified recipe (src/config.rs, web_ui/components/fs.py):
    # SHOYA_CONFIG_DIR (HONYA_CONFIG_DIR fallback) -> absolute XDG/honya ->
    # HOME/.config/honya -> ./.config/honya. Leaf stays `honya` (runtime data).
    override = os.environ.get("SHOYA_CONFIG_DIR") or os.environ.get("HONYA_CONFIG_DIR")
    if override:
        return override
    xdg = os.environ.get("XDG_CONFIG_HOME")
    if xdg and os.path.isabs(xdg):
        return os.path.join(xdg, "honya")
    if os.name == "nt":
        appdata = os.environ.get("APPDATA")
        if appdata:
            return os.path.join(appdata, "honya")
    home = os.environ.get("HOME")
    if home:
        return os.path.join(home, ".config", "honya")
    return os.path.join(".config", "honya")


def utcnow_iso():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def atomic_write_json(path, obj):
    d = os.path.dirname(path) or "."
    os.makedirs(d, exist_ok=True)
    tmp = path + ".tmp.%d" % os.getpid()
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(obj, fh, indent=2, ensure_ascii=False)
        fh.write("\n")
        fh.flush()
        os.fsync(fh.fileno())
    os.replace(tmp, path)


def find_projects(shelf):
    """Project dirs: shelf root itself + one level below with PROJECT.md."""
    found = []
    cands = [shelf] + [os.path.join(shelf, n) for n in sorted(os.listdir(shelf))] \
        if os.path.isdir(shelf) else []
    for d in cands:
        if os.path.isdir(d) and os.path.isfile(os.path.join(d, "PROJECT.md")):
            found.append(d)
    return found


def pid_alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except (OSError, ValueError, TypeError):
        return False
    return True


def check_lock(proj, sweep):
    """(summary, notes, is_error). Removes stale locks unless --no-sweep."""
    path = os.path.join(proj, ".honya.lock")
    name = os.path.basename(proj.rstrip(os.sep)) or proj
    try:
        with open(path, encoding="utf-8") as fh:
            lock = json.load(fh)
    except FileNotFoundError:
        return {"name": name, "state": "idle"}, [], False
    except (OSError, ValueError) as e:
        return {"name": name, "state": "corrupt",
                "detail": str(e)[:120]}, ["corrupt lock in %s" % name], True
    try:
        pid = int(lock.get("pid"))
    except (TypeError, ValueError):
        return {"name": name, "state": "corrupt",
                "detail": "non-numeric pid"}, ["corrupt lock in %s" % name], True
    if pid_alive(pid):
        return {"name": name, "state": "running", "pid": pid,
                "mode": lock.get("mode", "?"),
                "started_at": lock.get("started_at", "")}, [], False
    notes = ["stale lock removed in %s (pid %d)" % (name, pid)]
    if sweep:
        try:
            os.remove(path)
        except OSError as e:
            return {"name": name, "state": "stale",
                    "detail": "remove failed: %s" % e}, [str(e)[:120]], True
    else:
        notes = ["stale lock kept (--no-sweep) in %s (pid %d)" % (name, pid)]
    return {"name": name, "state": "stale", "pid": pid,
            "mode": lock.get("mode", "?")}, notes, False


def scan_debug_log(log_path, minutes, error_threshold=20):
    cutoff = time.time() - minutes * 60
    try:
        size = os.path.getsize(log_path)
    except OSError:
        return {"state": "missing"}, ["debug.log not found"], False
    with open(log_path, "rb") as fh:
        fh.seek(max(0, size - TAIL_BYTES))
        lines = fh.read().decode("utf-8", "replace").splitlines()
    errors, quota = 0, 0
    for line in lines:
        ts = line_ts(line)
        if ts is not None and ts < cutoff:
            continue
        low = line.lower()
        if any(rx.search(line) for rx in ERROR_RX):
            errors += 1
        if "429" in low or "quota" in low or "rate_limit" in low \
                or "rate limit" in low or "daily limit" in low:
            quota += 1
    summary = {"state": "ok", "errors": errors, "quota_hits": quota,
               "window_minutes": minutes}
    notes, is_error = [], False
    if quota >= 3:
        summary["state"] = "quota-pressure"
        notes.append("%d quota/rate-limit hits in last %dm — "
                     "consider model_rotator check-and-rotate" % (quota, minutes))
        is_error = True
    elif errors >= error_threshold:
        summary["state"] = "noisy"
        notes.append("%d error lines in last %dm" % (errors, minutes))
    return summary, notes, is_error


def check_disk(paths):
    summary, notes, is_error, warn = {}, [], False, False
    for label, path in paths:
        try:
            du = shutil.disk_usage(path)
        except OSError as e:
            summary[label] = {"state": "unreadable", "detail": str(e)[:120]}
            notes.append("disk check failed for %s" % label)
            is_error = True
            continue
        summary[label] = {"state": "ok", "free_bytes": du.free,
                          "total_bytes": du.total}
        if du.free < ERR_FREE_BYTES:
            summary[label]["state"] = "critical"
            notes.append("disk critically low on %s (%d MiB free)"
                         % (label, du.free // 1024**2))
            is_error = True
        elif du.free < WARN_FREE_BYTES:
            summary[label]["state"] = "low"
            notes.append("disk low on %s (%d MiB free)"
                         % (label, du.free // 1024**2))
            warn = True
    return summary, notes, is_error, warn


def run_rotator_hook(ops_dir, minutes):
    script = os.path.join(ops_dir, "model_rotator.py")
    if not os.path.isfile(script):
        return {"state": "missing"}, ["model_rotator.py not found"], False
    try:
        r = subprocess.run(
            [sys.executable, script, "check-and-rotate",
             "--minutes", str(minutes)],
            capture_output=True, text=True, timeout=300)
    except Exception as e:  # noqa: BLE001 - best-effort hook
        return {"state": "failed", "detail": str(e)[:200]}, \
            ["rotator hook failed: %s" % str(e)[:120]], False
    tail = (r.stdout + r.stderr)[-800:]
    summary = {"state": "rotated" if "rotated ->" in r.stdout else "ok",
               "rc": r.returncode, "tail": tail}
    notes = []
    if r.returncode not in (0,):
        notes.append("rotator hook rc=%d" % r.returncode)
    return summary, notes, r.returncode not in (0,)


def main(argv=None):
    ap = argparse.ArgumentParser(description="shoya shelf watchdog (stdlib only)")
    ap.add_argument("--shelf", default=os.environ.get("SHOYA_SHELF", os.environ.get("HONYA_SHELF")) or os.getcwd())
    ap.add_argument("--shoya-dir", "--honya-dir", default=None)
    ap.add_argument("--minutes", type=int, default=180)
    ap.add_argument("--error-threshold", type=int, default=20)
    ap.add_argument("--no-sweep", action="store_true",
                    help="report stale locks without removing them")
    ap.add_argument("--with-rotator", action="store_true")
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args(argv)

    hdir = args.shoya_dir or honya_dir()
    checked_at = utcnow_iso()
    notes, errors = [], []

    try:
        projects = find_projects(args.shelf)
    except OSError as e:
        print("shelf unreadable: %s" % e)
        return 2

    lock_info, stale_notes = {}, []
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as ex:
        futs = {ex.submit(check_lock, p, not args.no_sweep): p for p in projects}
        for fut in concurrent.futures.as_completed(futs):
            summary, ns, is_err = fut.result()
            lock_info[summary["name"]] = summary
            stale_notes += ns
            if is_err:
                errors += ns
            else:
                notes += ns

    log_summary, log_notes, log_err = scan_debug_log(
        os.path.join(hdir, "debug.log"), args.minutes, args.error_threshold)
    (notes if not log_err else errors).extend(log_notes)

    disk_summary, disk_notes, disk_err, disk_warn = check_disk(
        [("shelf", args.shelf), ("config", hdir)])
    if disk_err:
        errors += disk_notes
    elif disk_warn:
        notes += disk_notes
    else:
        notes += disk_notes

    rot_summary = {"state": "skipped"}
    if args.with_rotator:
        ops_dir = os.path.dirname(os.path.abspath(__file__))
        rot_summary, rot_notes, rot_err = run_rotator_hook(ops_dir, args.minutes)
        (errors if rot_err else notes).extend(rot_notes)

    warn_flag = bool(notes) or log_summary.get("state") == "noisy" or disk_warn
    ok = not errors and not warn_flag

    # 5. atomic per-project + global status
    proj_state = "error" if errors else ("warn" if not ok else "ok")
    for proj in projects:
        name = os.path.basename(proj.rstrip(os.sep)) or proj
        payload = {
            "checked_at": checked_at,
            "state": proj_state,
            "lock": lock_info.get(name, {"state": "idle"}),
            "log": {"errors": log_summary.get("errors"),
                    "state": log_summary.get("state")},
            "ok": ok}
        atomic_write_json(os.path.join(proj, ".honya-watchdog.json"), payload)
        # Alias read by the WebUI shelf scan (web_ui/components/fs.py).
        atomic_write_json(os.path.join(proj, "watchdog-status.json"), payload)
    global_status = {"checked_at": checked_at, "shelf": args.shelf,
                     "projects": lock_info, "log": log_summary,
                     "disk": disk_summary, "rotator": rot_summary,
                     "notes": notes, "errors": errors, "ok": ok}
    atomic_write_json(os.path.join(hdir, "watchdog-status.json"), global_status)

    if args.json:
        print(json.dumps(global_status, indent=2))
    else:
        states = {}
        for s in lock_info.values():
            states[s["state"]] = states.get(s["state"], 0) + 1
        print("projects: %d %s | log: %s (%d errors, %d quota) | "
              "disk shelf: %s | rotator: %s" % (
                  len(projects), states or "none",
                  log_summary.get("state"), log_summary.get("errors", 0),
                  log_summary.get("quota_hits", 0),
                  disk_summary.get("shelf", {}).get("state"),
                  rot_summary.get("state")))
        for n in notes + errors:
            print("  - %s" % n)
    return 2 if errors else (1 if warn_flag else 0)


if __name__ == "__main__":
    sys.exit(main())
