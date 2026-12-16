#!/usr/bin/env python3
"""Automatic free-model rotation for shoya (stdlib only).

Pool file:  ~/.config/honya/free_models.json  (auto-seeded from the
distinct models of the current config.json ModelSet — never invented).
Log source: ~/.config/honya/debug.log (tail scan for quota/rate-limit
patterns, or an optional minimal --probe request against the active model).

On exhaustion the active entry gets a cooldown timestamp (default 6h),
the next healthy pool entry becomes the new model for the configured
roles. Default roles: translator, orchestrator, reviewer, refine plus
repair/curator when those optional ModelSet slots are set in
config.json (src/model/models.rs); an explicit --roles list may also
create an absent optional slot. Only the "models" object changes in
config.json (atomic tmp + fsync + rename).

Reload of a running `shoya --headless` happens ONLY with --signal:
`systemctl --user restart shoya-worker.service` when that unit exists
(the legacy `honya-worker.service` name is still recognised), else
SIGTERM to live headless PIDs found in shelf .honya.lock files
({pid, mode, started_at} — format owned by the Rust lane).

Subcommands: status | check-and-rotate | rotate-next | reset-cooldowns | failover.
"""

import argparse
import random
import json
import os
import re
import subprocess
import sys
import time
import urllib.request
import urllib.error
from datetime import datetime, timezone

ROLES = ("translator", "orchestrator", "repair", "reviewer", "refine", "curator")
REQUIRED_ROLES = ("translator", "orchestrator", "reviewer", "refine")
OPTIONAL_ROLES = ("repair", "curator")
DEFAULT_COOLDOWN_SECS = 6 * 3600
DEFAULT_MINUTES = 120
DEFAULT_LINES = 3000
TAIL_BYTES = 512 * 1024

def default_roles(cfg):
    """--roles default: required roles + optional slots set in config."""
    roles = list(REQUIRED_ROLES)
    models = cfg.get("models") or {}
    for role in OPTIONAL_ROLES:
        if isinstance(models, dict) and models.get(role):
            roles.append(role)
    return roles

# Case-insensitive exhaustion markers. Plain "429" is deliberately NOT
# matched (debug.log is full of port numbers); it only counts with
# HTTP/status context or alongside rate/quota wording.
EXHAUSTION_RES = [
    r"http\s+429\b",
    r"status[=:]\s*429\b",
    r"rate_limit_exceeded",
    r"rate[\s_\-]*limit",
    r"insufficient_quota",
    r"\bquota\b",
    r"daily[\s_\-]*limit",
    r"usage[\s_\-]*exceed|exceed[\s_\-]*.*usage",
    r"credits?\s+exhausted|out of credits|monthly budget",
]
EXHAUSTION_RX = [re.compile(p, re.IGNORECASE) for p in EXHAUSTION_RES]
TS_RX = re.compile(r"\[(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2})(Z?)")


def line_ts(line):
    """Epoch seconds of a leading [timestamp], or None.

    Rust debug.log lines carry local time with milliseconds
    (src/llm/debug_log.rs); this script's own failover lines carry UTC
    with a trailing Z. A trailing Z means UTC, anything else local.
    """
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


def shoya_dir():
    # Unified recipe, mirror of src/config.rs config_dir_from and
    # web_ui/components/fs.py shoya_config_dir: SHOYA_CONFIG_DIR (HONYA_CONFIG_DIR
    # fallback) -> absolute XDG_CONFIG_HOME/honya -> Windows APPDATA/honya ->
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


def canon_provider(provider):
    """Legacy wire names -> canonical (`openrouter`/`codex` -> `open-router`;
    both are serde aliases in src/model/models.rs)."""
    return "open-router" if provider in ("openrouter", "codex") else provider


def load_json(path, default):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return default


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


def now():
    return int(time.time())


def fmt_ts(ts):
    return datetime.fromtimestamp(ts, tz=timezone.utc).strftime("%Y-%m-%d %H:%M:%SZ")


# --- pool ---------------------------------------------------------------

def entry_id(e):
    return "%s:%s" % (e.get("provider", "?"), e.get("model", "?"))


def seed_pool_from_config(cfg):
    """Build the initial pool from the config's distinct ModelSet entries."""
    pool, seen = [], set()
    for role in ("translator", "orchestrator", "reviewer", "refine", "repair", "curator"):
        m = (cfg.get("models") or {}).get(role)
        if isinstance(m, str):  # legacy bare model-id shape (OpenRouter)
            m = {"provider": "open-router", "model": m}
        if not isinstance(m, dict) or not m.get("model"):
            continue
        key = (canon_provider(m.get("provider", "open-router")), m["model"])
        if key not in seen:
            seen.add(key)
            pool.append({"provider": key[0], "model": key[1],
                         "cooldown_until": 0, "last_error": ""})
    return pool


def load_pool(hdir, pool_path):
    pool_path = pool_path or os.path.join(hdir, "free_models.json")
    data = load_json(pool_path, None)
    if data is None:
        cfg = load_json(os.path.join(hdir, "config.json"), {})
        data = {"pool": seed_pool_from_config(cfg),
                "default_cooldown_secs": DEFAULT_COOLDOWN_SECS,
                "role_map": {}}
        if not data["pool"]:
            sys.exit("no models in config.json to seed pool from: %s" % pool_path)
        atomic_write_json(pool_path, data)
        print("seeded pool with %d model(s): %s" % (len(data["pool"]), pool_path))
    data.setdefault("pool", [])
    data.setdefault("role_map", {})
    data.setdefault("default_cooldown_secs", DEFAULT_COOLDOWN_SECS)
    return data, pool_path


def healthy(pool, ts=None):
    ts = now() if ts is None else ts
    return [e for e in pool if e.get("cooldown_until", 0) <= ts]


def active_entry(pool, cfg):
    """Pool entry matching the config's translator model (else index 0)."""
    cur = (cfg.get("models") or {}).get("translator") or {}
    if isinstance(cur, str):
        cur = {"model": cur}
    for e in pool:
        if (canon_provider(e.get("provider")) == canon_provider(cur.get("provider"))
                and e.get("model") == cur.get("model")
                and cur.get("model")):
            return e
    return pool[0] if pool else None


# --- log scan -----------------------------------------------------------

def tail_lines(path, max_bytes=TAIL_BYTES, max_lines=DEFAULT_LINES):
    try:
        size = os.path.getsize(path)
    except OSError:
        return []
    with open(path, "rb") as fh:
        fh.seek(max(0, size - max_bytes))
        raw = fh.read().decode("utf-8", "replace")
    lines = raw.splitlines()
    return lines[-max_lines:]


def scan_log_for_exhaustion(log_path, minutes, max_lines):
    """(hits, matched_lines): exhaustion-pattern hits inside the window."""
    cutoff = time.time() - minutes * 60
    hits, matched = 0, []
    for line in tail_lines(log_path, max_lines=max_lines):
        ts = line_ts(line)
        if ts is not None and ts < cutoff:
            continue
        for rx in EXHAUSTION_RX:
            if rx.search(line):
                hits += 1
                if len(matched) < 10:
                    matched.append(line.strip()[:220])
                break
    return hits, matched


# --- probe --------------------------------------------------------------

OPENROUTER_URL = "https://openrouter.ai/api/v1/chat/completions"


def probe_active_model(entry, cfg):
    """1-token request (OpenRouter only). True/False/None (None: keep)."""
    if canon_provider(entry.get("provider")) != "open-router":
        return None  # shortcut: unknown endpoint, refuse to guess
    # Mirror resolve_api_key (src/config.rs): SHOYA_API_KEY, then the
    # deprecated HONYA_API_KEY, then OPENROUTER_API_KEY, then the saved
    # config key. (opencode_api_key is the OpenCodeGo key — not usable here.)
    key = ""
    for var in ("SHOYA_API_KEY", "HONYA_API_KEY", "OPENROUTER_API_KEY"):
        key = (os.environ.get(var) or "").strip()
        if key:
            break
    if not key:
        saved = cfg.get("api_key") or cfg.get("openrouter_api_key") or ""
        key = saved.strip() if isinstance(saved, str) else ""
    if not key:
        return None
    body = json.dumps({"model": entry["model"],
                       "messages": [{"role": "user", "content": "ping"}],
                       "max_tokens": 1}).encode()
    req = urllib.request.Request(
        OPENROUTER_URL, data=body,
        headers={"Content-Type": "application/json",
                 "Authorization": "Bearer " + key,
                 "Referer": "https://github.com/Malte-Dzierzon/shoya",
                 "X-Title": "shoya model_rotator probe"})

    def send():
        with urllib.request.urlopen(req, timeout=25) as rsp:
            return rsp.status
    try:
        return 200 <= with_retry(send, attempts=3, base=1.0, cap=8.0) < 300
    except urllib.error.HTTPError as e:
        try:
            payload = e.read().decode("utf-8", "replace")[:500]
        except Exception:
            payload = ""
        if e.code in (429, 402, 403) and any(
                rx.search(payload) for rx in EXHAUSTION_RX) or e.code == 429:
            return False
        return None
    except Exception:
        return None


# --- rotation -----------------------------------------------------------

def apply_roles(cfg, entry, roles, role_map):
    """Set the given roles to entry; keep effort, refresh provider_models."""
    models = cfg.setdefault("models", {})
    changed = []
    for role in roles:
        target = None
        if role_map.get(role):
            want = role_map[role]
            if isinstance(want, str):
                p, _, m = want.partition(":")
                target = {"provider": p or entry["provider"],
                          "model": m or want}
            else:
                target = want
        else:
            target = entry
        cur = models.get(role)
        if isinstance(cur, str):
            cur = {"provider": "open-router", "model": cur}
        cur = dict(cur) if isinstance(cur, dict) else {}
        provider = canon_provider(target.get("provider"))
        if (canon_provider(cur.get("provider")), cur.get("model")) == (
                provider, target.get("model")):
            continue
        cur["provider"] = provider
        cur["model"] = target["model"]
        pm = cur.get("provider_models")
        if isinstance(pm, dict):
            cur["provider_models"] = {canon_provider(k): v for k, v in pm.items()}
            cur["provider_models"][provider] = target["model"]
        models[role] = cur
        changed.append(role)
    return changed


def rotate(pool_data, active, cooldown_secs, reason):
    ts = now()
    active["cooldown_until"] = ts + cooldown_secs
    active["last_error"] = reason[:200]
    nxt = healthy(pool_data["pool"], ts)
    nxt = [e for e in nxt if e is not active]
    if not nxt:
        return None
    # round-robin: first healthy entry after the exhausted one
    try:
        pos = pool_data["pool"].index(active)
        ordered = pool_data["pool"][pos + 1:] + pool_data["pool"][:pos]
        for e in ordered:
            if e in nxt:
                return e
    except ValueError:
        pass
    return nxt[0]


# --- failover -----------------------------------------------------------
# Cross-provider chain (research R2): only across the user's own keys and
# quotas. 429/5xx/timeout switch entries; anything else holds. No circumvention.
FAILOVER_STATE_NAME = "failover_state.json"
FAILOVER_HISTORY_CAP = 20
FAILOVER_STATUSES = frozenset((429, 500, 502, 503, 504, 529))


def classify_failure(status=None, body="", error_kind=""):
    """True when the failure should fail over, not hold."""
    if str(error_kind or "").lower() in ("timeout", "connect", "network"):
        return True
    try:
        code = int(status) if status is not None else 0
    except (TypeError, ValueError):
        code = 0
    if code:
        return code in FAILOVER_STATUSES
    return any(rx.search(body or "") for rx in EXHAUSTION_RX)


def backoff_with_jitter(attempt, base=1.0, cap=60.0):
    grown = base * (2.0 ** (max(1, int(attempt)) - 1))
    return min(cap, grown * (0.5 + random.random()))


def with_retry(op, attempts=3, base=1.0, cap=60.0, retryable=None,
               sleep=time.sleep):
    if retryable is None:
        def retryable(err):
            if isinstance(err, urllib.error.HTTPError):
                return err.code in FAILOVER_STATUSES and err.code != 429
            return isinstance(err, (TimeoutError, ConnectionError,
                                    urllib.error.URLError))
    budget = max(1, int(attempts))
    for attempt in range(1, budget + 1):
        try:
            return op()
        except Exception as err:
            if not retryable(err) or attempt >= budget:
                raise
            sleep(backoff_with_jitter(attempt, base, cap))


def today_key(ts=None):
    return datetime.fromtimestamp(now() if ts is None else ts,
                                  tz=timezone.utc).strftime("%Y-%m-%d")


def quota_remaining(pool_data, provider, ts=None):
    try:
        budget = int((pool_data.get("daily_budget") or {}).get(provider or ""))
    except (TypeError, ValueError):
        return None
    used = ((pool_data.get("quota_use") or {}).get(today_key(ts)) or {}
            ).get(provider or "", 0)
    try:
        return max(0, budget - int(used))
    except (TypeError, ValueError):
        return max(0, budget)


def note_served(pool_data, provider, ts=None):
    """Charge one served failover to the provider's daily budget (flap guard)."""
    if quota_remaining(pool_data, provider, ts) is None:
        return
    day = today_key(ts)
    use = pool_data.setdefault("quota_use", {}).setdefault(day, {})
    try:
        use[provider] = int(use.get(provider, 0)) + 1
    except (TypeError, ValueError):
        use[provider] = 1
    for old in sorted(pool_data["quota_use"])[:-7]:
        del pool_data["quota_use"][old]


def select_failover(pool_data, active, ts=None):
    """Next healthy, in-budget entry; other providers first, pool order kept."""
    pool = pool_data.get("pool") or []
    ts = now() if ts is None else ts
    if active is None:
        ordered = list(pool)
    else:
        try:
            pos = pool.index(active)
            ordered = pool[pos + 1:] + pool[:pos]
        except ValueError:
            ordered = list(pool)
    have = (active or {}).get("provider")

    def usable(entry):
        left = quota_remaining(pool_data, entry.get("provider", ""), ts)
        return (entry is not active and entry.get("cooldown_until", 0) <= ts
                and (left is None or left > 0))
    cands = [entry for entry in ordered if usable(entry)]
    for entry in cands:
        if entry.get("provider") != have:
            return entry
    return cands[0] if cands else None


def record_serving(hdir, entry, reason=""):
    """Write failover_state.json (the TUI/WebUI readout) + one debug.log line."""
    ts, stamp = now(), fmt_ts(now())
    item = {"ts": ts, "at": stamp, "provider": entry.get("provider", "?"),
            "model": entry.get("model", "?"), "reason": (reason or "")[:200]}
    state = load_json(os.path.join(hdir, FAILOVER_STATE_NAME), {})
    if not isinstance(state, dict):
        state = {}
    history = state.get("history")
    if not isinstance(history, list):
        history = []
    history.append(item)
    state.update({"active": {"provider": item["provider"],
                             "model": item["model"]},
                  "updated": stamp, "reason": item["reason"],
                  "history": history[-FAILOVER_HISTORY_CAP:]})
    atomic_write_json(os.path.join(hdir, FAILOVER_STATE_NAME), state)
    try:
        with open(os.path.join(hdir, "debug.log"), "a", encoding="utf-8") as fh:
            fh.write("[%s] failover: now serving %s (%s)\n"
                     % (stamp, entry_id(entry), item["reason"][:120]))
    except OSError:
        pass
    return state


def cmd_failover(args, pool_data, pool_path, cfg_path, cfg, hdir):
    active = active_entry(pool_data["pool"], cfg)
    if active is None:
        sys.exit("empty model pool")
    status = args.status or 0
    if not classify_failure(status or None, args.body, args.error_kind):
        print("hold: not a failover trigger (need 429/5xx/timeout); no rotation")
        return 2
    label = args.reason or (("http %d" % status) if status else
                            str(args.error_kind or "provider failure"))
    cooldown = args.cooldown or 3600
    nxt = select_failover(pool_data, active)
    active["cooldown_until"] = now() + cooldown
    active["last_error"] = label[:200]
    if nxt is None:
        print("no healthy failover target left; %s cooling down"
              % entry_id(active))
        if not args.dry_run:
            atomic_write_json(pool_path, pool_data)
        return 3
    if args.dry_run:
        print("dry-run: would fail over %s -> %s"
              % (entry_id(active), entry_id(nxt)))
        return 0
    changed = apply_roles(cfg, nxt, args.roles, pool_data["role_map"])
    note_served(pool_data, nxt.get("provider", ""))
    atomic_write_json(pool_path, pool_data)
    atomic_write_json(cfg_path, cfg)
    record_serving(hdir, nxt, label)
    print("failover %s -> %s (roles: %s)"
          % (entry_id(active), entry_id(nxt), ",".join(changed) or "none"))
    if args.signal:
        send_reload_signal(args.shelf)
    else:
        print("hint: restart shoya --headless (or re-run with --signal)")
    return 0


def live_headless_pids(shelf):
    """PIDs from shelf .honya.lock files with mode=headless and a live PID."""
    pids = []
    if not shelf or not os.path.isdir(shelf):
        return pids
    for name in sorted(os.listdir(shelf)):
        proj = os.path.join(shelf, name)
        if not (os.path.isdir(proj)
                and os.path.isfile(os.path.join(proj, "PROJECT.md"))):
            continue
        try:
            with open(os.path.join(proj, ".honya.lock"), encoding="utf-8") as fh:
                lock = json.load(fh)
        except (OSError, ValueError):
            continue
        if lock.get("mode") != "headless":
            continue
        try:
            os.kill(int(lock["pid"]), 0)
        except (OSError, ValueError, TypeError, KeyError):
            continue
        pids.append((name, int(lock["pid"])))
    return pids


def send_reload_signal(shelf):
    """Restart the worker unit if present, else SIGTERM live headless PIDs."""
    unit = None
    for name in ("shoya-worker.service", "honya-worker.service"):
        r = subprocess.run(["systemctl", "--user", "list-units", name,
                            "--no-legend"], capture_output=True, text=True)
        if r.returncode == 0 and name in r.stdout:
            unit = name
            break
    if unit:
        r = subprocess.run(["systemctl", "--user", "restart", unit])
        print("reload: systemctl restart %s (rc=%d)" % (unit, r.returncode))
        return r.returncode == 0
    pids = live_headless_pids(shelf)
    if not pids:
        print("reload: no live headless run found, nothing signalled")
        return True
    ok = True
    import signal
    for name, pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
            print("reload: SIGTERM -> %s (pid %d)" % (name, pid))
        except OSError as e:
            print("reload: failed pid %d: %s" % (pid, e))
            ok = False
    return ok


# --- commands -----------------------------------------------------------

def cmd_status(args, pool_data, cfg):
    ts = now()
    active = active_entry(pool_data["pool"], cfg)
    rows = []
    for e in pool_data["pool"]:
        left = e.get("cooldown_until", 0) - ts
        rows.append({"id": entry_id(e),
                     "active": e is active,
                     "healthy": left <= 0,
                     "cooldown_left": max(0, left),
                     "cooldown_until": e.get("cooldown_until", 0),
                     "last_error": e.get("last_error", "")})
    if args.json:
        print(json.dumps({"active": entry_id(active) if active else None,
                           "pool": rows}, indent=2))
    else:
        for r in rows:
            flag = " *" if r["active"] else "  "
            state = "healthy" if r["healthy"] else \
                "cooldown %dh%dm" % (r["cooldown_left"] // 3600,
                                     r["cooldown_left"] % 3600 // 60)
            print("%s%-45s %s" % (flag, r["id"], state))
            if r["last_error"]:
                print("    last error: %s" % r["last_error"])
    return 0


def cmd_check_and_rotate(args, pool_data, pool_path, cfg_path, cfg, hdir):
    active = active_entry(pool_data["pool"], cfg)
    if active is None:
        sys.exit("empty model pool")
    exhausted, reason = False, ""
    if args.probe:
        if not EXHAUSTION_RX:
            pass
        res = probe_active_model(active, cfg)
        if res is False:
            exhausted, reason = True, "probe: quota/429 on %s" % entry_id(active)
        elif res is None:
            print("probe inconclusive for %s, falling back to log scan"
                  % entry_id(active))
    if not exhausted:
        hits, matched = scan_log_for_exhaustion(
            args.log or os.path.join(hdir, "debug.log"),
            args.minutes, args.lines)
        if hits >= args.threshold:
            exhausted = True
            reason = "%d exhaustion-pattern hits in last %dm" % (hits, args.minutes)
            for m in matched[:5]:
                print("  | %s" % m)
        else:
            print("healthy: %s (%d hit(s) < threshold %d)"
                  % (entry_id(active), hits, args.threshold))
            return 0
    print("exhausted: %s — %s" % (entry_id(active), reason))
    cooldown = args.cooldown or pool_data["default_cooldown_secs"]
    nxt = rotate(pool_data, active, cooldown, reason)
    if nxt is None:
        print("no healthy model left; all in cooldown")
        if not args.dry_run:
            atomic_write_json(pool_path, pool_data)
        return 3
    if args.dry_run:
        print("dry-run: would rotate %s -> %s (roles: %s, cooldown %dh)"
              % (entry_id(active), entry_id(nxt), ",".join(args.roles),
                 cooldown // 3600))
        return 0
    changed = apply_roles(cfg, nxt, args.roles, pool_data["role_map"])
    atomic_write_json(pool_path, pool_data)
    atomic_write_json(cfg_path, cfg)
    print("rotated -> %s (roles: %s, cooldown %dh)"
          % (entry_id(nxt), ",".join(changed) or "none (already set)",
             cooldown // 3600))
    if args.signal:
        send_reload_signal(args.shelf)
    else:
        print("hint: restart shoya --headless (or re-run with --signal)")
    return 0


def cmd_rotate_next(args, pool_data, pool_path, cfg_path, cfg):
    active = active_entry(pool_data["pool"], cfg)
    if active is None:
        sys.exit("empty model pool")
    nxt = rotate(pool_data, active, 0, "manual rotate-next")
    if nxt is None:
        if not args.force:
            sys.exit("no other model in pool")
        nxt = pool_data["pool"][0]
    active["cooldown_until"] = 0  # manual hop is not an exhaustion
    if args.dry_run:
        print("dry-run: would rotate %s -> %s (roles: %s)"
              % (entry_id(active), entry_id(nxt), ",".join(args.roles)))
        return 0
    changed = apply_roles(cfg, nxt, args.roles, pool_data["role_map"])
    atomic_write_json(pool_path, pool_data)
    atomic_write_json(cfg_path, cfg)
    print("rotated -> %s (roles: %s)" % (entry_id(nxt), ",".join(changed) or "none"))
    if args.signal:
        send_reload_signal(args.shelf)
    return 0


def cmd_reset(args, pool_data, pool_path):
    for e in pool_data["pool"]:
        e["cooldown_until"] = 0
        e["last_error"] = ""
    atomic_write_json(pool_path, pool_data)
    print("cooldowns cleared (%d model(s))" % len(pool_data["pool"]))
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="shoya free-model rotation (stdlib only)")
    ap.add_argument("--shoya-dir", "--honya-dir", default=None)
    ap.add_argument("--pool", default=None)
    ap.add_argument("--config", default=None)
    ap.add_argument("--log", default=None)
    ap.add_argument("--minutes", type=int, default=DEFAULT_MINUTES)
    ap.add_argument("--lines", type=int, default=DEFAULT_LINES)
    ap.add_argument("--threshold", type=int, default=3)
    ap.add_argument("--cooldown", type=int, default=0,
                    help="cooldown seconds (default: pool default, 6h)")
    ap.add_argument("--roles", nargs="+", default=None,
                    help="roles to rewrite (default: required roles plus "
                         "repair/curator when set in config; see default_roles)")
    ap.add_argument("--signal", action="store_true")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--probe", action="store_true")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--status", type=int, default=0, help="failed HTTP status")
    ap.add_argument("--error-kind", default="", help="timeout/connect/network")
    ap.add_argument("--reason", default="")
    ap.add_argument("--body", default="", help="failure body for classification")
    ap.add_argument("command", nargs="?",
                    choices=["status", "check-and-rotate", "rotate-next",
                             "reset-cooldowns", "failover"],
                    default="status")
    args = ap.parse_args(argv)
    for r in (args.roles or []):
        if r not in ROLES:
            ap.error("unknown role %r (choose from %s)" % (r, ",".join(ROLES)))

    hdir = args.shoya_dir or shoya_dir()
    pool_data, pool_path = load_pool(hdir, args.pool)
    cfg_path = args.config or os.path.join(hdir, "config.json")
    cfg = load_json(cfg_path, {})
    if args.roles is None:
        args.roles = default_roles(cfg)

    if args.command == "status":
        return cmd_status(args, pool_data, cfg)
    if args.command == "check-and-rotate":
        return cmd_check_and_rotate(args, pool_data, pool_path, cfg_path, cfg, hdir)
    if args.command == "rotate-next":
        return cmd_rotate_next(args, pool_data, pool_path, cfg_path, cfg)
    if args.command == "reset-cooldowns":
        return cmd_reset(args, pool_data, pool_path)
    if args.command == "failover":
        return cmd_failover(args, pool_data, pool_path, cfg_path, cfg, hdir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
