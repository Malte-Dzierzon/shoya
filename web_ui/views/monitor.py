"""Project & Live monitor: volumes, chapters, live tail, requeue."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.actions import export_epub, requeue_chapter, start_headless, stop_run
from components.fs import debug_tail, shelf_projects
from components.widgets import live_status_widget, render_progress, status_badge

STATUS_DOT = {"Pending": "⚪", "Partial": "🔵", "Done": "🟢", "NeedsReview": "🟡", "Skipped": "⏭"}


def render(shelf: Path) -> None:
    st.header("🛰 Project & Live Monitor")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return

    proj = _pick_project(projects)
    st.subheader(f"{proj['title']} — {status_badge(proj)}")
    render_progress(proj)

    if proj["run"]["running"]:
        with st.container(border=True):
            st.markdown(f"🔴 **Live run** — pid `{proj['run']['pid']}` via {proj['run']['via']}")
            live_status_widget(proj["dir"])
    else:
        c1, c2 = st.columns(2)
        with c1:
            if st.button("▶ Start / Resume headless", key="mon-start"):
                ok, msg = start_headless(Path(proj["dir"]))
                (st.success if ok else st.warning)(msg)
        with c2:
            if st.button("⏹ Stop", key="mon-stop"):
                ok, msg = stop_run(Path(proj["dir"]))
                (st.success if ok else st.warning)(msg)

    vols = proj["volumes"]
    if not vols:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    labels = {f"Vol {v['number']:02} — {v['label'] or '—'} ({v['done']}/{v['prose_total']})": v for v in vols}
    vol = vols[0] if len(vols) == 1 else labels[st.selectbox("Volume", list(labels), key="mon-vol")]

    _chapter_table(Path(proj["dir"]), vol)
    _debug_box()


def _pick_project(projects: list[dict]) -> dict:
    if len(projects) == 1:
        return projects[0]
    by_id = {f"{p['title']} ({p['id']})": p for p in projects}
    return by_id[st.selectbox("Project", list(by_id), key="mon-proj")]


def _chapter_table(proj_dir: Path, vol: dict) -> None:
    st.markdown(f"#### Vol {vol['number']:02} chapters")
    header = st.columns([1, 3, 2, 2, 2])
    for col, name in zip(header, ["Ch", "Title", "Status", "Translated", "Action"]):
        col.markdown(f"**{name}**")
    for ch in vol["chapters"]:
        row = st.columns([1, 3, 2, 2, 2])
        row[0].write(f"{ch['number']:03}")
        row[1].write(ch["title"][:48])
        row[2].write(f"{STATUS_DOT.get(ch['status'], '?')} {ch['status']}")
        row[3].write("yes" if ch["has_translated"] else "—")
        with row[4]:
            if ch["has_translated"] and st.button("↩ Requeue", key=f"req-{vol['number']}-{ch['number']}"):
                ok, msg = requeue_chapter(proj_dir / f"Vol_{vol['number']:02}", ch["number"])
                (st.success if ok else st.warning)(msg)

    with st.expander("📦 Export this volume"):
        bilingual = st.toggle("bilingual EPUB", value=False, key="mon-bi")
        if st.button("Export volume EPUB", key="mon-epub"):
            ok, msg = export_epub(proj_dir, vol["number"], bilingual)
            (st.success if ok else st.warning)(msg)


def _debug_box() -> None:
    with st.expander("🧾 debug.log (compact tail)", expanded=False):
        lines = debug_tail(40)
        st.code("\n".join(lines) if lines else "(empty)", language="text")
