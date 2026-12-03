"""Project & Live monitor: volumes, chapters, live tail, requeue, translate."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.actions import export_epub, requeue_chapter, start_headless, stop_run
from components.fs import debug_tail, shelf_projects, session_checkpoint
from components.runner import (
    enqueue_run,
    pop_next_run,
    queued_runs,
    requeue_needs_review,
    start_run,
)
from components.widgets import live_status_widget, render_progress

_PILL_COLORS = {
    "Done": ("#166534", "#4ade80"),
    "NeedsReview": ("#78350f", "#fbbf24"),
    "Running": ("#155e75", "#38bdf8"),
    "Pending": ("#1e293b", "#93c5fd"),
    "Partial": ("#1e293b", "#93c5fd"),
    "Skipped": ("#27272a", "#a1a1aa"),
}
_PILL_ICONS = {
    "Done": ":material/check_circle:",
    "NeedsReview": ":material/warning:",
    "Running": ":material/sync:",
    "Pending": ":material/schedule:",
    "Partial": ":material/sync:",
    "Skipped": ":material/skip_next:",
}


def _pill(status: str) -> str:
    """Colored status pill with matching `:material/` icon."""
    bg, fg = _PILL_COLORS.get(status, _PILL_COLORS["Pending"])
    icon = _PILL_ICONS.get(status, ":material/help:")
    return (f"{icon} <span style=\"background:{bg};color:{fg};"
            f"border:1px solid {fg};border-radius:999px;padding:1px 12px;"
            f"font-weight:600;white-space:nowrap;\">{status}</span>")


def _project_pill(proj: dict) -> str:
    run = proj.get("run") or {}
    if run.get("running"):
        return _pill("Running")
    if proj.get("needs_review"):
        return _pill("NeedsReview")
    if (proj.get("total") or 0) > 0 and (proj.get("done") or 0) >= (proj.get("total") or 0):
        return _pill("Done")
    return _pill("Pending")


def _vol_label(vol: dict) -> str:
    label = vol.get("label") or vol.get("title") or vol.get("name") or "-"
    return f"Vol {vol.get('number', 0):02} — {label}"


def render(shelf: Path) -> None:
    st.header(":material/monitoring: Project & Monitor")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return
    by_label = {f"{p.get('title') or p.get('id') } ({p.get('id')})": p for p in projects}
    labels = list(by_label)
    default_idx = 0
    if "mon-proj" not in st.session_state:
        pick = st.session_state.get("_monitor_pick")
        for idx, label in enumerate(labels):
            if by_label[label].get("dir") == pick:
                default_idx = idx
                break
    proj = by_label[st.selectbox("Project", labels, index=default_idx, key="mon-proj")]
    proj_dir = Path(proj.get("dir", ""))
    pid = proj.get("id", "?")

    st.markdown(_project_pill(proj), unsafe_allow_html=True)
    render_progress(proj)
    run = proj.get("run") or {}
    if run.get("running"):
        st.markdown(f"**Live run** — pid `{run.get('pid')}` via `{run.get('via')}`")
        live_status_widget(proj.get("dir", ""))

    vols = proj.get("volumes") or []
    if not vols:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    vol_labels = {_vol_label(v): v for v in vols}
    vol = vol_labels[st.selectbox("Volume", list(vol_labels), key="mon-vol")]
    vol_no = int(vol.get("number", 0) or 0)
    st.caption(f"Done {vol.get('done', 0)} / {vol.get('total', 0)} "
               f"· NeedsReview {vol.get('needs_review', 0)}")

    running = bool(run.get("running"))
    cols = st.columns(4)
    with cols[0]:
        if st.button("Start / Resume Project", icon=":material/play_arrow:",
                      key="mon-start", disabled=running, use_container_width=True):
            ok, msg = start_headless(proj_dir)
            (st.success if ok else st.warning)(msg)
            if ok:
                st.rerun()
    with cols[1]:
        if st.button("Translate Selected Volume", icon=":material/translate:",
                      key="mon-vol-run", disabled=running, use_container_width=True):
            ok, msg = start_run(pid, proj_dir, volume=vol_no)
            (st.success if ok else st.warning)(msg)
            if ok:
                st.rerun()
    with cols[2]:
        if st.button("Requeue All NeedsReview", icon=":material/restart_alt:",
                      key="mon-req-all", use_container_width=True):
            done, msg = requeue_needs_review(proj_dir, vol)
            (st.success if done else st.warning)(msg)
            if done:
                st.rerun()
    with cols[3]:
        if st.button("Stop", icon=":material/stop:", key="mon-stop",
                      disabled=not running, use_container_width=True):
            ok, msg = stop_run(proj_dir)
            (st.success if ok else st.warning)(msg)
            if ok:
                st.rerun()

    _queue_box(pid, proj_dir, running)
    _chapter_table(proj, proj_dir, vol)
    _export_box(proj_dir, vol)
    _debug_box(proj, proj_dir)


def _queue_box(pid: str, proj_dir: Path, running: bool) -> None:
    mine = [e for e in queued_runs()
            if isinstance(e, dict) and e.get("project_id") == pid]
    if not mine:
        return
    with st.expander(f"Queued chapters ({len(mine)})", icon=":material/queue:"):
        for entry in mine:
            st.caption(f"Vol {entry.get('volume', 0):02} · ch {entry.get('chapter', 0):03}")
        if st.button("Start next queued", icon=":material/play_arrow:",
                      key="mon-queue-next", disabled=running):
            entry = pop_next_run(pid)
            if entry is not None:
                ok, msg = start_run(pid, proj_dir, volume=entry.get("volume"),
                                    chapter=entry.get("chapter"))
                (st.success if ok else st.warning)(msg)
                if ok:
                    st.rerun()


def _chapter_table(proj: dict, proj_dir: Path, vol: dict) -> None:
    vol_no = int(vol.get("number", 0) or 0)
    running = bool((proj.get("run") or {}).get("running"))
    st.markdown(f"#### Vol {vol_no:02} chapters")
    header = st.columns([1, 3, 2, 1, 5])
    for col, name in zip(header, ["Ch", "Title", "Status", "Tr.", "Action"]):
        col.markdown(f"**{name}**")
    for ch in vol.get("chapters") or []:
        number = int(ch.get("number", 0) or 0)
        row = st.columns([1, 3, 2, 1, 5])
        row[0].write(f"{number:03}")
        row[1].write(ch.get("title", "") or f"Chapter {number:03}")
        row[2].markdown(_pill(ch.get("status", "Pending")), unsafe_allow_html=True)
        row[3].write("Yes" if ch.get("has_translated") else "—")
        btns = row[4].columns(3)
        if ch.get("has_translated") and btns[0].button(
                "Requeue", icon=":material/restart_alt:",
                key=f"req-{vol_no}-{number}"):
            ok, msg = requeue_chapter(proj_dir / f"Vol_{vol_no:02}", number)
            (st.success if ok else st.warning)(msg)
            if ok:
                st.rerun()
        if btns[1].button("Translate", icon=":material/play_arrow:",
                           key=f"tr-{vol_no}-{number}"):
            if running:
                length = enqueue_run(proj.get("id", "?"), proj_dir, vol_no, number)
                st.warning(f"run live — ch_{number:03}.md queued (position {length})")
            else:
                ok, msg = start_run(proj.get("id", "?"), proj_dir,
                                    volume=vol_no, chapter=number)
                (st.success if ok else st.warning)(msg)
                if ok:
                    st.rerun()
        if btns[2].button("Reader", icon=":material/menu_book:",
                           key=f"rd-{vol_no}-{number}"):
            _open_reader(proj, vol_no, ch)


def _open_reader(proj: dict, vol_no: int, ch: dict) -> None:
    if ch.get("status") == "NeedsReview":
        number = int(ch.get("number", 0) or 0)
        title = (ch.get("title") or "")[:40]
        st.session_state["qa-pick"] = (
            f"{proj.get('id')} · Vol {vol_no:02} · ch {number:03} — {title}")
    pages = st.session_state.get("_pages") or {}
    if pages.get("qa") is not None:
        st.switch_page(pages["qa"])
    else:
        st.warning("QA & Reader page is not registered")


def _export_box(proj_dir: Path, vol: dict) -> None:
    with st.expander("Export this volume", icon=":material/download:"):
        bilingual = st.toggle("bilingual", value=True, key="mon-bi")
        if st.button("Export EPUB", icon=":material/download:", key="mon-export"):
            ok, msg = export_epub(proj_dir, vol.get("number"), bilingual)
            (st.success if ok else st.warning)(msg)


def _debug_box(proj: dict, proj_dir: Path) -> None:
    with st.expander("Live Log & Worker Activity", icon=":material/receipt_long:"):
        run = proj.get("run") or {}
        if run.get("running"):
            state = session_checkpoint(proj_dir) or {}
            st.markdown(f"Worker live — pid `{run.get('pid')}` via `{run.get('via')}` "
                        f"· vol `{state.get('volume', '?')}` "
                        f"· queue `{len(state.get('chapters', []) or [])} ch`")
        else:
            st.caption("Worker idle — no live run.")
        lines = debug_tail(30)
        st.code("\n".join(lines) if lines else "(empty)", language="text")
