"""Filesystem coupling layer for the honya Streamlit UI.

The Rust core stays Python-free: everything here talks to it only via the
filesystem (PROJECT.md, Vol_NN/, ~/.config/honya/*) and the `honya` CLI.

Resource rules (do not weaken):
- No threads, no polling here. All reads go through `@st.cache_data` with the
  file/dir mtime as cache key, so idle dashboard renders cost ~0 CPU/RAM.
- Writes are atomic: temp file in the same directory -> flush -> os.fsync ->
  os.replace (same semantics as the Rust `atomic_write`).
- `<!-- honya:data ... honya:data -->` trailers are machine-owned and must be
  preserved byte-exactly when a view edits a Markdown body.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import tempfile
from datetime import datetime, timezone
from pathlib import Path

import streamlit as st

REVIEW_MARKERS = ("<!-- honya:review-needed -->", "[REVIEW NEEDED]")
CHUNK_RE = re.compile(r"<!--\s*honya:chunk\s+(\d+)\s*-->")
TOTAL_RE = re.compile(r"<!--\s*honya:chunks-total\s+(\d+)\s*-->")
DATA_OPEN = "<!-- honya:data"
DATA_CLOSE = "honya:data -->"
LOCK_NAME = ".honya.lock"
HEARTBEAT_STALE_SECS = 90
COVER_EXTS = (".png", ".jpg", ".jpeg", ".webp")
DEBUG_TAIL_LINES = 12

# ---------------------------------------------------------------- paths ---


def honya_config_dir() -> Path:
    """Mirror of `crate::config::config_dir` (Linux/macOS/Windows + override)."""
    override = os.environ.get("HONYA_CONFIG_DIR")
    if override:
        return Path(override)
    home = Path.home()
    xdg = os.environ.get("XDG_CONFIG_HOME")
    if xdg:
        return Path(xdg) / "honya"
    return home / ".config" / "honya"


def session_dir() -> Path:
    """Per-project run checkpoints (`HONYA_SESSION_DIR` wins, like the core)."""
    override = os.environ.get("HONYA_SESSION_DIR") or os.environ.get("HONYA_SESSION_FILE")
    if override:
        p = Path(override)
        return p if p.suffix != ".json" else (p.parent or Path("."))
    return honya_config_dir() / "sessions"


def config_paths() -> tuple[Path, Path, Path]:
    """`(config.json, free_models.json, debug.log)` under the honya config dir."""
    base = honya_config_dir()
    return base / "config.json", base / "free_models.json", base / "debug.log"


def resolve_shelf(explicit: str = "") -> Path:
    """Shelf root: explicit picker value, else HONYA_SHELF, else the cwd."""
    if explicit.strip():
        return Path(explicit.strip()).expanduser()
    env = os.environ.get("HONYA_SHELF")
    if env:
        return Path(env).expanduser()
    return Path.cwd()


def mtime(path: Path) -> float:
    try:
        return path.stat().st_mtime
    except OSError:
        return 0.0


def dir_sig(root: Path, cap: int = 4000) -> str:
    """Cheap change signature for a project/shelf tree (names + mtimes)."""
    h = hashlib.sha256()
    try:
        entries = sorted(root.rglob("*"))[:cap]
    except OSError:
        return "missing"
    for p in entries:
        try:
            st_ = p.stat()
        except OSError:
            continue
        h.update(p.name.encode())
        h.update(str(int(st_.st_mtime)).encode())
        h.update(str(st_.st_size).encode())
    return h.hexdigest()[:32]


# ------------------------------------------------------------- cached IO ---


@st.cache_data(show_spinner=False)
def read_text_cached(path_str: str, _mtime: float) -> str:
    try:
        return Path(path_str).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


@st.cache_data(show_spinner=False)
def read_json_cached(path_str: str, _mtime: float):
    try:
        return json.loads(Path(path_str).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


@st.cache_data(show_spinner=False)
def scan_shelf_cached(shelf_str: str, _sig: str) -> list[dict]:
    """Full shelf scan; `_sig` (see `dir_sig`) is the only invalidation key."""
    return scan_shelf(Path(shelf_str))


def read_text(path: Path) -> str:
    return read_text_cached(str(path), mtime(path))


def read_json(path: Path):
    return read_json_cached(str(path), mtime(path))


# --------------------------------------------------------------- scanning ---


def _is_image_only(raw: str) -> bool:
    """Approximation of `cleanse::is_image_only`: images, almost no prose."""
    text = raw.strip()
    if not text:
        return False
    no_images = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", text)
    no_images = re.sub(r"<img\b[^>]*>", "", no_images)
    return len(no_images.strip()) < 50


def chapter_status(vol_dir: Path, number: int) -> dict:
    raw = read_text(vol_dir / "raw" / f"ch_{number:03}.md")
    if not raw.strip():
        return {"status": "Skipped", "kind": "empty", "total": 0, "committed": 0,
                "has_translated": False}
    if _is_image_only(raw):
        return {"status": "Skipped", "kind": "image-only", "total": 0, "committed": 0,
                "has_translated": False}
    title = ""
    for line in raw.splitlines():
        s = line.strip()
        if s.startswith("#"):
            title = s.lstrip("#").strip()
            break
    translated = read_text(vol_dir / "translated" / f"ch_{number:03}.md")
    if not translated.strip():
        return {"status": "Pending", "kind": "prose", "title": title, "total": 0, "committed": 0}
    total_m = TOTAL_RE.search(translated)
    committed = sorted({int(m.group(1)) for m in CHUNK_RE.finditer(translated)})
    if total_m:
        total = int(total_m.group(1))
        if not all(i in committed for i in range(total)):
            status = "Pending" if not committed else "Partial"
            return {"status": status, "kind": "prose", "title": title,
                    "total": total, "committed": len(committed)}
    if any(m in translated for m in REVIEW_MARKERS):
        return {"status": "NeedsReview", "kind": "prose", "title": title,
                "total": len(committed), "committed": len(committed)}
    return {"status": "Done", "kind": "prose", "title": title,
            "total": len(committed), "committed": len(committed)}


def scan_volume(vol_dir: Path) -> dict:
    raw_dir = vol_dir / "raw"
    numbers: list[int] = []
    try:
        for entry in raw_dir.iterdir():
            m = re.fullmatch(r"ch_(\d+)\.md", entry.name)
            if entry.is_file() and m:
                numbers.append(int(m.group(1)))
    except OSError:
        pass
    chapters = []
    for n in sorted(set(numbers)):
        info = chapter_status(vol_dir, n)
        info["number"] = n
        # `chapter_status` predates this flag; derive it from the cached
        # translated file so the monitor never KeyErrors on old caches.
        info.setdefault("has_translated", bool(
            read_text(vol_dir / "translated" / f"ch_{n:03}.md").strip()))
        if not info.get("title"):
            info["title"] = f"Chapter {n:03}"
        # Review-reason sidecar keeps the zero-padded width of the core
        # (`review-reasons-{ch:02}.json`).
        reasons = read_json(vol_dir / f"review-reasons-{n:02}.json") or {}
        info["reasons"] = reasons if isinstance(reasons, dict) else {}
        chapters.append(info)
    prose = [c for c in chapters if c["kind"] == "prose"]
    done = sum(1 for c in prose if c["status"] in ("Done", "NeedsReview"))
    need_review = sum(1 for c in prose if c["status"] == "NeedsReview")
    return {"number": _vol_number(vol_dir), "name": vol_dir.name,
            "chapters": chapters, "done": done, "total": len(prose),
            "needs_review": need_review}


def _vol_number(vol_dir: Path) -> int:
    m = re.fullmatch(r"Vol_(\d+)", vol_dir.name)
    return int(m.group(1)) if m else 0


def _project_title(proj_dir: Path) -> str:
    text = read_text(proj_dir / "PROJECT.md")
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("#"):
            return s.lstrip("#").strip() or proj_dir.name
    return proj_dir.name


def _project_lang(proj_dir: Path) -> str:
    """Target language from the PROJECT.md honya:data block (default Thai)."""
    _, data = split_data_block(read_text(proj_dir / "PROJECT.md"))
    if data:
        try:
            payload = json.loads(data)
        except ValueError:
            payload = {}
        for key in ("target_language", "targetLanguage", "language"):
            if isinstance(payload, dict) and payload.get(key):
                return str(payload[key])
    return "Thai"


def _watchdog_status(proj_dir: Path):
    candidates = [proj_dir / "watchdog-status.json"]
    try:
        candidates += sorted(proj_dir.glob("Vol_*/watchdog-status.json"))
    except OSError:
        pass
    best, best_mtime = None, -1.0
    for c in candidates:
        mt = mtime(c)
        if mt > best_mtime and mt > 0:
            best, best_mtime = read_json(c), mt
    return best


def scan_project(proj_dir: Path) -> dict | None:
    if not (proj_dir.is_dir() and (proj_dir / "PROJECT.md").is_file()):
        return None
    volumes = []
    try:
        vols = sorted((d for d in proj_dir.iterdir()
                       if d.is_dir() and re.fullmatch(r"Vol_\d+", d.name)),
                      key=lambda d: d.name)
    except OSError:
        vols = []
    for v in vols:
        volumes.append(scan_volume(v))
    done = sum(v["done"] for v in volumes)
    total = sum(v["total"] for v in volumes)
    needs = sum(v["needs_review"] for v in volumes)
    return {"id": proj_dir.name, "dir": str(proj_dir),
            "title": _project_title(proj_dir),
            "target_language": _project_lang(proj_dir),
            "volumes": volumes, "done": done, "total": total,
            "needs_review": needs,
            "watchdog": _watchdog_status(proj_dir),
            "cover": find_cover(proj_dir),
            "run": run_state(proj_dir)}


def scan_shelf(shelf: Path) -> list[dict]:
    projects = []
    try:
        entries = sorted(shelf.iterdir(), key=lambda p: p.name)
    except OSError:
        return []
    for entry in entries:
        proj = scan_project(entry)
        if proj is not None:
            projects.append(proj)
    return projects


def shelf_projects(shelf: Path) -> list[dict]:
    """View-facing scan: `dir_sig` invalidation, `scan_shelf_cached` does the work."""
    shelf = Path(shelf)
    return scan_shelf_cached(str(shelf), dir_sig(shelf))


def find_cover(proj_dir: Path) -> str:
    for ext in COVER_EXTS:
        try:
            hits = sorted((proj_dir / "images").glob(f"*{ext}"))
        except OSError:
            continue
        if hits:
            return str(hits[0])
    return ""


# ------------------------------------------------------------------ live ---


def pid_alive(pid: int) -> bool:
    """`kill(pid, 0)` semantics: existing + permitted => alive."""
    if not pid or pid <= 0:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True  # exists, just not ours
    except OSError:
        return False
    return True


def read_lock_pid(proj_dir: Path) -> int:
    """PID from `.honya.lock` (plain int or `{"pid": n}`); 0 when absent."""
    text = read_text(proj_dir / LOCK_NAME).strip()
    if not text:
        return 0
    try:
        return int(text.split()[0])
    except ValueError:
        pass
    try:
        payload = json.loads(text)
        return int(payload.get("pid", 0)) if isinstance(payload, dict) else 0
    except (ValueError, TypeError):
        return 0


def _heartbeat_fresh(value) -> bool:
    try:
        ts = datetime.fromisoformat(str(value))
        if ts.tzinfo is None:
            ts = ts.replace(tzinfo=timezone.utc)
        age = (datetime.now(timezone.utc) - ts).total_seconds()
        return 0 <= age <= HEARTBEAT_STALE_SECS
    except (ValueError, TypeError):
        return False


def session_checkpoint(proj_dir: Path) -> dict | None:
    """Newest session checkpoint scoped to this project (no migration)."""
    try:
        target = proj_dir.resolve()
    except OSError:
        target = proj_dir
    best, best_mtime = None, -1.0
    for name in ("sessions",):
        sdir = session_dir() if name == "sessions" else honya_config_dir()
        try:
            files = list(sdir.glob("*.json"))
        except OSError:
            continue
        for f in files:
            cp = read_json(f)
            if not isinstance(cp, dict):
                continue
            try:
                if Path(cp.get("project_dir", "")).resolve() != target:
                    continue
            except OSError:
                continue
            mt = mtime(f)
            if mt > best_mtime:
                best, best_mtime = cp, mt
    legacy = honya_config_dir() / "session.json"
    if mtime(legacy) > best_mtime:
        cp = read_json(legacy)
        if isinstance(cp, dict) and cp.get("project_dir"):
            try:
                if Path(cp["project_dir"]).resolve() == target:
                    best = cp
            except OSError:
                pass
    return best


def run_state(proj_dir: Path) -> dict:
    """`{"running": bool, "pid": int|None, "via": "lock"|"session"|None}`."""
    pid = read_lock_pid(proj_dir)
    if pid_alive(pid):
        return {"running": True, "pid": pid, "via": "lock"}
    cp = session_checkpoint(proj_dir)
    if isinstance(cp, dict):
        cp_pid = int(cp.get("pid", 0) or 0)
        if cp_pid and cp_pid != os.getpid() and _heartbeat_fresh(cp.get("heartbeat_at")) \
                and pid_alive(cp_pid):
            return {"running": True, "pid": cp_pid, "via": "session"}
    return {"running": False, "pid": None, "via": None}


def debug_tail(n: int = DEBUG_TAIL_LINES) -> list[str]:
    """Last `n` lines of `~/.config/honya/debug.log` (seek, no full read)."""
    path = honya_config_dir() / "debug.log"
    try:
        with open(path, "rb") as fh:
            fh.seek(0, os.SEEK_END)
            size = fh.tell()
            step, data = 4096, b""
            while len(data.splitlines()) <= n and size > 0:
                step = min(step, size)
                size -= step
                fh.seek(size)
                data = fh.read() + data
                if size == 0:
                    break
    except OSError:
        return []
    lines = data.decode("utf-8", errors="replace").splitlines()
    return lines[-n:] if n else []


# ------------------------------------------------------- atomic + data I/O ---


def atomic_write_text(path: Path, text: str) -> None:
    """temp -> flush -> fsync -> rename; never a torn destination file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=str(path.parent), prefix=path.name + ".", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(text)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def split_data_block(text: str) -> tuple[str, str | None]:
    """`(body, raw_json_or_None)` — the trailer is returned byte-exactly."""
    idx = text.find(DATA_OPEN)
    if idx < 0:
        return text.strip(), None
    end = text.find(DATA_CLOSE, idx)
    if end < 0:
        return text.strip(), None
    body = text[:idx].strip()
    raw = text[idx + len(DATA_OPEN):end].strip()
    return body, (raw if raw else None)


def split_body_data(text: str) -> tuple[str, str | None]:
    """Body-first alias of `split_data_block` (lexicon view naming)."""
    return split_data_block(text)


def save_body_preserving_data(path: Path, new_body: str) -> None:
    """Rewrite a lexicon/style body, keeping the trailing data block intact."""
    old = read_text(path)
    _, data = split_data_block(old)
    out = new_body.rstrip() + "\n"
    if data is not None:
        out += f"\n{DATA_OPEN}\n{data}\n{DATA_CLOSE}\n"
    atomic_write_text(path, out)
    # Bust the mtime-keyed caches for this file.
    read_text_cached.clear()
    read_json_cached.clear()


def bust_scan_cache() -> None:
    scan_shelf_cached.clear()
