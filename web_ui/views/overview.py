"""Books & Projects overview: card grid with cover, progress, actions."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.fs import find_cover, shelf_projects
from components.widgets import live_status_widget, render_progress, render_run_actions, status_badge, watchdog_line


def render(shelf: Path) -> None:
    st.header("📚 Books & Projects")
    projects = shelf_projects(shelf)
    if not projects:
        st.info(f"No projects found under `{shelf}` (a project is a directory containing `PROJECT.md`).")
        return

    st.caption(f"{len(projects)} project(s) · idle pages never poll — live refresh only on Running cards")
    cols = st.columns(2)
    for i, proj in enumerate(projects):
        with cols[i % 2]:
            with st.container(border=True):
                _card(proj)


def _card(proj: dict) -> None:
    head, body = st.columns([1, 2])
    with head:
        cover = find_cover(Path(proj["dir"]))
        if cover:
            st.image(str(cover), use_column_width=True)
        st.markdown(f"**{proj['title']}**")
        st.caption(f"`{proj['id']}` · {proj['direction']}")
    with body:
        st.markdown(f"### {status_badge(proj)}")
        render_progress(proj)
        st.caption(f"🤖 {proj['model']} · {watchdog_line(proj)}")
        if proj["volumes"]:
            vols = ", ".join(f"Vol {v['number']:02} ({v['done']}/{v['prose_total']})" for v in proj["volumes"])
            st.caption(f"📖 {vols}")
    render_run_actions(proj, key_prefix=f"ov-{proj['id']}")
    # Live fragment ONLY while this project actually has a live run.
    if proj["run"]["running"]:
        with st.expander("🔴 Live status (auto-refresh 6s)", expanded=True):
            live_status_widget(proj["dir"])
