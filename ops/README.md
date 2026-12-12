# honya ops: model rotation + shelf watchdog (Python stdlib only)

Scope: top-level `ops/` (Python). `src/ops/` (Rust: doctor/update) is a
different module and stays untouched. No secrets are stored here or in
`free_models.json` — API keys live in `~/.config/honya/` and env vars.

## Files

- `model_rotator.py` — free-model pool + rotation (`status`,
  `check-and-rotate`, `rotate-next`, `reset-cooldowns`).
- `health_watchdog.py` — periodic shelf watchdog (locks, log, disk,
  optional rotator hook, per-project + global status JSON).
- `systemd/honya-worker.service` — template for `honya --headless`.
- `systemd/honya-watchdog.{service,timer}` — watchdog every ~2.5h.
- `free_models.json` — NOT in git; created per-machine under
  `~/.config/honya/` on first `model_rotator` run.

## Assumptions (user text for step 5 was truncated)

Check 1 of the watchdog is implemented as: remove stale `.honya.lock`
files whose PID is dead (`kill(pid,0)`), report a still-running run
otherwise. The canonical checks 2–5 (log scan, disk/shelf sanity,
rotator hook, atomic per-project + global status) were added on top.

`.honya.lock` format `{pid, mode, started_at}` is defined by
`src/lockfile.rs` (the Rust lane owns both sides); unknown extra keys are
ignored, corrupt locks are reported, never deleted.

ModelSet roles (`translator`, `orchestrator`, `repair`, `reviewer`,
`refine`) mirror `src/model/models.rs`; `repair` is optional and falls
back to `reviewer` at call time, so the rotator only rewrites roles
listed in `--roles` and creates no `repair` slot unless asked.

## Usage

```sh
python3 ops/model_rotator.py status
python3 ops/model_rotator.py check-and-rotate --minutes 120
python3 ops/model_rotator.py rotate-next --dry-run
python3 ops/model_rotator.py failover --status 429 --dry-run
python3 ops/health_watchdog.py --with-rotator
```

## Failover chain (no circumvention)

`failover --status <code> | --error-kind timeout|connect|network [--reason ..]`
marks the active pool entry down (1h cooldown) and switches roles to the
next healthy entry — other providers first, pool order otherwise. Only
429/5xx/timeout switch; anything else exits `2` (hold instead of switching),
an empty chain exits `3`. This only ever spends the user's *own* keys and
quotas across providers (research R1/R2): no extra accounts or keys for the
same free tier, no VPN/proxy rotation, no relay workers.

Supporting pieces, all inside `model_rotator.py` (stdlib only):
`classify_failure` (switch vs. hold), `with_retry` (exponential backoff +
jitter, also used by the OpenRouter probe), per-provider daily budgets via
pool meta `daily_budget: {"open-router": N}` (charged by `note_served`,
checked by `select_failover`; absent = unbounded), and `record_serving`,
which writes `failover_state.json` (`active`, `reason`, 20-item `history`)
plus one `◉ failover:` line to `debug.log`. The TUI run panel and the
WebUI monitor/settings tabs render that file read-only; they never steer
the picker.

Install the user units:

```sh
mkdir -p ~/.config/systemd/user
cp ops/systemd/honya-*.service ops/systemd/honya-watchdog.timer \
   ~/.config/systemd/user/
# adjust WorkingDirectory/ExecStart paths inside the copies first
systemctl --user daemon-reload
systemctl --user enable --now honya-watchdog.timer
systemctl --user enable --now honya-worker.service  # optional headless run
```
