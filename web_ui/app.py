"""Streamlit entrypoint: sidebar nav, shelf persistence, zero idle overhead."""

from __future__ import annotations

import os
from pathlib import Path

import streamlit as st

from components.fs import bust_scan_cache, resolve_shelf
from views import lexicon, monitor, overview, qa, settings

st.set_page_config(page_title="honya", layout="wide")


def _shelf_str() -> str:
    qp = st.query_params
    default = os.environ.get("HONYA_SHELF", str(Path.cwd()))
    if "shelf" not in st.session_state:
        st.session_state["shelf"] = qp.get("shelf", default)
    return str(st.session_state["shelf"])


def _overview_page() -> None:
    overview.render(Path(_shelf_str()))


def _monitor_page() -> None:
    monitor.render(Path(_shelf_str()))


def _lexicon_page() -> None:
    lexicon.render(Path(_shelf_str()))


def _qa_page() -> None:
    qa.render(Path(_shelf_str()))


def _settings_page() -> None:
    settings.render(Path(_shelf_str()))


pg_overview = st.Page(_overview_page, title="Overview", icon=":material/library_books:",
                      url_path="overview")
pg_monitor = st.Page(_monitor_page, title="Monitor", icon=":material/monitoring:",
                     url_path="monitor")
pg_lexicon = st.Page(_lexicon_page, title="Lexicon", icon=":material/dictionary:",
                     url_path="lexicon")
pg_qa = st.Page(_qa_page, title="QA & Reader", icon=":material/fact_check:",
                url_path="qa")
pg_settings = st.Page(_settings_page, title="Settings", icon=":material/tune:",
                      url_path="settings")

st.session_state["_pages"] = {"monitor": pg_monitor, "overview": pg_overview}

st.sidebar.markdown("# :material/auto_stories: honya")

shelf = st.sidebar.text_input("Shelf directory", value=_shelf_str(), key="shelf-input")
if shelf != st.session_state["shelf"]:
    st.session_state["shelf"] = shelf
    st.query_params["shelf"] = shelf

if st.sidebar.button("Rescan", icon=":material/refresh:", key="rescan"):
    bust_scan_cache()
    st.rerun()

resolved = resolve_shelf(st.session_state["shelf"])
st.sidebar.caption(f"Shelf: `{resolved}`")

nav = st.navigation([pg_overview, pg_monitor, pg_lexicon, pg_qa, pg_settings],
                    position="sidebar")
nav.run()
