"""Headless-run launcher (Vertrag A) plus a tiny in-memory run queue.

Contract: `<bin> --headless --project <id> [--volume <nn>] [--chapter <ch>]`
— no other flags are ever invented here. The binary resolves like
`actions.find_import_binary` (`shoya` preferred, `honya` fallback).

Zero idle overhead: fire-and-forget `Popen` (no threads, no polling;
liveness stays in the lock/session files via `fs.run_state`). The child runs
with `cwd` = the shelf, inherits our environment, and logs everything to
`~/.config/honya/runner-<id>.log`; a process that dies within the first
seconds is reported with exit code + log tail instead of a fake "started".
The queue lives in `st.session_state` and is only consumed on button clicks.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import streamlit as st

_QUEUE_KEY = "run-queue"


def find_run_binary() -> str | None:
    """`shoya` first, `honya` fallback: env, PATH, then repo targets."""
    candidates = [os.environ.get("SHOYA_BIN"), os.environ.get("HONYA_BIN"),
                  shutil.which("shoya"), shutil.which("honya")]
    root = Path(__file__).resolve().parents[2]
    for name in ("shoya", "honya"):
        candidates.append(str(root / "target" / "release" / name))
        candidates.append(str(root / "target" / "debug" / name))
    for cand in candidates:
        if not cand:
            continue
        if shutil.which(cand) is not None:
            return cand
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def run_argv(project_id: str, volume: int | None = None,
             chapter: int | None = None) -> list[str]:
    """Exact Vertrag-A argv; `--volume`/`--chapter` only when given."""
    cmd = [find_run_binary() or "shoya", "--headless", "--project", str(project_id)]
    if volume is not None:
        cmd += ["--volume", str(int(volume))]
    if chapter is not None:
        cmd += ["--chapter", str(int(chapter))]
    return cmd


def run_command_text(project_id: str, volume: int | None = None,
                     chapter: int | None = None) -> str:
    """Copy-paste equivalent shown when no binary is found."""
    return " ".join(run_argv(project_id, volume, chapter))


def _log_tail(log_path: Path, n: int = 8) -> str:
    """Last `n` lines of a runner log (bounded read from the end)."""
    try:
        with open(log_path, "rb") as fh:
            fh.seek(0, os.SEEK_END)
            size, data = fh.tell(), b""
            while len(data.splitlines()) <= n and size > 0:
                step = min(4096, size)
                size -= step
                fh.seek(size)
                data = fh.read() + data
                if size == 0:
                    break
    except OSError:
        return ""
    lines = data.decode("utf-8", errors="replace").splitlines()
    return " / ".join(lines[-n:]) if n else ""


def start_run(project_id: str, proj_dir: Path, volume: int | None = None,
              chapter: int | None = None) -> tuple[bool, str]:
    """Launch a detached headless run; refuse while a run is live.

    `cwd` is the shelf (`proj_dir.parent`): the backend discovers projects
    one level under its working directory, so inheriting the Streamlit cwd
    would resolve `--project` against the wrong tree. The child inherits our
    environment (`PATH`/`HOME`/`XDG_CONFIG_HOME`/`OPENCODE_API_KEY` pass
    through) and appends all output to
    `~/.config/honya/runner-<project>.log`. A stale `.honya.lock` (dead pid)
    is cleared first; a process that exits within seconds is reported with
    its exit code and log tail instead of a fake "started".
    """
    from .fs import LOCK_NAME, honya_config_dir, pid_alive, read_lock_pid, run_state

    state = run_state(proj_dir)
    if state.get("running"):
        return False, f"run already live (pid {state.get('pid')}) — chapter queued instead"
    if find_run_binary() is None:
        return False, ("run binary not found — run manually:\n"
                       f"{run_command_text(project_id, volume, chapter)}")
    safe = "".join(c if c.isalnum() or c in "-_." else "_" for c in project_id) or "project"
    log_path = honya_config_dir() / f"runner-{safe}.log"
    try:
        log_path.parent.mkdir(parents=True, exist_ok=True)
    except OSError:
        pass
    argv = run_argv(project_id, volume, chapter)
    try:
        with open(log_path, "a", encoding="utf-8") as log_fh:
            log_fh.write(f"\n$ {' '.join(argv)}\n")
            log_fh.flush()
            proc = subprocess.Popen(
                argv,
                cwd=str(proj_dir.parent),
                stdout=log_fh, stderr=subprocess.STDOUT,
                start_new_session=True,
            )
    except OSError as exc:
        return False, f"start failed: {exc}"
    try:
        code = proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        return True, f"headless run started (pid {proc.pid}) — log: {log_path}"
    tail = _log_tail(log_path) or "(empty log)"
    if code == 0:
        return False, f"headless exited at once (nothing to do?) — {tail} — log: {log_path}"
    return False, f"headless failed fast (exit {code}) — {tail} — log: {log_path}"


def requeue_needs_review(proj_dir: Path, vol: dict) -> tuple[int, str]:
    """Requeue every translated `NeedsReview` chapter of one volume."""
    from .actions import requeue_chapter
    from .fs import bust_scan_cache

    vol_no = int(vol.get("number", 0) or 0)
    vol_dir = proj_dir / f"Vol_{vol_no:02}"
    done = 0
    for ch in vol.get("chapters") or []:
        if ch.get("status") == "NeedsReview" and ch.get("has_translated"):
            ok, _ = requeue_chapter(vol_dir, int(ch.get("number", 0) or 0))
            done += bool(ok)
    bust_scan_cache()
    if done:
        return done, f"{done} chapter(s) requeued"
    return 0, "nothing to requeue (no translated NeedsReview chapters)"


def queued_runs() -> list[dict]:
    """Pending chapter queue (session state only, survives reruns)."""
    queue = st.session_state.get(_QUEUE_KEY)
    if not isinstance(queue, list):
        queue = []
        st.session_state[_QUEUE_KEY] = queue
    return queue


def enqueue_run(project_id: str, proj_dir: Path, volume: int, chapter: int) -> int:
    """Append a chapter unless already queued; return queue length."""
    queue = queued_runs()
    entry = {"project_id": project_id, "dir": str(proj_dir),
             "volume": int(volume), "chapter": int(chapter)}
    if entry not in queue:
        queue.append(entry)
    return len(queue)


def pop_next_run(project_id: str) -> dict | None:
    """Pop the oldest queued entry for one project, if any."""
    queue = queued_runs()
    for idx, entry in enumerate(queue):
        if isinstance(entry, dict) and entry.get("project_id") == project_id:
            return queue.pop(idx)
    return None
