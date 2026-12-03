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
