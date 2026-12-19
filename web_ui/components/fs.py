"""Filesystem coupling layer for the shoya Streamlit UI.

The Rust core stays Python-free: everything here talks to it only via the
filesystem (PROJECT.md, Vol_NN/, ~/.config/honya/*) and the `shoya` CLI.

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

# Review-needed is flagged by the machine marker; the visible banner is
# recognised structurally below (blockquote + warning glyph + bold bracketed
# tag), so German banners count exactly like English ones.
REVIEW_MARKERS = ("<!-- honya:review-needed -->",)
REVIEW_BANNER_RE = re.compile(
    r"^\s*>\s*⚠\uFE0F?\s*\*\*\[[^\]]+\]\*\*", re.MULTILINE)
CHUNK_RE = re.compile(r"<!--\s*honya:chunk\s+(\d+)\s*-->")
TOTAL_RE = re.compile(r"<!--\s*honya:chunks-total\s+(\d+)\s*-->")
DATA_OPEN = "<!-- honya:data"
DATA_CLOSE = "honya:data -->"
LOCK_NAME = ".honya.lock"
HEARTBEAT_STALE_SECS = 90
COVER_EXTS = (".png", ".jpg", ".jpeg", ".webp")
DEBUG_TAIL_LINES = 12

# ---------------------------------------------------------------- paths ---


def shoya_config_dir() -> Path:
    """Mirror of `crate::config::config_dir_from` (keep identical):
    1. SHOYA_CONFIG_DIR (HONYA_CONFIG_DIR fallback, non-empty),
    2. absolute XDG_CONFIG_HOME/honya, 3. Windows %APPDATA%/honya,
    4. ~/.config/honya. The leaf stays `honya`: runtime data, never migrated."""
    override = os.environ.get("SHOYA_CONFIG_DIR") or os.environ.get("HONYA_CONFIG_DIR")
    if override:
        return Path(override)
    xdg = os.environ.get("XDG_CONFIG_HOME")
    if xdg and Path(xdg).is_absolute():
        return Path(xdg) / "honya"
    if os.name == "nt":
        appdata = os.environ.get("APPDATA")
        if appdata:
            return Path(appdata) / "honya"
    return Path.home() / ".config" / "honya"


def session_dir() -> Path:
    """Per-project run checkpoints (`SHOYA_SESSION_DIR` wins, like the core)."""
    override = (os.environ.get("SHOYA_SESSION_DIR") or os.environ.get("HONYA_SESSION_DIR")
                or os.environ.get("SHOYA_SESSION_FILE") or os.environ.get("HONYA_SESSION_FILE"))
    if override:
        p = Path(override)
        return p if p.suffix != ".json" else (p.parent or Path("."))
    return shoya_config_dir() / "sessions"


def config_paths() -> tuple[Path, Path]:
    """`(config.json, debug.log)` under the shoya config dir."""
    base = shoya_config_dir()
    return base / "config.json", base / "debug.log"


def resolve_shelf(explicit: str = "") -> Path:
    """Shelf root: explicit picker value, else SHOYA_SHELF (HONYA_SHELF fallback), else the cwd."""
    if explicit.strip():
        return Path(explicit.strip()).expanduser()
    env = os.environ.get("SHOYA_SHELF") or os.environ.get("HONYA_SHELF")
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
        # os.scandir walk prunes unreadable dirs early; same hash inputs
        # as the old rglob (sorted names + mtime + size, capped).
        stack = [root]
        paths: list[Path] = []
        while stack and len(paths) < cap:
            cur = stack.pop()
            try:
                with os.scandir(cur) as it:
                    entries = list(it)
            except OSError:
                continue
            for e in entries:
                try:
                    is_dir = e.is_dir(follow_symlinks=False)
                except OSError:
                    continue
                if is_dir:
                    stack.append(Path(e.path))
                paths.append(Path(e.path))
                if len(paths) >= cap:
                    break
        entries_sorted = sorted(paths)[:cap]
    except OSError:
        return "missing"
    if not entries_sorted and not root.exists():
        return "missing"
    for p in entries_sorted:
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
def read_text_cached(path_str: str, mtime_key: float) -> str:
    try:
        return Path(path_str).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


@st.cache_data(show_spinner=False)
def read_json_cached(path_str: str, mtime_key: float):
    try:
        return json.loads(Path(path_str).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


@st.cache_data(show_spinner=False)
def scan_shelf_cached(shelf_str: str, sig_key: str) -> list[dict]:
    """Full shelf scan; `sig_key` (see `dir_sig`) is the only invalidation key."""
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
    if any(m in translated for m in REVIEW_MARKERS) or REVIEW_BANNER_RE.search(translated):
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
    """Target language from the PROJECT.md honya:data block.

    Rust parity — two distinct defaults:
    - No block / unparseable block -> "de": `ProjectMeta::default`
      (`src/workspace/io/scaffold.rs:52-65`, target_language at :60 ->
      `TargetLanguage::default` German, `src/model/settings.rs:242-246`),
      returned for missing/corrupt blocks by
      `src/workspace/io/data_block.rs:37-48`.
    - Valid block without a language key -> "Thai": serde field default
      `legacy_thai_language` (`src/workspace/io/scaffold.rs:16-18,38-39`).
    """
    _, data = split_data_block(read_text(proj_dir / "PROJECT.md"))
    if not data:
        return "de"
    try:
        payload = json.loads(data)
    except ValueError:
        return "de"
    if not isinstance(payload, dict):
        return "de"
    for key in ("target_language", "targetLanguage", "language"):
        if payload.get(key):
            return str(payload[key])
    return "Thai"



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
        sdir = session_dir() if name == "sessions" else shoya_config_dir()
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
    legacy = shoya_config_dir() / "session.json"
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
    path = shoya_config_dir() / "debug.log"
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


# Scaffold lines the importer writes into PROJECT.md — never a real synopsis.
_BIO_SKIP_PREFIXES = (
    "- **Translated title:**",
    "- **Created:**",
    "- **Status:**",
    "- **Translation language:**",
    "- **CHARACTERS.md**",
    "- **GLOSSARY.md**",
    "- **STYLE.md**",
    "- `CHARACTERS.md`",
    "- `GLOSSARY.md`",
    "- `STYLE.md`",
)
_BIO_PLACEHOLDER = "No synopsis yet"


def clean_bio_body(body: str) -> str:
    """Drop scaffold metadata lines + placeholder from a PROJECT.md body."""
    out: list[str] = []
    for line in (body or "").splitlines():
        stripped = line.strip()
        if any(stripped.startswith(p) for p in _BIO_SKIP_PREFIXES):
            continue
        if _BIO_PLACEHOLDER in stripped:
            continue
        out.append(line)
    return "\n".join(out).strip()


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


def bust_and_rerun(msg: str | None = None, *, icon: str = ":material/refresh:") -> None:
    """Shared tail for "mutation succeeded": bust scan cache, toast, rerun."""
    bust_scan_cache()
    if msg:
        st.toast(msg, icon=icon)
    st.rerun()


# --------------------------------------- lexicon tables (Rust mirrors) ---
# Byte-exact mirrors of `render_table` in `src/workspace/domain/glossary.rs`
# and `src/workspace/domain/characters.rs`. The Markdown tables are a rendered
# view only — the JSON `honya:data` trailer is the source of truth and is
# never touched here; `save_body_preserving_data` keeps it byte-identical.

DASH = "—"
GLOSSARY_TITLE = "# คลังคำศัพท์ / Glossary"
GLOSSARY_HEAD = ("| 日本語 | เป้าหมาย / Target | Romaji | หมวด | นโยบาย | "
                 "ห้ามแปล | ห้ามใช้ | บทแรก | บริบท/คำอธิบาย |")
GLOSSARY_SEP = ("|--------|-----|--------|------|--------|---------|---------|"
                "-------|----------------|")
GLOSSARY_EMPTY = ("_ยังไม่มีคำศัพท์ที่บันทึกไว้ — เพิ่มได้ผ่านเครื่องมือของ "
                  "Orchestrator หรือหน้าจอ Lexicon_")
CHARACTERS_TITLE = "# ตัวละคร / Characters"
CHARACTERS_HEAD = ("| ID | 日本語 | เป้าหมาย / Target | Romaji | เพศ | คำลงท้าย | "
                   "สรรพนาม/น้ำเสียง | ความสัมพันธ์ | บทแรก | หมายเหตุ |")
CHARACTERS_SEP = ("|----|--------|-----|--------|-----|----------|------------------|"
                  "---------------|-------|----------|")
CHARACTERS_EMPTY = ("_ยังไม่มีตัวละครที่บันทึกไว้ — เพิ่มได้ผ่านเครื่องมือของ "
                    "Orchestrator หรือหน้าจอ Lexicon_")

# W3 mirrors of the Rust profile `ArtifactLabels`
# (`src/model/language.rs`): title/header/empty wording per target
# language. `th` reproduces the legacy constants above byte-for-byte;
# unknown/generic codes fall back to the English set (Rust
# `DEFAULT_ARTIFACT_LABELS`).
_ARTIFACT_TABLES = {
    "th": {
        "glossary": (GLOSSARY_TITLE, GLOSSARY_EMPTY, GLOSSARY_HEAD, GLOSSARY_SEP),
        "characters": (CHARACTERS_TITLE, CHARACTERS_EMPTY, CHARACTERS_HEAD, CHARACTERS_SEP),
    },
    "en": {
        "glossary": ("# Glossary",
                     "_No terms recorded yet — add them via the Orchestrator tools or the Lexicon screen._",
                     "| 日本語 | Target | Romaji | Category | Policy | Do not translate | Forbidden | First chapter | Context/notes |",
                     GLOSSARY_SEP),
        "characters": ("# Characters",
                       "_No characters recorded yet — add them via the Orchestrator tools or the Lexicon screen._",
                       "| ID | 日本語 | Target | Romaji | Gender | Address form | Pronoun/voice | Relationships | First chapter | Notes |",
                       CHARACTERS_SEP),
    },
    "de": {
        "glossary": ("# Glossar",
                     "_Noch keine Begriffe gespeichert — über Orchestrator-Werkzeuge oder den Lexicon-Bildschirm hinzufügen._",
                     "| 日本語 | Ziel | Romaji | Kategorie | Richtlinie | Nicht übersetzen | Verboten | Erstes Kapitel | Kontext/Hinweise |",
                     GLOSSARY_SEP),
        "characters": ("# Figuren",
                       "_Noch keine Figuren gespeichert — über Orchestrator-Werkzeuge oder den Lexicon-Bildschirm hinzufügen._",
                       "| ID | 日本語 | Ziel | Romaji | Geschlecht | Anrede | Pronomen/Stimme | Beziehungen | Erstes Kapitel | Hinweise |",
                       CHARACTERS_SEP),
    },
    "fr": {
        "glossary": ("# Glossaire",
                     "_Aucun terme enregistré pour l'instant — ajoutez-en via les outils de l'Orchestrator ou l'écran Lexicon._",
                     "| 日本語 | Cible | Romaji | Catégorie | Politique | Ne pas traduire | Interdit | Premier chapitre | Contexte/remarques |",
                     GLOSSARY_SEP),
        "characters": ("# Personnages",
                       "_Aucun personnage enregistré pour l'instant — ajoutez-en via les outils de l'Orchestrator ou l'écran Lexicon._",
                       "| ID | 日本語 | Cible | Romaji | Genre | Formule d'adresse | Pronoms/voix | Relations | Premier chapitre | Notes |",
                       CHARACTERS_SEP),
    },
    "ja": {
        "glossary": ("# 用語集",
                     "_登録されている用語はまだありません — Orchestrator のツールまたは Lexicon 画面から追加できます._",
                     "| 日本語 | 対象 | Romaji | 分類 | ポリシー | 翻訳禁止 | 使用禁止 | 初登場 | 文脈/注記 |",
                     GLOSSARY_SEP),
        "characters": ("# 登場人物",
                       "_登録されている人物はまだありません — Orchestrator のツールまたは Lexicon 画面から追加できます._",
                       "| ID | 日本語 | 対象 | Romaji | 性別 | 敬称・呼びかけ | 一人称/口調 | 関係 | 初登場 | 備考 |",
                       CHARACTERS_SEP),
    },
    "zh": {
        "glossary": ("# 术语表",
                     "_尚无已记录术语——可通过 Orchestrator 工具或 Lexicon 界面添加._",
                     "| 日本語 | 目标 | Romaji | 类别 | 策略 | 不翻译 | 禁用 | 首现章节 | 语境/说明 |",
                     GLOSSARY_SEP),
        "characters": ("# 角色",
                       "_尚无已记录角色——可通过 Orchestrator 工具或 Lexicon 界面添加._",
                       "| ID | 日本語 | 目标 | Romaji | 性别 | 敬称/称呼 | 自称/语气 | 关系 | 首现章节 | 备注 |",
                       CHARACTERS_SEP),
    },
    "ko": {
        "glossary": ("# 용어집",
                     "_기록된 용어가 아직 없습니다 — Orchestrator 도구나 Lexicon 화면에서 추가할 수 있습니다._",
                     "| 日本語 | 대상 | Romaji | 분류 | 정책 | 번역 금지 | 금지 표기 | 첫 등장 | 맥락/설명 |",
                     GLOSSARY_SEP),
        "characters": ("# 인물",
                       "_기록된 인물이 아직 없습니다 — Orchestrator 도구나 Lexicon 화면에서 추가할 수 있습니다._",
                       "| ID | 日本語 | 대상 | Romaji | 성별 | 경어/호칭 | 1인칭/어투 | 관계 | 첫 등장 | 비고 |",
                       CHARACTERS_SEP),
    },
}

_LEGACY_LANG_CODES = {"thai": "th", "english": "en", "german": "de",
                      "french": "fr", "chinese": "zh", "japanese": "ja",
                      "korean": "ko"}


def _artifact_lang(raw: str) -> str:
    """Normalize a stored target-language value to a `_ARTIFACT_TABLES` key:
    primary subtag only (`zh-Hans-CN` -> `zh`), legacy long forms mapped,
    unknown/generic codes -> `en` (Rust `DEFAULT_ARTIFACT_LABELS`)."""
    code = str(raw or "").strip().lower().replace("_", "-")
    code = _LEGACY_LANG_CODES.get(code, code.split("-")[0])
    return code if code in _ARTIFACT_TABLES else "en"


def _artifact_table(kind: str, lang: str) -> tuple[str, str, str, str]:
    return _ARTIFACT_TABLES.get(_artifact_lang(lang), _ARTIFACT_TABLES["en"])[kind]

STYLE_LINE_CAP = 45

GLOSSARY_POLICIES = ("preferred", "strict", "do-not-translate")
CATEGORY_OPTIONS = ("character", "title", "skill", "potion", "item", "location",
                    "organization", "concept", "honorific", "other")
POLICY_ALIASES = {
    "strict": "strict", "hard locked": "strict", "hard-locked": "strict",
    "hardlocked": "strict",
    "do-not-translate": "do-not-translate", "do not translate": "do-not-translate",
    "forbidden": "do-not-translate",
    "preferred": "preferred", "context dependent": "preferred",
    "context-dependent": "preferred", "": "preferred",
}
YES_NO = ("yes", "no")
REGISTERS = ("Du", "Sie", DASH)

GLOSSARY_COLS = ("Source", "Target", "Romaji", "Category", "Policy",
                 "Protected", "DoNotTranslate", "Forbidden", "FirstCh", "Notes")
CHARACTER_COLS = ("ID", "Character", "Target", "Romaji", "Gender", "Honorific",
                  "Register", "Relations", "FirstCh", "Notes", "Aliases")
CHARACTER_VIEW = ("Character", "Target", "Aliases", "Register", "Notes")


def md_cell(s: object) -> str:
    """Rust `cell()`: trim, empty -> em-dash, escape `|`, flatten newlines."""
    t = str(s or "").strip()
    if not t:
        return DASH
    return t.replace("|", "\\|").replace("\n", " ")


def md_opt(s: object) -> str:
    return md_cell(s) if str(s or "").strip() else DASH


def normalize_policy(s: object) -> str:
    """UI-level policy: preferred | strict | do-not-translate (Rust `hard locked`
    reads back as strict, Rust `forbidden` as do-not-translate)."""
    t = str(s or "").strip().lower()
    if t in POLICY_ALIASES:
        return POLICY_ALIASES[t]
    if "hard" in t or t == "strict":
        return "strict"
    if "forbid" in t or "not translate" in t.replace("-", " "):
        return "do-not-translate"
    return "preferred"


def normalize_flag(s: object) -> bool:
    """Loose bool: True/yes/✓/... -> True; False/no/—/\"\"/None -> False."""
    if isinstance(s, bool):
        return s
    return str(s or "").strip().lower() in ("yes", "y", "true", "1", "x", "✓", "on")


def undash(s: object) -> str:
    t = str(s or "").strip()
    return "" if t in ("", DASH) else t


def is_blank_row(row: dict) -> bool:
    """All text cells empty and no flag set (`_`-keys are view-local ids)."""
    for k, v in row.items():
        if k.startswith("_"):
            continue
        if isinstance(v, bool):
            if v:
                return False
            continue
        if str(v or "").strip() not in ("", DASH):
            return False
    return True


def _split_md_row(line: str) -> list[str]:
    """Split a `| a | b |` row on unescaped pipes; `\\|` -> literal `|`."""
    s = line.strip()
    if s.startswith("|"):
        s = s[1:]
    if s.endswith("|") and not s.endswith("\\|"):
        s = s[:-1]
    cells, cur, esc = [], [], False
    for ch in s:
        if esc:
            cur.append(ch)
            esc = False
        elif ch == "\\":
            esc = True
        elif ch == "|":
            cells.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    if esc:  # dangling backslash kept literally
        cur.append("\\")
    cells.append("".join(cur).strip())
    return cells


def _is_sep_line(line: str) -> bool:
    s = line.strip()
    if not (s.startswith("|") and s.endswith("|")):
        return False
    inner = s.replace("|", "").replace(" ", "").replace(":", "")
    return bool(inner) and set(inner) <= {"-"}


def _glossary_row(src: str = "", tgt: str = "", romaji: str = "", cat: str = "",
                  policy: str = "preferred", prot: object = False,
                  dnt: object = False, forb: str = "", first: str = "",
                  notes: str = "") -> dict:
    return {"Source": src, "Target": tgt, "Romaji": romaji, "Category": cat,
            "Policy": normalize_policy(policy), "Protected": normalize_flag(prot),
            "DoNotTranslate": normalize_flag(dnt), "Forbidden": forb,
            "FirstCh": undash(first), "Notes": notes}


def _policy_cell(row: dict) -> tuple[str, str]:
    """UI triple -> Rust cells: strict -> `hard locked`; do-not-translate ->
    `forbidden` + ✓; Protected pins `preferred` to `hard locked` (the body has
    no protected column; the JSON data block stays authoritative either way)."""
    pol = normalize_policy(row.get("Policy", ""))
    prot = normalize_flag(row.get("Protected", False))
    dnt = normalize_flag(row.get("DoNotTranslate", False))
    if pol == "do-not-translate":
        return "forbidden", "✓"
    if pol == "strict" or prot:
        return "hard locked", "✓" if dnt else DASH
    return "preferred", "✓" if dnt else DASH


def _header_rows(kind: str) -> set[tuple[str, ...]]:
    """Every localized header row for `kind` (any target language): the
    parser must skip whichever header the body was rendered with."""
    return {tuple(_split_md_row(tbl[kind][2]))
            for tbl in _ARTIFACT_TABLES.values()}


_GLOSSARY_HEADER_ROWS = _header_rows("glossary")
_CHARACTERS_HEADER_ROWS = _header_rows("characters")

def parse_glossary_body(body: str) -> list[dict]:
    """Body table -> row dicts. Protected is derived (the Rust table only shows
    the effective policy, so `hard locked` reads back as strict + protected)."""
    rows = []
    for line in (body or "").splitlines():
        s = line.strip()
        if not s.startswith("|"):
            continue
        if _is_sep_line(s) or ("日本語" in s and "Target" in s):
            continue
        cells = _split_md_row(s)
        if len(cells) != 9 or tuple(cells) in _GLOSSARY_HEADER_ROWS:
            continue
        jp, tgt, romaji, cat, pol, dnt, forb, first, notes = cells
        pol = normalize_policy(pol)
        rows.append(_glossary_row(jp if jp != DASH else "", tgt if tgt != DASH else "",
                                 undash(romaji), undash(cat), pol,
                                 pol == "strict", dnt,
                                 undash(forb), undash(first), undash(notes)))
    return rows


def render_glossary_body(rows: list[dict], lang: str = "th") -> str:
    """Row dicts -> Rust `render_table_for_language` format for `lang`
    (default `th` = the legacy mirror)."""
    title, empty, head, sep = _artifact_table("glossary", lang)
    out = [title, ""]
    if not rows:
        out.append(empty)
        return "\n".join(out) + "\n"
    out += [head, sep]
    for r in rows:
        if is_blank_row(r):
            continue
        policy, dnt = _policy_cell(r)
        first = str(r.get("FirstCh", "") or "").strip() or DASH
        out.append("| {} | {} | {} | {} | {} | {} | {} | {} | {} |".format(
            md_cell(r.get("Source", "")), md_cell(r.get("Target", "")),
            md_opt(r.get("Romaji", "")), md_opt(r.get("Category", "")),
            policy, dnt, md_cell(r.get("Forbidden", "")),
            first, md_cell(r.get("Notes", ""))))
    return "\n".join(out) + "\n"


def _split_jp_aliases(cellv: str) -> tuple[str, list[str]]:
    """`Name (a, b)` -> (Name, [a, b]); also accepts full-width parens."""
    t = undash(cellv)
    for op, cl in (("(", ")"), ("（", "）")):
        if t.endswith(cl) and op in t:
            name, _, inside = t[:-len(cl)].rpartition(op)
            if name.strip():
                aliases = [a.strip() for a in inside.split(",") if a.strip()]
                return name.strip(), aliases
    return t, []


def _split_translated(cellv: str) -> tuple[str, list[str]]:
    """`Target [jp→tr, ...]` -> (Target, [jp, ...]); bracket is display-only."""
    t = undash(cellv)
    if t.endswith("]") and " [" in t:
        name, _, inside = t[:-1].rpartition(" [")
        if name.strip():
            jps = [e.split("→", 1)[0].strip() for e in inside.split(",")]
            return name.strip(), [j for j in jps if j]
    return t, []


def _character_row(cid: str = "", char: str = "", tgt: str = "", romaji: str = "",
                   gender: str = "", honor: str = "", reg: str = "", rel: str = "",
                   first: str = "", notes: str = "", aliases: str = "") -> dict:
    return {"ID": cid, "Character": char, "Target": tgt, "Romaji": romaji,
            "Gender": gender, "Honorific": honor, "Register": reg,
            "Relations": rel, "FirstCh": undash(first), "Notes": notes,
            "Aliases": aliases}


def parse_characters_body(body: str) -> list[dict]:
    """Body table -> row dicts (all 10 Rust cols + derived `Aliases`).
    shortcut: `also_called` bracket mappings fold into `Aliases` as plain
    names (the bracket form cannot be rebuilt from the view alone)."""
    rows = []
    for line in (body or "").splitlines():
        s = line.strip()
        if not s.startswith("|"):
            continue
        if _is_sep_line(s) or ("日本語" in s and "Target" in s):
            continue
        cells = _split_md_row(s)
        if len(cells) != 10 or tuple(cells) in _CHARACTERS_HEADER_ROWS:
            continue
        cid, jp, tr, romaji, gender, honor, reg, rel, first, notes = cells
        char, a0 = _split_jp_aliases(jp)
        tgt, a1 = _split_translated(tr)
        seen = list(dict.fromkeys([*a0, *a1]))
        rows.append(_character_row(undash(cid), char, tgt, undash(romaji),
                                   undash(gender), undash(honor),
                                   "" if undash(reg) == DASH else undash(reg),
                                   undash(rel), undash(first), undash(notes),
                                   ", ".join(seen)))
    return rows


def render_characters_body(rows: list[dict], lang: str = "th") -> str:
    """Row dicts -> Rust `render_table_for_language` format for `lang`
    (default `th` = the legacy mirror)."""
    title, empty, head, sep = _artifact_table("characters", lang)
    out = [title, ""]
    if not rows:
        out.append(empty)
        return "\n".join(out) + "\n"
    out += [head, sep]
    for r in rows:
        if is_blank_row(r):
            continue
        aliases = [a.strip() for a in str(r.get("Aliases", "") or "").split(",")
                   if a.strip()]
        jp = str(r.get("Character", "") or "").strip()
        if aliases:
            jp = f"{jp} ({', '.join(aliases)})" if jp else ", ".join(aliases)
        reg = undash(r.get("Register", ""))
        first = str(r.get("FirstCh", "") or "").strip() or DASH
        out.append("| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |".format(
            md_cell(r.get("ID", "")), md_cell(jp), md_cell(r.get("Target", "")),
            md_opt(r.get("Romaji", "")), md_opt(r.get("Gender", "")),
            md_opt(r.get("Honorific", "")), md_cell(reg) if reg else DASH,
            md_cell(r.get("Relations", "")), first, md_opt(r.get("Notes", ""))))
    return "\n".join(out) + "\n"


STYLE_META_RE = re.compile(
    r"^-\s+\*\*(Created|Status|Target language|Zielsprache|Erstellt|Statut|Langue cible|Créé le|ステータス|作成日|対象言語|状態|创建日期|目标语言|상태|작성일|대상 언어|สถานะ|สร้างเมื่อ|ภาษาเป้าหมาย)\b[^*]*\*\*")


def _is_style_fixed(line: str) -> bool:
    """Structural lines: blank, `#` headings, `- **Created/Status/…:**` meta,
    `_placeholder_` notes. Everything else is an editable rule block."""
    s = line.strip()
    if not s or s.startswith("#"):
        return True
    if STYLE_META_RE.match(s):
        return True
    return len(s) > 1 and s.startswith("_") and s.endswith("_")


def _is_rule_line(line: str) -> bool:
    return bool(line.strip()) and not _is_style_fixed(line)


def parse_style_blocks(body: str) -> list[tuple[str, str]]:
    """STYLE body -> `[("fixed"|"rule", line)]`; fixed lines (headings, meta,
    placeholders) are preserved byte-identically, rules become cards."""
    return [("fixed" if _is_style_fixed(line) else "rule", line.rstrip())
            for line in (body or "").splitlines()]


def parse_style_rules(body: str) -> list[dict]:
    """STYLE body -> one `Rule` row per rule block (fixed lines skipped)."""
    return [{"Rule": text} for kind, text in parse_style_blocks(body)
            if kind == "rule"]


def render_style_blocks(blocks: list[tuple[str, str]], rules: list[str]) -> str:
    """Merge edited rules back into the block skeleton: fixed lines stay in
    place, deleted rules vanish, appended rules land at the end."""
    clean = [str(r or "").rstrip() for r in rules if str(r or "").strip()]
    out, idx = [], 0
    for kind, text in blocks:
        if kind == "rule":
            if idx < len(clean):
                out.append(clean[idx])
                idx += 1
            # else: rule deleted -> drop the line
        else:
            out.append(text)
    out.extend(clean[idx:])
    return "\n".join(out).rstrip() + "\n" if out else ""


def render_style_rules(original_body: str, rules: list[str]) -> str:
    """Merge edited rules back into the original structure (blocks API)."""
    return render_style_blocks(parse_style_blocks(original_body), rules)


def style_line_count(body: str) -> int:
    """Body line count against the 45-line cap (`style_refine` stops there)."""
    s = (body or "").strip()
    return len(s.splitlines()) if s else 0


def parse_import_lines(text: str, kind: str) -> list[dict]:
    """Pasted lines -> row dicts. Accepts `A | B | C` triples and full
    Markdown table rows (glossary: 9 cells, characters: 10 cells)."""
    rows: list[dict] = []
    for raw in (text or "").splitlines():
        line = raw.strip()
        if not line or _is_sep_line(line) or "日本語" in line:
            continue
        if kind == "style":
            if line.startswith("#"):
                continue
            rows.append({"Rule": line})
            continue
        cells = _split_md_row(line) if "|" in line else [line]
        if kind == "characters":
            rows.append(_import_character(cells))
        else:
            rows.append(_import_glossary(cells))
    return [r for r in rows if r and not is_blank_row(r)]


def _import_glossary(cells: list[str]) -> dict:
    p = [undash(c) for c in cells]
    if len(p) >= 9:  # full Markdown row: policy/dnt positions as rendered
        pol = normalize_policy(p[4])
        return _glossary_row(p[0], p[1], p[2], p[3], pol,
                             pol == "strict", p[5], p[6], p[7], p[8])
    while len(p) < 4:
        p.append("")
    return _glossary_row(p[0], p[1], "", p[2], "preferred", False, False,
                         "", "", p[3])


def _import_character(cells: list[str]) -> dict:
    p = [undash(c) for c in cells]
    if len(p) >= 10:  # full Markdown row
        char, a0 = _split_jp_aliases(cells[1])
        tgt, a1 = _split_translated(cells[2])
        seen = list(dict.fromkeys([*a0, *a1]))
        return _character_row(p[0], char, tgt, p[3], p[4], p[5], p[6], p[7],
                              p[8], p[9], ", ".join(seen))
    while len(p) < 3:
        p.append("")
    return _character_row("", p[0], p[1], "", "", "", "", "", "", "", p[2])


# --------------------------------------- reader highlights (QA & Reader) ---
# Blue glossary/character inline highlights for `QA & Reader`, mirroring the
# reader rules (`src/app/screens/reader.rs`, `src/ui/markdown.rs`): source
# terms left (Raw), target terms + aliases right (Translated),
# case-insensitive and stem-based (German inflections, genitive `'s`) with a
# native `title` tooltip. Read-only: the `honya:data` trailer stays untouched.

_CJK_RE = re.compile(r"[぀-ヿ㐀-䶿一-鿿]")
_LATIN_RE = re.compile(r"[A-Za-zÀ-ÖØ-öø-ÿ]")
# Hand-edited tables sometimes carry an English header row the `日本語`-based
# parser skip misses (`| ID | Character | Target | …`); never highlight those.
_HEADER_TOKENS = {"id", "日本語", "source", "character"}
_HIGHLIGHT_TERM_CAP = 1500


def _lexicon_paths(proj_dir: Path, vol_no) -> tuple:
    if vol_no is None:
        return (proj_dir / "GLOSSARY.md", proj_dir / "CHARACTERS.md")
    vol = proj_dir / f"Vol_{vol_no:02}"
    return (proj_dir / "GLOSSARY.md", vol / "GLOSSARY.md",
            proj_dir / "CHARACTERS.md", vol / "CHARACTERS.md")


@st.cache_data(show_spinner=False)
def lexicon_highlights_cached(proj_str: str, vol_no, mtimes: tuple) -> dict:
    """`(raw/tra_terms)` as `(term, tooltip)` pairs; `mtimes` is the only
    invalidation key (see `mtime`). Project root + volume files merge."""
    proj_dir = Path(proj_str)
    raw: dict = {}
    tra: dict = {}

    def _add(side: dict, term: str, tip: str) -> None:
        t = (term or "").strip()
        if not t or (_LATIN_RE.search(t) and len(t) < 2):
            return
        side.setdefault(t.lower(), (t, tip))

    for path in _lexicon_paths(proj_dir, vol_no):
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        body, _ = split_data_block(text)
        if path.name == "GLOSSARY.md":
            for row in parse_glossary_body(body):
                if str(row.get("Source") or "").strip().lower() in _HEADER_TOKENS:
                    continue
                tip = "{} · {} · {}".format(
                    (row.get("Target") or row.get("Source") or "").strip(),
                    (row.get("Category") or "").strip() or DASH,
                    "Protected" if row.get("Protected") else DASH)
                _add(raw, row.get("Source", ""), tip)
                _add(tra, row.get("Target", ""), tip)
        else:
            for row in parse_characters_body(body):
                first_cell = (str(row.get("ID") or "")
                              or str(row.get("Character") or ""))
                if first_cell.strip().lower() in _HEADER_TOKENS:
                    continue
                char = (row.get("Character") or "").strip()
                tgt = (row.get("Target") or "").strip()
                reg = undash(row.get("Register", ""))
                tip = "{} · {} · {}".format(tgt or char, reg or DASH, DASH)
                _add(raw, char, tip)
                _add(tra, tgt, tip)
                for alias in (row.get("Aliases") or "").split(","):
                    alias = alias.strip()
                    if alias:
                        _add(raw if _CJK_RE.search(alias) else tra, alias, tip)

    def _longest(side: dict) -> list:
        return sorted(side.values(), key=lambda e: len(e[0]),
                      reverse=True)[:_HIGHLIGHT_TERM_CAP]

    return {"raw": _longest(raw), "tra": _longest(tra)}


def lexicon_highlights(proj_dir: Path, vol_no=None) -> tuple:
    """`(raw_terms, tra_terms)` — mtime-cached `(term, tooltip)` pairs."""
    proj_dir = Path(proj_dir)
    paths = _lexicon_paths(proj_dir, vol_no)
    cached = lexicon_highlights_cached(
        str(proj_dir), vol_no, tuple(mtime(p) for p in paths))
    return cached["raw"], cached["tra"]
