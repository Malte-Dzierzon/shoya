"""Small presentational widgets: badges, progress, run actions, live tail."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from . import ui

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
    frac = (done / total) if total else 0.0
    st.progress(min(max(frac, 0.0), 1.0))
    ui.render_meta_pills([
        ("Done", str(done)),
        ("NeedsReview", str(proj.get("needs_review", 0) or 0)),
        ("Total", str(total)),
    ])


def progress_line(proj: dict) -> str:
    return (f"Done {proj.get('done', 0) or 0} · "
            f"NeedsReview {proj.get('needs_review', 0) or 0} · "
            f"Total {proj.get('total', 0) or 0}")


def watchdog_line(proj: dict) -> str:
    # NOTE: the "watchdog: —" idle sentinel is kept on purpose:
    # views/overview.py hides it via `if "—" not in wd` (out of scope here).
    # The raw-dict dump is gone: unknown shapes report a plain status word.
    wd = proj.get("watchdog")
    if not isinstance(wd, dict) or not wd:
        return "watchdog: —"
    for key in ("status", "state", "healthy", "last_check", "last_run", "updated_at"):
        if wd.get(key) is not None:
            return f"watchdog: {wd[key]}"
    return "watchdog: active"


@st.fragment(run_every=6)
def live_status_widget(proj_dir: str) -> None:
    """Auto-refreshing fragment; mounted only while a run is live."""
    from .fs import debug_tail, read_lock_pid, session_checkpoint

    pid = read_lock_pid(Path(proj_dir))
    if not pid:
        ui.render_empty_state(":material/schedule:", "No live run",
                              "Start the worker to see live status here.")
        return
    state = session_checkpoint(Path(proj_dir))
    vol = (state or {}).get("vol", "?")
    chapters = (state or {}).get("chapters", [])
    ui.render_status_badge("Running")
    ui.render_meta_pills([("pid", str(pid)), ("vol", str(vol)),
                          ("queue", f"{len(chapters)} ch")])
    lines = debug_tail(12)
    if lines:
        st.code("\n".join(lines), language="text")
    else:
        ui.render_empty_state(":material/inbox:", "No log lines yet",
                              "Waiting for the worker to emit output.")
    if st.button("Re-scan now", icon=":material/refresh:",
                 key=f"live-rescan-{Path(proj_dir).name}",
                 width="stretch"):
        from .fs import bust_and_rerun

        bust_and_rerun()


def run_control_buttons(pid: str, proj_dir: Path, running: bool, start_key: str,
                        stop_key: str, *, primary_start: bool = False,
                        stretch: bool = False) -> None:
    """Start/Stop run pair shared by Monitor + Overview (same logic, own keys/chrome)."""
    from .actions import stop_run
    from .fs import bust_and_rerun
    from .runner import start_run

    # Stop is a destructive action: scoped to this button's key wrapper.
    ui.apply_button_variant(stop_key, "danger")

    start_kwargs: dict = {"icon": ":material/play_arrow:", "key": start_key,
                          "disabled": running}
    if primary_start:
        start_kwargs["type"] = "primary"
    stop_kwargs: dict = {"icon": ":material/stop:", "key": stop_key,
                         "disabled": not running}

    def _on_start() -> None:
        ok, msg = start_run(pid, proj_dir)
        if ok:
            bust_and_rerun(msg, icon=":material/play_arrow:")
        else:
            st.warning(msg)

    def _on_stop() -> None:
        ok, msg = stop_run(proj_dir)
        if ok:
            st.toast(msg, icon=":material/stop:")
            st.rerun()
        else:
            st.warning(msg)

    if stretch:
        start_kwargs["width"] = "stretch"
        stop_kwargs["width"] = "stretch"
        if st.button("Start / Resume", **start_kwargs):
            _on_start()
        if st.button("Stop", **stop_kwargs):
            _on_stop()
        return
    btn_c1, btn_c2 = st.columns(2, gap="small")
    with btn_c1:
        if st.button("Start / Resume", **start_kwargs):
            _on_start()
    with btn_c2:
        if st.button("Stop", **stop_kwargs):
            _on_stop()
