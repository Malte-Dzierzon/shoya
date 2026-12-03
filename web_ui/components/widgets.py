"""Small presentational widgets: badges, progress, run actions, live tail."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

STATUS_ICON = {"Running": ":material/sync:", "Idle": ":material/schedule:",
               "NeedsReview": ":material/warning:", "Done": ":material/check_circle:"}


def status_badge(proj: dict) -> str:
    run = proj.get("run") or {}
    if run.get("running"):
        return f"{STATUS_ICON['Running']} Running"
    if proj.get("needs_review"):
        return f"{STATUS_ICON['NeedsReview']} NeedsReview"
    if (proj.get("total") or 0) > 0 and (proj.get("done") or 0) >= (proj.get("total") or 0):
        return f"{STATUS_ICON['Done']} Done"
    return f"{STATUS_ICON['Idle']} Idle"


def render_progress(proj: dict) -> None:
    done = proj.get("done", 0) or 0
    total = proj.get("total", 0) or 0
    needs = proj.get("needs_review", 0) or 0
    frac = (done / total) if total else 0.0
    st.progress(min(max(frac, 0.0), 1.0))
    st.caption(f"Done {done} · NeedsReview {needs} · Total {total}")


def progress_line(proj: dict) -> str:
    return (f"Done {proj.get('done', 0) or 0} · "
            f"NeedsReview {proj.get('needs_review', 0) or 0} · "
            f"Total {proj.get('total', 0) or 0}")


def watchdog_line(proj: dict) -> str:
    wd = proj.get("watchdog")
    if not isinstance(wd, dict) or not wd:
        return "watchdog: —"
    for key in ("status", "state", "healthy", "last_check", "last_run", "updated_at"):
        if wd.get(key) is not None:
            return f"watchdog: {wd[key]}"
    return f"watchdog: {wd}"


def render_run_actions(proj: dict, key_prefix: str, bilingual_default: bool = True) -> None:
    from . import actions

    run = proj.get("run") or {}
    running = bool(run.get("running"))
    cols = st.columns([1, 1, 1])
    with cols[0]:
        if st.button("Stop", icon=":material/stop:", key=f"{key_prefix}-stop",
                      disabled=not running, use_container_width=True):
            _stop(proj.get("dir", ""))
            st.rerun()
    with cols[1]:
        if st.button("Start / Resume", icon=":material/play_arrow:",
                      key=f"{key_prefix}-start", disabled=running,
                      use_container_width=True):
            _start(proj.get("dir", ""))
            st.rerun()
    with cols[2]:
        bilingual = st.toggle("bilingual", value=bilingual_default, key=f"{key_prefix}-bi")
        if st.button("Export EPUB", icon=":material/download:",
                      key=f"{key_prefix}-epub", use_container_width=True):
            ok, msg = actions.export_epub(Path(proj.get("dir", "")), None, bilingual)
            (st.success if ok else st.warning)(msg)


def _start(proj_dir: str) -> None:
    from . import actions

    ok, msg = actions.start_headless(Path(proj_dir))
    (st.success if ok else st.warning)(msg)


def _stop(proj_dir: str) -> None:
    from . import actions

    ok, msg = actions.stop_run(Path(proj_dir))
    (st.success if ok else st.warning)(msg)


def _export(proj_dir: str, volume: int | None, bilingual: bool) -> None:
    from . import actions

    ok, msg = actions.export_epub(Path(proj_dir), volume, bilingual)
    (st.success if ok else st.warning)(msg)


@st.fragment(run_every=6)
def live_status_widget(proj_dir: str) -> None:
    """Auto-refreshing fragment; mounted only while a run is live."""
    from .fs import debug_tail, read_lock_pid, session_checkpoint

    pid = read_lock_pid(Path(proj_dir))
    state = session_checkpoint(Path(proj_dir))
    vol = (state or {}).get("volume", "?")
    chapters = (state or {}).get("chapters", [])
    st.markdown(f"**Live** — pid `{pid}` · vol `{vol}` · "
                f"queue `{len(chapters)} ch`")
    lines = debug_tail(12)
    st.code("\n".join(lines) if lines else "(empty)", language="text")
    if st.button("Re-scan now", icon=":material/refresh:",
                 key=f"live-rescan-{Path(proj_dir).name}"):
        from .fs import bust_scan_cache

        bust_scan_cache()
        st.rerun()
