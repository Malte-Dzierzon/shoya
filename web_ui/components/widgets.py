"""Small presentational helpers: badges, progress, live status.

The only auto-refresh in the whole UI lives here (`live_status_widget`): an
`st.fragment(run_every="6s")` that is *called* exclusively when an active run
was detected, so idle pages never poll.
"""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from .fs import debug_tail, run_state

STATUS_ICON = {"Running": "🟢", "Idle": "⚪", "NeedsReview": "🟡"}


def status_badge(proj: dict) -> str:
    if proj["run"]["running"]:
        return "🟢 Running"
    if proj["needs_review"] or proj["total"] == 0 and proj["volumes"]:
        return "🟡 NeedsReview" if proj["needs_review"] else "⚪ Idle"
    return "⚪ Idle"


def progress_line(proj: dict) -> str:
    return f"{proj['done']} / {proj['total']} chapters"


def render_progress(proj: dict) -> None:
    total = max(proj["total"], 1)
    st.progress(proj["done"] / total, text=progress_line(proj))


def watchdog_line(proj: dict) -> str:
    wd = proj.get("watchdog")
    if not isinstance(wd, dict) or not wd:
        return "watchdog: —"
    for key in ("status", "state", "healthy", "last_check", "last_run", "updated_at"):
        if wd.get(key) is not None:
            return f"watchdog: {wd[key]}"
    return "watchdog: ok"


def render_run_actions(proj: dict, key_prefix: str, bilingual_default: bool = False) -> None:
    """Start / Stop / EPUB-export row for one project card."""
    from . import actions

    running = proj["run"]["running"]
    cols = st.columns(3)
    with cols[0]:
        if running:
            st.button("⏹ Stop", key=f"{key_prefix}-stop", disabled=not running,
                      on_click=_stop, args=(proj["dir"],))
        else:
            st.button("▶ Start / Resume headless", key=f"{key_prefix}-start",
                      on_click=_start, args=(proj["dir"],))
    with cols[1]:
        bilingual = st.toggle("bilingual", value=bilingual_default, key=f"{key_prefix}-bi")
        st.button("📦 EPUB Export", key=f"{key_prefix}-epub",
                  on_click=_export, args=(proj["dir"], None, bilingual))
    with cols[2]:
        if not actions.binary_available():
            st.caption("`honya` CLI not on PATH — actions print the command instead.")
        if running:
            st.caption(f"pid {proj['run']['pid']} via {proj['run']['via']}")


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


# ------------------------------------------------------- live-only refresh ---

try:
    _fragment = st.fragment(run_every="6s")
except TypeError:  # older Streamlit without run_every
    _fragment = st.fragment  # type: ignore[assignment]


@_fragment
def live_status_widget(proj_dir: str) -> None:
    """Auto-refreshing run snapshot. Call ONLY when a live run is detected."""
    from . import fs

    proj_dir_p = Path(proj_dir)
    state = run_state(proj_dir_p)
    cp = fs.session_checkpoint(proj_dir_p) or {}
    vol = cp.get("vol", "?")
    chapters = cp.get("chapters", [])
    st.markdown(f"**Live** — pid `{state['pid']}` · vol `{vol}` · "
                f"queue `{len(chapters)} ch`")
    lines = debug_tail()
    st.code("\n".join(lines) if lines else "(debug.log empty)", language="text")
    # The run mutates the tree: drop the shelf snapshot so next render
    # re-scans. File caches are mtime-keyed, so unchanged files stay cached.
    fs.bust_scan_cache()
