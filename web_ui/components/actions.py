"""Headless-run / export / requeue actions.

Everything shells out to the `honya` CLI (override via `HONYA_BIN`) or edits
the filesystem — no threads, no daemons. When the binary is missing, callers
show the exact command for copy-paste instead of failing silently.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
from pathlib import Path

from .fs import pid_alive, read_lock_pid

HONYA_BIN = os.environ.get("HONYA_BIN") or shutil.which("honya") or "honya"

# Flag shapes are centralized here so a CLI rename touches one place.
START_CMD = [HONYA_BIN, "--headless", "--project"]
EXPORT_CMD = [HONYA_BIN, "export", "--project"]
RESUME_HINT = "honya --headless --project"


def binary_available() -> bool:
    return shutil.which(HONYA_BIN) is not None


def start_headless(proj_dir: Path) -> tuple[bool, str]:
    """Launch `honya --headless --project <dir>` detached; report or no-op."""
    if not binary_available():
        return False, f"honya binary not found — run manually: {RESUME_HINT} {proj_dir}"
    try:
        proc = subprocess.Popen(
            START_CMD + [str(proj_dir)],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        return True, f"headless run started (pid {proc.pid})"
    except OSError as exc:
        return False, f"start failed: {exc}"


def stop_run(proj_dir: Path) -> tuple[bool, str]:
    """SIGTERM the PID recorded in `.honya.lock`; stale locks are cleared."""
    from .fs import session_checkpoint  # local: keeps import graph shallow

    pid = read_lock_pid(proj_dir)
    if pid_alive(pid):
        try:
            os.kill(pid, signal.SIGTERM)
            return True, f"SIGTERM sent to pid {pid}"
        except OSError as exc:
            return False, f"stop failed: {exc}"
    cp = session_checkpoint(proj_dir) or {}
    cp_pid = int(cp.get("pid", 0) or 0)
    if pid_alive(cp_pid):
        try:
            os.kill(cp_pid, signal.SIGTERM)
            return True, f"SIGTERM sent to pid {cp_pid} (via session)"
        except OSError as exc:
            return False, f"stop failed: {exc}"
    return False, "no live run for this project"


def export_epub(proj_dir: Path, volume: int | None, bilingual: bool) -> tuple[bool, str]:
    """Export one volume (or the whole project) to EPUB via the CLI."""
    if not binary_available():
        return False, f"honya binary not found — run manually: {' '.join(export_args(proj_dir, volume, bilingual))}"
    try:
        out = subprocess.run(
            export_args(proj_dir, volume, bilingual),
            capture_output=True, text=True, timeout=600,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        return False, f"export failed: {exc}"
    if out.returncode != 0:
        tail = (out.stderr or out.stdout or "").strip().splitlines()[-5:]
        return False, "export failed: " + " / ".join(tail)
    return True, "EPUB export finished"


def export_args(proj_dir: Path, volume: int | None, bilingual: bool) -> list[str]:
    cmd = EXPORT_CMD + [str(proj_dir)]
    if volume:
        cmd += ["--volume", str(volume)]
    if bilingual:
        cmd += ["--bilingual"]
    return cmd


def requeue_chapter(vol_dir: Path, number: int) -> tuple[bool, str]:
    """Move `translated/ch_NNN.md` aside (`.bak`) so the next run redo it.

    Rename — not delete — so flagged work is recoverable; the pipeline skips
    committed chunks, so without this the chapter would never retranslate.
    """
    src = vol_dir / "translated" / f"ch_{number:03}.md"
    if not src.is_file():
        return False, f"ch_{number:03}.md has no translated output to requeue"
    dst = src.with_suffix(".md.bak")
    try:
        os.replace(src, dst)
    except OSError as exc:
        return False, f"requeue failed: {exc}"
    from .fs import bust_scan_cache

    bust_scan_cache()
    return True, f"ch_{number:03}.md requeued (backup at {dst.name})"
