"""Headless-run / export / requeue actions.

Everything shells out to the `shoya` CLI (`honya` fallback; override via
`SHOYA_BIN`/`HONYA_BIN`) or edits the filesystem — no threads, no daemons.
When no binary is found, callers show the exact command for copy-paste
instead of failing silently.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
from pathlib import Path

from .fs import pid_alive, read_lock_pid

def _repo_root() -> Path:
    return Path(__file__).resolve().parents[2]


def _pick_binary(candidates: list[str | None]) -> str | None:
    """First candidate that resolves via PATH or is an executable file."""
    for cand in candidates:
        if not cand:
            continue
        if shutil.which(cand) is not None:
            return cand
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def find_cli_binary() -> str | None:
    """`shoya` first, `honya` fallback: env, PATH, then repo targets (mirrors runner)."""
    candidates = [os.environ.get("SHOYA_BIN"), os.environ.get("HONYA_BIN"),
                  shutil.which("shoya"), shutil.which("honya")]
    root = _repo_root()
    for name in ("shoya", "honya"):
        candidates.append(str(root / "target" / "release" / name))
        candidates.append(str(root / "target" / "debug" / name))
    return _pick_binary(candidates)


CLI_BIN = find_cli_binary() or "shoya"

# Flag shapes are centralized here so a CLI rename touches one place.
START_CMD = [CLI_BIN, "--headless", "--project"]
EXPORT_CMD = [CLI_BIN, "export", "--project"]
RESUME_HINT = f"{CLI_BIN} --headless --project"

#: Source extensions the Rust importer accepts (`--import <file>`).
IMPORT_EXTS = (".epub", ".pdf", ".docx", ".html", ".txt", ".md")


def find_import_binary() -> str | None:
    """Locate the CLI for `--import`: PATH first, then the repo targets.

    Contract: `<bin> --import <file> [--project <name>]`, exit 0 = project
    created, exit 1 = error on stderr. The repo binary is `shoya`; `honya`
    is accepted as a legacy fallback name.
    """
    candidates = [os.environ.get("SHOYA_BIN"), os.environ.get("HONYA_BIN"),
                  shutil.which("shoya"), shutil.which("honya")]
    root = _repo_root()
    for name in ("shoya", "honya"):
        candidates.append(str(root / "target" / "release" / name))
        candidates.append(str(root / "target" / "debug" / name))
    return _pick_binary(candidates)


def import_args(source: Path, project: str | None) -> list[str]:
    cmd = [find_import_binary() or "shoya", "--import", str(source)]
    if project and project.strip():
        cmd += ["--project", project.strip()]
    return cmd


def import_command_text(source: Path, project: str | None) -> str:
    """Copy-paste equivalent shown when no binary is found."""
    return " ".join(import_args(source, project))


def run_import(source: Path, project: str | None) -> tuple[bool, str]:
    """Run the Rust importer; exit 0 = project created, else stderr tail."""
    binary = find_import_binary()
    if binary is None:
        return False, ("CLI binary not found — run manually:\n"
                       f"{import_command_text(source, project)}")
    args = [binary, "--import", str(source)]
    if project and project.strip():
        args += ["--project", project.strip()]
    try:
        out = subprocess.run(args, capture_output=True, text=True, timeout=900)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return False, f"import failed: {exc}"
    if out.returncode != 0:
        tail = (out.stderr or out.stdout or "").strip().splitlines()[-5:]
        return False, "import failed: " + (" / ".join(tail) if tail else "exit 1")
    return True, f"import finished (exit 0): {source.name}"


def binary_available() -> bool:
    if shutil.which(CLI_BIN) is not None:
        return True
    return os.path.isfile(CLI_BIN) and os.access(CLI_BIN, os.X_OK)


def start_headless(proj_dir: Path) -> tuple[bool, str]:
    """Launch `<bin> --headless --project <dir>` detached; report or no-op."""
    if not binary_available():
        return False, f"CLI binary not found — run manually: {RESUME_HINT} {proj_dir}"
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


def export_volume(proj_dir: Path, volume: int | None, bilingual: bool) -> tuple[bool, str]:
    """Export one volume (or the whole project) via the CLI.

    The CLI renders every format (`ExportFormat::ALL`: Markdown · EPUB · DOCX)
    into `<project>/exports/`; Streamlit only triggers the run and reports it.
    """
    if not binary_available():
        return False, f"CLI binary not found — run manually: {' '.join(export_args(proj_dir, volume, bilingual))}"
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
    return True, "Export finished (Markdown · EPUB · DOCX)"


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
