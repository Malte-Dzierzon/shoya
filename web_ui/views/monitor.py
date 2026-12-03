"""Monitor tab: live dashboard for running translations.

Mirrors the TUI `Translate` screen (`src/app/screens/translate.rs`, read-only):
run header + pipeline bar, chunk telemetry, live preview, combined log.
Idle renders cost ~0 CPU: `@st.fragment(run_every=2)` only ticks while a
`.honya.lock` run with a living PID exists.
"""

from __future__ import annotations

import os
import re
import time
from pathlib import Path

import streamlit as st

from components.actions import stop_run
from components.config_store import load_config, load_pool_raw, pool_entries
from components.fs import (
    CHUNK_RE,
    TOTAL_RE,
    bust_scan_cache,
    debug_tail,
    honya_config_dir,
    mtime,
    read_text_cached,
    run_state,
    session_checkpoint,
    shelf_projects,
)
from components.runner import start_run

_HONYA_COMMENT_RE = re.compile(r"<!--\s*honya:.*?-->", re.DOTALL)
_PIPE_KEYWORDS = ("chunk", "pipeline", "chapter", "worker", "translat",
                  "agent", "usage", "token")
_WARN_KEYWORDS = ("warn", "error", "fail", "retry", "cooldown", "rate",
                  "panic", "denied")


def _vol_label(vol: dict) -> str:
    label = vol.get("label") or vol.get("title") or vol.get("name") or "-"
    return f"Vol {vol.get('number', 0):02} — {label}"


def _runtime_str(proj_dir: Path) -> str:
    try:
        age = max(time.time() - mtime(proj_dir / ".honya.lock"), 0.0)
    except OSError:
        return "—"
    hrs, rem = divmod(int(age), 3600)
    mins, secs = divmod(rem, 60)
    return f"{hrs:d}:{mins:02d}:{secs:02d}" if hrs else f"{mins:02d}:{secs:02d}"


def _pipeline_bar() -> str:
    """`translator / orchestrator / repair · workers N · pool H/T` one-liner."""
    cfg = load_config() or {}
    models = cfg.get("models") if isinstance(cfg.get("models"), dict) else {}
    parts = []
    for key in ("translator", "orchestrator", "repair"):
        entry = models.get(key) if isinstance(models.get(key), dict) else {}
        parts.append(f"{key} `{entry.get('model') or '—'}`")
    try:
        entries, _meta = pool_entries(load_pool_raw())
    except Exception:
        entries = []
    now = time.time()
    healthy = sum(1 for e in entries if isinstance(e, dict)
                  and float(e.get("cooldown_until", 0) or 0) <= now)
    workers = cfg.get("parallel_workers", "—")
    return (f"{' · '.join(parts)} · workers `{workers}` · "
            f"pool {healthy}/{len(entries)} healthy")


def _chunk_line(proj_dir: Path, vol_no: int) -> str:
    """Compact `ch NNN d/t` summary for the status card."""
    number, path = _active_chapter(proj_dir, vol_no)
    if number is None or path is None:
        return "current chunk — (preparing)"
    done_c, total_c = _chunk_progress(path)
    return f"current chunk ch {number:03} {done_c}/{total_c if total_c else '?'}"


def _status_card(proj_dir: Path, pid: str, vol_no: int, proj: dict,
                 run: dict, running: bool) -> None:
    """Single compact status card: state, models, workers, chunk + controls."""
    done = proj.get("done", 0) or 0
    total = proj.get("total", 0) or 0
    needs = proj.get("needs_review", 0) or 0
    state = (f":material/sync: **Running** — pid `{run.get('pid')}` · "
             f"runtime {_runtime_str(proj_dir)} · via `{run.get('via')}`"
             if running else ":material/schedule: **Idle**")
    with st.container(border=True):
        info_c, btn_c = st.columns([4, 1])
        with info_c:
            st.markdown(state)
            st.caption(_pipeline_bar())
            st.caption(f"chapters {done}/{total} · review {needs} · "
                       f"Vol {vol_no:02} · {_chunk_line(proj_dir, vol_no)}")
        with btn_c:
            if st.button("Start / Resume", icon=":material/play_arrow:",
                         key="mon-start", disabled=running):
                ok, msg = start_run(pid, proj_dir)
                (st.success if ok else st.warning)(msg)
                if ok:
                    bust_scan_cache()
                    st.rerun()
            if st.button("Stop", icon=":material/stop:", key="mon-stop",
                         disabled=not running):
                ok, msg = stop_run(proj_dir)
                (st.success if ok else st.warning)(msg)
                if ok:
                    st.rerun()


def _active_chapter(proj_dir: Path, vol_no: int) -> tuple[int | None, Path | None]:
    """Newest `translated/ch_*.md` in the volume (what the worker touches)."""
    best, best_mt = None, -1.0
    tdir = proj_dir / f"Vol_{vol_no:02}" / "translated"
    try:
        files = list(tdir.glob("ch_*.md"))
    except OSError:
        return None, None
    for f in files:
        mt = mtime(f)
        if mt > best_mt:
            best, best_mt = f, mt
    if best is None:
        return None, None
    m = re.fullmatch(r"ch_(\d+)\.md", best.name)
    return (int(m.group(1)) if m else None), best


def _chunk_progress(path: Path) -> tuple[int, int]:
    try:
        text = read_text_cached(str(path), mtime(path))
    except OSError:
        return 0, 0
    total_m = TOTAL_RE.search(text)
    committed = len({m.group(1) for m in CHUNK_RE.finditer(text)})
    return committed, int(total_m.group(1)) if total_m else 0


def _preview_text(path: Path, limit: int = 8) -> tuple[str, str]:
    """`(heading, body)` — honya comments stripped, newest paragraphs last."""
    try:
        text = read_text_cached(str(path), mtime(path))
    except OSError:
        return "", ""
    text = _HONYA_COMMENT_RE.sub("", text)
    paras = [p.strip() for p in text.split("\n\n") if p.strip()]
    heading, rest = "", [p for p in paras if not p.startswith("#")]
    for p in paras:
        if p.startswith("#"):
            heading = p
            break
    tail = [p for p in rest if "[REVIEW NEEDED]" not in p][-limit:]
    return heading, "\n\n".join(tail)


def _tail_lines(path: Path, n: int) -> list[str]:
    try:
        with open(path, "rb") as fh:
            fh.seek(0, os.SEEK_END)
            size = fh.tell()
            data = b""
            while len(data.splitlines()) <= n and size > 0:
                step = min(4096, size)
                size -= step
                fh.seek(size)
                data = fh.read() + data
                if size == 0:
                    break
    except OSError:
        return []
    return data.decode("utf-8", errors="replace").splitlines()[-n:]


def _runner_log_path(pid: str) -> Path:
    """Runner log — same sanitized name as `runner.start_run` writes."""
    safe = "".join(c if c.isalnum() or c in "-_." else "_" for c in pid) or "project"
    return honya_config_dir() / f"runner-{safe}.log"


def _filter_lines(lines: list[str], mode: str) -> list[str]:
    low = mode.lower()
    if low.startswith("pipeline"):
        return [l for l in lines if any(k in l.lower() for k in _PIPE_KEYWORDS)]
    if low.startswith("warnings"):
        return [l for l in lines if any(k in l.lower() for k in _WARN_KEYWORDS)]
    return lines


@st.fragment(run_every=2)
def _live_fragment(proj_dir_s: str, pid: str, vol_no: int,
                   done: int, total: int, needs: int) -> None:
    """Auto-refreshing block — mounted ONLY while a run is live."""
    proj_dir = Path(proj_dir_s)
    state = run_state(proj_dir)
    if not state.get("running"):
        st.info("Run finished — idle, auto-refresh stopped.")
        if st.button("Back to idle view", icon=":material/refresh:",
                     key="mon-idle-back"):
            st.rerun()
        return
    number, path = _active_chapter(proj_dir, vol_no)
    if number is not None and path is not None:
        done_c, total_c = _chunk_progress(path)
        st.markdown(f"**Translating ch {number:03}** — "
                    f"chunk {done_c}/{total_c if total_c else '?'}")
        if total_c:
            st.progress(min(max(done_c / total_c, 0.0), 1.0))
        heading, body = _preview_text(path)
        with st.container(border=True):
            st.markdown(f"### {heading}" if heading else "### Live preview")
            st.markdown(body if body else "_No translated paragraphs yet._")
    else:
        st.caption("Preparing — no translated chunks yet.")

    lines = debug_tail(60) + [f"[runner] {l}" for l in
                              _tail_lines(_runner_log_path(pid), 60)]
    lines = lines[-60:]
    mode = st.segmented_control("Log filter",
                                ("All", "Pipeline & Chunks", "Warnings & Errors"),
                                default="All", key="mon-log-filter")
    shown = _filter_lines(lines, mode or "All")
    st.code("\n".join(shown) if shown else "(empty)", language="text")
    dl_c, cl_c = st.columns(2)
    with dl_c:
        st.download_button("Download log", data="\n".join(shown),
                           file_name=f"honya-{pid}.log",
                           mime="text/plain", key="mon-log-dl",
                           use_container_width=True)
    with cl_c:
        if st.button("Clear runner log", icon=":material/delete:",
                     key="mon-log-clear", use_container_width=True):
            try:
                _runner_log_path(pid).write_text("", encoding="utf-8")
            except OSError as exc:
                st.warning(f"clear failed: {exc}")
            else:
                st.success("runner log cleared")


def render(shelf: Path) -> None:
    st.header(":material/monitoring: Monitor")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects on this shelf.")
        return
    by_label = {f"{p.get('title') or p.get('id')} ({p.get('id')})": p
                for p in projects}
    labels = list(by_label)
    if "mon-proj" not in st.session_state:
        pick = st.session_state.get("_monitor_pick")
        for idx, label in enumerate(labels):
            if by_label[label].get("dir") == pick:
                st.session_state["mon-proj"] = label
                break
    proj = by_label[st.selectbox("Project", labels, key="mon-proj")]
    st.session_state["_monitor_pick"] = proj.get("dir")
    proj_dir = Path(proj.get("dir", ""))
    pid = proj.get("id", "?")
    vols = proj.get("volumes") or []
    vol_labels = {_vol_label(v): v for v in vols}
    vol = vol_labels[st.selectbox("Volume", list(vol_labels),
                                  key="mon-vol")] if vol_labels else None
    if vol is None:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    vol_no = int(vol.get("number", 0) or 0)

    run = proj.get("run") or {}
    running = bool(run.get("running"))
    # Single compact status card (state, models, workers, chunk + controls).
    done, total, needs = (proj.get("done", 0) or 0, proj.get("total", 0) or 0,
                          proj.get("needs_review", 0) or 0)
    _status_card(proj_dir, pid, vol_no, proj, run, running)

    st.divider()
    if running:
        cp = session_checkpoint(proj_dir) or {}
        if cp.get("volume") not in (None, vol_no):
            st.caption(f"Worker is on vol `{cp.get('volume')}` — "
                       f"showing Vol {vol_no:02} here.")
        _live_fragment(str(proj_dir), pid, vol_no, done, total, needs)
    else:
        st.caption("Idle — no live run, no background polling.")
        if st.button("Refresh", icon=":material/refresh:", key="mon-refresh"):
            bust_scan_cache()
            st.rerun()
