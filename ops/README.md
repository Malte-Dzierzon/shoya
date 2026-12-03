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

`.honya.lock` format `{pid, mode, started_at}` is a forward-compatible
assumption: no `src/lockfile.rs` exists on `main` yet (Rust lane owns
it); unknown extra keys are ignored, corrupt locks are reported, never
deleted.

ModelSet roles (`translator`, `orchestrator`, `repair`, `reviewer`,
`refine`) mirror `src/model/models.rs`; `repair` is optional and falls
back to `reviewer` at call time, so the rotator only rewrites roles
listed in `--roles` and creates no `repair` slot unless asked.

## Usage

```sh
python3 ops/model_rotator.py status
python3 ops/model_rotator.py check-and-rotate --minutes 120
python3 ops/model_rotator.py rotate-next --dry-run
python3 ops/health_watchdog.py --with-rotator
```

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
