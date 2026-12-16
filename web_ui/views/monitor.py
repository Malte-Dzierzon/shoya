"""Monitor tab: live dashboard for running translations.

Mirrors the TUI `Translate` screen (`src/app/screens/translate.rs`, read-only):
run header + pipeline, chunk telemetry, live preview, combined log.
Idle renders cost ~0 CPU: `@st.fragment(run_every=2)` only ticks while a
`.honya.lock` run with a living PID exists.
"""

from __future__ import annotations

import html
import os
import re
import time
from pathlib import Path

import streamlit as st

from components import ui
from components.config_store import load_config, load_failover_state, load_pool_raw, pool_entries
from components.fs import (
    CHUNK_RE,
    TOTAL_RE,
    bust_and_rerun,
    debug_tail,
    honya_config_dir,
    mtime,
    read_text_cached,
    run_state,
    scan_volume,
    session_checkpoint,
    shelf_projects,
)
from components.widgets import run_control_buttons, watchdog_line

_HONYA_COMMENT_RE = re.compile(r"<!--\s*honya:.*?-->", re.DOTALL)
_PIPE_KEYWORDS = ("chunk", "pipeline", "chapter", "worker", "translat",
                  "agent", "usage", "token")
_WARN_KEYWORDS = ("warn", "error", "fail", "retry", "cooldown", "rate",
                  "panic", "denied")

_SURFACE = "#1A1D21"
_BORDER = "#1E293B"
_MUTED = "#A1A1AA"
_TEXT = "#F4F4F5"
_ACCENT = "#3B82F6"
_ACCENT_SOFT = "#93C5FD"
_MONO = "ui-monospace,SFMono-Regular,Menlo,monospace"


def _esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def _vol_label(vol: dict) -> str:
    number = int(vol.get("number", 0) or 0)
    label = str(vol.get("label") or vol.get("title") or "").strip()
    name = str(vol.get("name") or "").strip()
    if not label and name and name != f"Vol_{number:02}":
        label = name
    return f"Vol {number:02} — {label}" if label else f"Vol {number:02}"


def _runtime_str(proj_dir: Path) -> str:
    try:
        age = max(time.time() - mtime(proj_dir / ".honya.lock"), 0.0)
    except OSError:
        return "—"
    hrs, rem = divmod(int(age), 3600)
    mins, secs = divmod(rem, 60)
    return f"{hrs:d}:{mins:02d}:{secs:02d}" if hrs else f"{mins:02d}:{secs:02d}"


# ------------------------------------------------------------- presentation ---


def _section_label(title: str, right: str = "") -> str:
    meta = (f'<span style="font-size:12px;color:{_MUTED};font-family:{_MONO};">'
            f"{_esc(right)}</span>") if right else ""
    return ('<div style="display:flex;justify-content:space-between;'
            'align-items:baseline;gap:12px;margin:20px 0 8px;padding-top:12px;'
            f'border-top:1px solid {_BORDER};">'
            '<span style="font-size:11px;font-weight:600;letter-spacing:.08em;'
            f'text-transform:uppercase;color:{_MUTED};">{_esc(title)}</span>'
            f"{meta}</div>")


def _mini_label(text: str) -> str:
    return ('<div style="font-size:11px;font-weight:600;letter-spacing:.06em;'
            f'text-transform:uppercase;color:{_MUTED};margin-bottom:4px;">'
            f"{_esc(text)}</div>")


def _progress_row(left_html: str, right: str) -> str:
    return ('<div style="display:flex;justify-content:space-between;'
            'align-items:baseline;gap:12px;margin-bottom:4px;">'
            f'<span style="font-size:14px;color:{_TEXT};">{left_html}</span>'
            f'<span style="font-size:12px;color:{_MUTED};font-family:{_MONO};'
            f'white-space:nowrap;">{_esc(right)}</span></div>')


def _muted_line(text: str) -> str:
    return (f'<div style="font-size:13px;color:{_MUTED};padding:4px 0;">'
            f"{_esc(text)}</div>")


def _facts_html(items: list[tuple[str, str]], *,
                padding: str = "8px 0") -> str:
    cells = "".join(
        '<div style="display:flex;flex-direction:column;gap:4px;min-width:0;">'
        '<span style="font-size:11px;letter-spacing:.06em;text-transform:uppercase;'
        f'color:{_MUTED};">{_esc(key)}</span>'
        f'<span style="font-size:13px;color:{_TEXT};font-family:{_MONO};'
        f'overflow-wrap:anywhere;">{_esc(value)}</span></div>'
        for key, value in items
    )
    return (f'<div style="display:flex;flex-wrap:wrap;gap:8px 24px;'
            f'padding:{padding};">{cells}</div>')


# ------------------------------------------------------------------- pipeline ---


def _pipeline_info() -> dict:
    cfg = load_config() or {}
    models = cfg.get("models") if isinstance(cfg.get("models"), dict) else {}
    stages: list[tuple[str, str]] = []
    for role in ("orchestrator", "translator", "reviewer", "repair"):
        entry = models.get(role)
        if isinstance(entry, str):
            model = entry.strip()
        elif isinstance(entry, dict):
            model = str(entry.get("model") or "").strip()
        else:
            model = ""
        if role == "repair" and not model:
            model = "auto (reviewer)"
        stages.append((role, model or "—"))
    try:
        entries, _meta = pool_entries(load_pool_raw())
    except Exception:
        entries = []
    now = time.time()
    healthy = sum(1 for e in entries if isinstance(e, dict)
                  and float(e.get("cooldown_until", 0) or 0) <= now)
    failover = ""
    try:
        active = load_failover_state().get("active") or {}
        if isinstance(active, dict) and str(active.get("provider") or ""):
            failover = str(active["provider"])
            if str(active.get("model") or ""):
                failover += ":" + str(active["model"])
    except Exception:
        failover = ""
    workers = cfg.get("parallel_workers")
    return {
        "stages": stages,
        "workers": workers if workers not in (None, "") else "—",
        "healthy": healthy,
        "pool_total": len(entries),
        "failover": failover,
    }


def _pipeline_html(info: dict) -> str:
    parts = []
    for idx, (role, model) in enumerate(info["stages"]):
        if idx:
            parts.append('<span style="color:#52525B;font-size:13px;'
                         'align-self:center;">→</span>')
        hot = role == "translator"
        border = _ACCENT if hot else _BORDER
        role_color = _ACCENT_SOFT if hot else _MUTED
        parts.append(
            f'<div style="flex:1 1 120px;min-width:0;background:{_SURFACE};'
            f'border:1px solid {border};border-radius:4px;padding:8px 12px;">'
            '<div style="font-size:11px;font-weight:600;letter-spacing:.06em;'
            f'text-transform:uppercase;color:{role_color};margin-bottom:4px;">'
            f"{_esc(role)}</div>"
            f'<div style="font-family:{_MONO};font-size:12px;color:{_TEXT};'
            f'overflow-wrap:anywhere;">{_esc(model)}</div></div>'
        )
    flow = ('<div style="display:flex;align-items:stretch;gap:8px;'
            f'flex-wrap:wrap;">{"".join(parts)}</div>')
    facts = [
        ("workers", str(info["workers"])),
        ("pool", f'{info["healthy"]}/{info["pool_total"]} healthy'),
    ]
    if info["failover"]:
        facts.append(("failover", info["failover"]))
    return flow + _facts_html(facts, padding="8px 0 0")


def _render_pipeline() -> None:
    st.markdown(_section_label("Pipeline"), unsafe_allow_html=True)
    st.markdown(_pipeline_html(_pipeline_info()), unsafe_allow_html=True)


# --------------------------------------------------------------------- status ---


def _status_hero(proj: dict, proj_dir: Path, vol: dict, pid: str, run: dict,
                 running: bool) -> None:
    """Primary run status (most prominent surface) plus start/stop controls."""
    title = str(proj.get("title") or pid)
    status = "Running" if running else "Idle"
    color = ui.STATUS_COLORS.get(status, _MUTED)
    if running:
        meta = f"pid {run.get('pid') or '—'} · via {run.get('via') or '—'}"
        detail = f"{_vol_label(vol)} · live run in progress"
        edge = _ACCENT
    else:
        meta = "no live run"
        detail = (f"{_vol_label(vol)} · no active run — Start / Resume runs "
                  "the project headless")
        edge = _BORDER
    hero = (
        f'<div style="background:{_SURFACE};border:1px solid {_BORDER};'
        f'border-left:3px solid {edge};border-radius:4px;padding:16px 20px;">'
        '<div style="display:flex;justify-content:space-between;align-items:center;'
        'gap:8px;margin-bottom:8px;"><div style="display:flex;align-items:center;'
        'gap:8px;"><span style="display:inline-block;width:8px;height:8px;'
        f'border-radius:50%;background:{color};"></span>'
        '<span style="font-size:12px;font-weight:600;letter-spacing:.08em;'
        f'text-transform:uppercase;color:{color};">{_esc(status)}</span></div>'
        f'<span style="font-size:12px;color:{_MUTED};font-family:{_MONO};">'
        f"{_esc(meta)}</span></div>"
        '<div style="font-size:22px;font-weight:600;line-height:1.25;'
        f'color:{_TEXT};margin-bottom:4px;">{_esc(title)}</div>'
        f'<div style="font-size:13px;color:{_MUTED};">{_esc(detail)}</div></div>'
    )
    hero_c, btn_c = st.columns([3.4, 1], gap="medium", vertical_alignment="top")
    with hero_c:
        st.markdown(hero, unsafe_allow_html=True)
    with btn_c:
        run_control_buttons(pid, proj_dir, running, "mon-start", "mon-stop",
                            primary_start=not running, stretch=True)
        st.caption("Live · auto-refresh 2 s" if running
                   else "Idle · no background polling.")


# -------------------------------------------------------------- live content ---


def _chapter_titles(vol: dict) -> dict[int, str]:
    titles: dict[int, str] = {}
    for ch in vol.get("chapters") or []:
        if not isinstance(ch, dict):
            continue
        try:
            number = int(ch.get("number", 0) or 0)
        except (TypeError, ValueError):
            continue
        if number:
            titles[number] = str(ch.get("title") or f"Chapter {number:03}")
    return titles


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


def _current_state_panel(proj_dir: Path, vol_no: int, vol: dict, *,
                         live: bool, right: str = "") -> None:
    st.markdown(_section_label("Current state", right), unsafe_allow_html=True)
    titles = _chapter_titles(vol)
    ch_c, vol_c = st.columns([1.35, 1], gap="large")
    with ch_c:
        st.markdown(_mini_label("Active chapter" if live else "Latest chapter"),
                    unsafe_allow_html=True)
        number, path = _active_chapter(proj_dir, vol_no)
        if number is None or path is None:
            st.markdown(
                _muted_line("Preparing — no translated chapter yet." if live
                            else "No translated chapter in this volume yet."),
                unsafe_allow_html=True)
        else:
            done_c, total_c = _chunk_progress(path)
            title = titles.get(number) or f"Chapter {number:03}"
            left = f"<b>ch {number:03}</b> — {_esc(title)}"
            if total_c:
                frac = min(max(done_c / total_c, 0.0), 1.0)
                meta = f"chunk {done_c}/{total_c} · {round(100 * frac)}%"
            else:
                frac = 0.0
                meta = f"{done_c} chunks committed"
            st.markdown(_progress_row(left, meta), unsafe_allow_html=True)
            if total_c:
                st.progress(frac)
    with vol_c:
        st.markdown(_mini_label("Volume progress"), unsafe_allow_html=True)
        try:
            done = int(vol.get("done", 0) or 0)
            total = int(vol.get("total", 0) or 0)
            needs = int(vol.get("needs_review", 0) or 0)
        except (TypeError, ValueError):
            done, total, needs = 0, 0, 0
        label = f"<b>Vol {vol_no:02}</b>"
        if total:
            frac = min(max(done / total, 0.0), 1.0)
            st.markdown(_progress_row(
                label, f"{done}/{total} translated · {round(100 * frac)}%"),
                unsafe_allow_html=True)
            st.progress(frac)
            summary = f"needs review {needs} · pending {max(total - done, 0)}"
        else:
            st.markdown(_progress_row(label, "no chapters"),
                        unsafe_allow_html=True)
            summary = "no chapters in this volume yet"
        st.markdown(_muted_line(summary), unsafe_allow_html=True)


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


def _render_preview(proj_dir: Path, vol_no: int, vol: dict, *,
                    live: bool) -> None:
    st.markdown(_mini_label("Live preview" if live else "Latest translation"),
                unsafe_allow_html=True)
    number, path = _active_chapter(proj_dir, vol_no)
    if number is None or path is None:
        ui.render_empty_state(
            ":material/hourglass_empty:" if live else ":material/description:",
            "Preparing" if live else "No preview yet",
            "No translated chunks yet — the worker has not written any." if live
            else "Translated chapters will appear here once a run starts.")
        return
    heading, body = _preview_text(path)
    title = heading.lstrip("#").strip() or _chapter_titles(vol).get(number) \
        or f"Chapter {number:03}"
    with st.container(height=360, border=False):
        st.markdown(f"#### {title}")
        st.markdown(body if body else "_No translated paragraphs yet._")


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


def _log_lines(pid: str) -> list[str]:
    """Last ~50 combined daemon + runner log lines (fragment preview + tools)."""
    lines = debug_tail(50) + [f"[runner] {l}" for l in
                              _tail_lines(_runner_log_path(pid), 50)]
    return lines[-50:]


def _render_log_panel(pid: str) -> None:
    st.markdown(_mini_label("Runner & debug log"), unsafe_allow_html=True)
    mode = str(st.session_state.get("mon-log-filter", "All") or "All")
    shown = _filter_lines(_log_lines(pid), mode)
    if shown:
        st.code("\n".join(shown), language="text", height=360,
                wrap_lines=True)
    else:
        ui.render_empty_state(
            ":material/terminal:", "No log lines yet",
            "Log output will appear here once the run writes.")


def _render_output(proj_dir: Path, pid: str, vol_no: int, vol: dict, *,
                   live: bool) -> None:
    st.markdown(_section_label("Live output" if live else "Output"),
                unsafe_allow_html=True)
    prev_c, log_c = st.columns([1.15, 1], gap="large")
    with prev_c:
        _render_preview(proj_dir, vol_no, vol, live=live)
    with log_c:
        _render_log_panel(pid)


@st.fragment(run_every=2)
def _live_fragment(proj_dir_s: str, pid: str, vol_no: int) -> None:
    """Auto-refreshing block — mounted ONLY while a run is live."""
    proj_dir = Path(proj_dir_s)
    try:
        vol = scan_volume(proj_dir / f"Vol_{vol_no:02}")
    except Exception:
        vol = {}
    _current_state_panel(proj_dir, vol_no, vol, live=True,
                         right=f"runtime {_runtime_str(proj_dir)}")
    _render_pipeline()
    _render_output(proj_dir, pid, vol_no, vol, live=True)


def _log_tools(pid: str) -> None:
    """Log filter + download + clear — full-app rerun, outside the fragment."""
    filter_c, dl_c, cl_c = st.columns([2.4, 1, 1], gap="small",
                                      vertical_alignment="center")
    with filter_c:
        mode = st.segmented_control(
            "Log filter",
            ("All", "Pipeline & Chunks", "Warnings & Errors"),
            default="All", key="mon-log-filter",
            label_visibility="collapsed",
            help="Filter the combined runner and debug log.")
    lines = _filter_lines(_log_lines(pid), mode or "All")
    with dl_c:
        st.download_button("Download log", data="\n".join(lines),
                           file_name=f"shoya-{pid}.log",
                           mime="text/plain", key="mon-log-dl",
                           width="stretch")
    with cl_c:
        if st.button("Clear runner log", icon=":material/delete:",
                     key="mon-log-clear", width="stretch"):
            try:
                _runner_log_path(pid).write_text("", encoding="utf-8")
            except OSError as exc:
                st.warning(f"clear failed: {exc}")
            else:
                bust_and_rerun("runner log cleared", icon=":material/delete:")


def _diagnostics(proj: dict, proj_dir: Path, pid: str) -> None:
    with st.expander("Diagnose", icon=":material/info:"):
        state = run_state(proj_dir)
        cp = session_checkpoint(proj_dir)
        st.markdown(
            f"- Run state: running `{state.get('running')}` · "
            f"pid `{state.get('pid')}` · via `{state.get('via')}`")
        st.markdown(f"- Lock: `{proj_dir / '.honya.lock'}`")
        st.markdown(f"- Runner log: `{_runner_log_path(pid)}`")
        st.markdown(f"- Debug log: `{honya_config_dir() / 'debug.log'}`")
        st.markdown(f"- {watchdog_line(proj)}")
        failover = load_failover_state()
        active = failover.get("active") or {}
        if isinstance(active, dict) and active.get("provider"):
            name = str(active.get("provider"))
            if active.get("model"):
                name += ":" + str(active.get("model"))
            reason = str(failover.get("reason") or "—").replace("`", "'")[:200]
            st.markdown(f"- Serving: `{name}` — {reason}")
        else:
            st.markdown("- Serving: no failover yet")
        if cp:
            st.markdown("**Session checkpoint**")
            st.json(cp, expanded=False)
        else:
            st.caption("No session checkpoint for this project.")


def render(shelf: Path) -> None:
    head_l, head_r = st.columns([5, 1], gap="small",
                                vertical_alignment="bottom")
    with head_l:
        st.header(":material/monitoring: Monitor")
    with head_r:
        if st.button("Refresh", icon=":material/refresh:", key="mon-refresh",
                     width="stretch",
                     help="Re-scan shelf, run state, logs and configuration."):
            bust_and_rerun()
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects on this shelf.")
        return
    by_label = {f"{p.get('title') or p.get('id')} ({p.get('id')})": p
                for p in projects}
    labels = list(by_label)
    if "mon-proj" not in st.session_state:
        pick = st.session_state.get("_monitor_pick")
        for label in labels:
            if by_label[label].get("dir") == pick:
                st.session_state["mon-proj"] = label
                break
    sel_c, vol_c = st.columns([2, 1])
    with sel_c:
        proj = by_label[st.selectbox("Project", labels, key="mon-proj")]
    st.session_state["_monitor_pick"] = proj.get("dir")
    proj_dir = Path(proj.get("dir", ""))
    pid = proj.get("id", "?")
    vols = proj.get("volumes") or []
    vol_labels = {_vol_label(v): v for v in vols}
    with vol_c:
        vol = vol_labels[st.selectbox("Volume", list(vol_labels),
                                      key="mon-vol")] if vol_labels else None
    if vol is None:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    vol_no = int(vol.get("number", 0) or 0)

    run = proj.get("run") or {}
    running = bool(run.get("running"))
    _status_hero(proj, proj_dir, vol, pid, run, running)
    if running:
        cp = session_checkpoint(proj_dir) or {}
        if cp.get("vol") not in (None, vol_no):
            st.caption(f"Worker is on vol `{cp.get('vol')}` — "
                       f"showing Vol {vol_no:02} here.")
        _live_fragment(str(proj_dir), pid, vol_no)
        if not run_state(proj_dir).get("running"):
            st.info("Run finished — idle, auto-refresh stopped.")
            if st.button("Back to idle view", icon=":material/refresh:",
                         key="mon-idle-back"):
                bust_and_rerun()
        _log_tools(pid)
    else:
        _current_state_panel(proj_dir, vol_no, vol, live=False)
        _render_pipeline()
        _render_output(proj_dir, pid, vol_no, vol, live=False)
        _log_tools(pid)
    _diagnostics(proj, proj_dir, pid)
