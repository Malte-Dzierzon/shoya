# shoya ops: model rotation and shelf watchdog

This directory holds the Python-stdlib shelf tooling for `shoya`: a
free-model rotator that rewrites `config.json` model roles across
providers, and a periodic watchdog that checks project locks, the debug
log, and disk space. Both scripts use only the standard library. The
Rust ops module (`src/ops/`: `doctor`, `update`, `install-launcher`) is
separate and untouched by this tooling. No secrets are stored in this
directory or in `free_models.json`; API keys live in
`~/.config/honya/` and in environment variables.

## Contents

1. [Files](#files)
2. [Model rotation](#model-rotation)
   - [Pool and roles](#pool-and-roles)
   - [Subcommands](#subcommands)
   - [Probe](#probe)
   - [Failover](#failover)
3. [Shelf watchdog](#shelf-watchdog)
4. [systemd units](#systemd-units)
   - [Install the user units](#install-the-user-units)
5. [See also](#see-also)

## Quick links

[Files](#files) | [Model rotation](#model-rotation) | [Shelf watchdog](#shelf-watchdog) | [systemd units](#systemd-units)

## Files

- `model_rotator.py` — free-model pool + rotation (`status`,
  `check-and-rotate`, `rotate-next`, `reset-cooldowns`, `failover`).
- `health_watchdog.py` — periodic shelf watchdog (locks, log, disk,
  optional rotator hook, per-project + global status JSON).
- `systemd/honya-worker.service` — template for `shoya --headless`.
- `systemd/honya-watchdog.service` / `systemd/honya-watchdog.timer` —
  watchdog every ~2.5h (first run 15 min after boot, then
  `OnUnitActiveSec=2h30min`, 15 min randomized delay, `Persistent=true`).
- `free_models.json` — not in git. Created per machine under
  `~/.config/honya/` on the first `model_rotator` run.

Both scripts resolve the runtime directory with the same recipe as the
Rust binary (`src/config.rs`): `SHOYA_CONFIG_DIR` (deprecated
`HONYA_CONFIG_DIR` fallback) → absolute `XDG_CONFIG_HOME/honya` →
Windows `%APPDATA%/honya` → `HOME/.config/honya` → `./.config/honya`.
The leaf name stays `honya`; it is canonical runtime data, not a stale
binary name (AGENT.md §2.1). Provider names are canonicalised the same
way the Rust serde aliases work (`openrouter` and the removed `codex`
provider both read as `open-router`, `src/model/models.rs`).

## Model rotation

### Pool and roles

On first run the rotator seeds `free_models.json` from the distinct
entries of the `models` object in the current `config.json` — it never
invents models. Seeding covers every `ModelSet` role
(`src/model/models.rs`): `translator`, `orchestrator`, `reviewer`,
`refine`, and the optional `repair` and `curator` slots when they are
set.

The default `--roles` for a rotation are `translator`, `orchestrator`,
`reviewer`, `refine` plus `repair`/`curator` when those optional slots
are set in `config.json`. That mirrors the Rust fallback semantics:
absent `repair` falls back to `reviewer`, absent `curator` falls back
to `orchestrator` (`repair_model()` / `curator_or_orchestrator()`), so
the rotator does not create an optional slot out of nowhere. Passing
`--roles repair curator` explicitly does create them. Only the
`models` object changes in `config.json`; writes are atomic (tmp +
fsync + rename), and each role keeps its `effort` while
`provider_models` is refreshed for the new provider.

The active pool entry is the one matching the config's `translator`
model. On exhaustion the active entry gets a cooldown timestamp
(default 6h, pool-wide `default_cooldown_secs`, overridable with
`--cooldown`) and the next healthy entry becomes the new model for the
configured roles. Reloading a running `shoya --headless` happens only
with `--signal`: `systemctl --user restart shoya-worker.service` when
that unit exists (the legacy `honya-worker.service` name is still
recognised), otherwise `SIGTERM` to live headless PIDs found in shelf
`.honya.lock` files.

Lock files are JSON `{pid, mode, started_at}` as written by
`src/lockfile.rs`; unknown extra keys are ignored.

### Subcommands

```sh
python3 ops/model_rotator.py status [--json]
python3 ops/model_rotator.py check-and-rotate --minutes 120 [--probe] [--dry-run] [--signal]
python3 ops/model_rotator.py rotate-next [--dry-run] [--force] [--signal]
python3 ops/model_rotator.py reset-cooldowns
python3 ops/model_rotator.py failover --status 429 [--dry-run] [--signal]
```

`check-and-rotate` scans the tail of `~/.config/honya/debug.log` for
quota/rate-limit patterns inside `--minutes` (default 120) and rotates
once the hit count reaches `--threshold` (default 3). Rust `debug.log`
lines carry local timestamps with milliseconds; the rotator's own
failover lines carry UTC with a trailing `Z`. Both forms are parsed
against the window. Exit codes: `0` healthy or rotated, `3` no healthy
model left (all in cooldown).

### Probe

`--probe` (with `check-and-rotate` or `status`) sends a 1-token request
to the active model, OpenRouter only (`probe_active_model`); other
providers are inconclusive by design and fall back to the log scan.
The probe key follows the same chain as the Rust binary
(`resolve_api_key`, `src/config.rs`): `SHOYA_API_KEY`, then deprecated
`HONYA_API_KEY`, then `OPENROUTER_API_KEY`, then the saved `api_key`
in `config.json`. The OpenCodeGo key (`opencode.key` /
`opencode_api_key`) is a different provider's credential and is not
used for this probe.

### Failover

`failover --status <code> | --error-kind timeout|connect|network [--reason ..] [--body ..]`
marks the active pool entry down (1h cooldown, `--cooldown` to change)
and switches the configured roles to the next healthy entry — other
providers first, pool order otherwise. Only HTTP `429`, `500`, `502`,
`503`, `504`, `529`, or a `timeout`/`connect`/`network` error-kind
switch; with no status, exhaustion wording in `--body` also counts.
Anything else exits `2` (hold instead of switching); an empty chain
exits `3`. This only ever spends the user's own keys and quotas across
providers: no extra accounts or keys for the same free tier, no
VPN/proxy rotation, no relay workers.

Supporting pieces, all inside `model_rotator.py` (stdlib only):
`classify_failure` (switch vs. hold), `with_retry` (exponential backoff
+ jitter, also used by the OpenRouter probe), per-provider daily
budgets via pool meta `daily_budget: {"open-router": N}` (charged by
`note_served`, checked by `select_failover`; absent = unbounded), and
`record_serving`, which writes `failover_state.json` (`active`,
`reason`, 20-item `history`) plus one
`[<UTC timestamp>] failover: now serving …` line to `debug.log`. The
Rust TUI run panel (`src/llm/failover_state.rs`, read-only) and the
WebUI monitor/settings tabs render that file; they never steer the
picker.

This is distinct from the Rust binary's in-process failover
(`FailoverClient`, `src/llm/client/client_set.rs`): on a failover-class
error the running process tries the next extra lane and then the
configured `fallback_models` on the same endpoint, per call, without
rewriting `config.json`. Its log line starts with `◉ failover:`; the
rotator's `debug.log` line does not. The rotator is the persistent,
cross-provider counterpart: it rewrites the configured roles and
records cooldowns in the pool file.

## Shelf watchdog

`health_watchdog.py` runs every ~2.5h via
`ops/systemd/honya-watchdog.timer` and performs five checks:

1. **Process/lock check:** every shelf project (subdir with
   `PROJECT.md`, one level under the shelf root, plus the shelf root
   itself) carrying a `.honya.lock` whose PID is dead is a stale lock
   and is removed (unless `--no-sweep`); a live PID is reported as a
   running run. Corrupt locks are reported as errors and never
   deleted by the watchdog.
2. **debug.log scan:** error / rate-limit repetition inside
   `--minutes` (default 180). 3+ quota hits is a `quota-pressure`
   error; `--error-threshold` (default 20) error lines is `noisy`.
3. **Disk + shelf sanity:** free space on the shelf and config dirs
   (warn below 5 GiB, error below 1 GiB), readable project dirs.
4. **Optional model_rotator hook:** `--with-rotator` runs
   `ops/model_rotator.py check-and-rotate --minutes <minutes>` as a
   subprocess.
5. **Status:** atomic per-project `<proj>/.shoya-watchdog.json` plus
   the `watchdog-status.json` alias in the same directory that the
   WebUI shelf scan reads (`web_ui/components/fs.py`), and one global
   `<configdir>/watchdog-status.json` (tmp + rename). Each payload
   carries a top-level `state` (`ok` / `warn` / `error`).

Exit codes: `0` ok (a removed stale lock is ok, reported as a note),
`1` warnings, `2` errors.

```mermaid
flowchart TD
    timer["honya-watchdog.timer<br/>(boot+15m, then every 2h30m ±15m)"]
    watchdog["honya-watchdog.service<br/>health_watchdog.py --with-rotator"]
    locks["1 · lock check<br/>stale .honya.lock swept, live PID reported"]
    log["2 · debug.log scan<br/>quota-pressure / noisy thresholds"]
    disk["3 · disk + shelf sanity<br/>5 GiB warn · 1 GiB error"]
    hook{"4 · --with-rotator?"}
    rotator["model_rotator.py check-and-rotate<br/>rotate on quota hits"]
    status["5 · status JSON<br/>per-project .shoya-watchdog.json<br/>+ watchdog-status.json alias · global watchdog-status.json"]
    timer --> watchdog --> locks --> log --> disk --> hook
    hook -- yes --> rotator --> status
    hook -- no --> status
```

The watchdog scans `debug.log` only. `debug-bus.jsonl` and
`debug-snapshot.json` are the `sha debug` monitor transports
(`src/debug_bus.rs`, structured feed + snapshot) and `runner-*.log`
files are WebUI runner logs (`web_ui/components/runner.py`); neither
matches the wire-log format this scan parses, so neither is scanned
here.

```sh
python3 ops/health_watchdog.py --with-rotator
python3 ops/health_watchdog.py --shelf <dir> --minutes 180 --error-threshold 20 --json
python3 ops/health_watchdog.py --no-sweep   # report stale locks without removing them
```

## systemd units

The unit files keep their `honya-*` names; only the paths inside them
track the current install layout (binary in `~/.local/bin`, the
`install.sh` default prefix; scripts in the checkout). Renaming the
units is a separate owner decision — the rotator already accepts both
`shoya-worker.service` and `honya-worker.service`.

### Install the user units

Adjust `WorkingDirectory`, `ExecStart`, and the shelf
(`SHOYA_SHELF` environment or `--shelf`) inside the copies first —
the watchdog unit points at `%h/Projects/shoya/ops/health_watchdog.py`
and the worker unit at `%h/.local/bin/shoya --headless`, with the
shelf as working directory.

```sh
mkdir -p ~/.config/systemd/user
cp ops/systemd/honya-*.service ops/systemd/honya-watchdog.timer \
   ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now honya-watchdog.timer
systemctl --user enable --now honya-worker.service  # optional headless run
systemctl --user list-timers honya-watchdog.timer   # verify the schedule
```

## See also

- [Usage](../docs/usage.md) — the ops tooling in the context of the
  `sha` launcher and the WebUI.
- [AGENT.md](../AGENT.md) §3 — navigation map for `src/ops/`, the
  debug monitor, and the model/config subsystem.
