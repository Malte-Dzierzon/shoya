"""Project & Live monitor: volumes, chapters, live tail, requeue."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.actions import export_epub, requeue_chapter, start_headless, stop_run
from components.fs import debug_tail, shelf_projects
from components.widgets import live_status_widget, render_progress, status_badge

STATUS_ICON = {"Pending": ":material/schedule:", "Partial": ":material/sync:",
               "Done": ":material/check_circle:", "NeedsReview": ":material/warning:",
               "Skipped": ":material/skip_next:"}


def _vol_label(vol: dict) -> str:
    label = vol.get("label") or vol.get("title") or vol.get("name") or "-"
    return f"Vol {vol.get('number', 0):02} — {label}"


def render(shelf: Path) -> None:
    st.header(":material/monitoring: Project & Live Monitor")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return
    by_id = {f"{p.get('title') or p.get('id') } ({p.get('id')})": p for p in projects}
    proj = by_id[st.selectbox("Project", list(by_id), key="mon-proj")]

    st.markdown(status_badge(proj))
    render_progress(proj)
    run = proj.get("run") or {}
    if run.get("running"):
        st.markdown(f"**Live run** — pid `{run.get('pid')}` via `{run.get('via')}`")
        live_status_widget(proj.get("dir", ""))
    cols = st.columns(2)
    with cols[0]:
        if st.button("Start / Resume headless", icon=":material/play_arrow:",
                      key="mon-start", disabled=bool(run.get("running"))):
            ok, msg = start_headless(Path(proj.get("dir", "")))
            (st.success if ok else st.warning)(msg)
    with cols[1]:
        if st.button("Stop", icon=":material/stop:", key="mon-stop",
                      disabled=not run.get("running")):
            ok, msg = stop_run(Path(proj.get("dir", "")))
            (st.success if ok else st.warning)(msg)

    vols = proj.get("volumes") or []
    if not vols:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    labels = {_vol_label(v): v for v in vols}
    default = _vol_label(vols[0])
    vol = labels[st.selectbox("Volume", list(labels), key="mon-vol",
                              index=list(labels).index(default))]
    st.caption(f"Done {vol.get('done', 0)} / {vol.get('total', 0)} "
               f"· NeedsReview {vol.get('needs_review', 0)}")
    _chapter_table(Path(proj.get("dir", "")), vol)
    _export_box(Path(proj.get("dir", "")), vol)
    _debug_box()


def _chapter_table(proj_dir: Path, vol: dict) -> None:
    st.markdown(f"#### Vol {vol.get('number', 0):02} chapters")
    header = st.columns([1, 3, 2, 2, 2])
    for col, name in zip(header, ["Ch", "Title", "Status", "Translated", "Action"]):
        col.markdown(f"**{name}**")
    for ch in vol.get("chapters") or []:
        row = st.columns([1, 3, 2, 2, 2])
        number = ch.get("number", 0)
        row[0].write(f"{number:03}")
        row[1].write(ch.get("title", "") or f"Chapter {number:03}")
        status = ch.get("status", "Pending")
        row[2].markdown(f"{STATUS_ICON.get(status, ':material/help:')} {status}")
        row[3].write("Yes" if ch.get("has_translated") else "—")
        if ch.get("has_translated") and row[4].button("Requeue",
                                                     icon=":material/restart_alt:",
                                                     key=f"req-{vol.get('number', 0)}-{number}"):
            ok, msg = requeue_chapter(proj_dir / f"Vol_{vol.get('number', 0):02}", number)
            (st.success if ok else st.warning)(msg)


def _export_box(proj_dir: Path, vol: dict) -> None:
    with st.expander("Export this volume", icon=":material/download:"):
        bilingual = st.toggle("bilingual", value=True, key="mon-bi")
        if st.button("Export EPUB", icon=":material/download:", key="mon-export"):
            ok, msg = export_epub(proj_dir, vol.get("number"), bilingual)
            (st.success if ok else st.warning)(msg)


def _debug_box() -> None:
    with st.expander("debug.log (compact tail)", icon=":material/receipt_long:"):
        lines = debug_tail(40)
        st.code("\n".join(lines) if lines else "(empty)", language="text")
