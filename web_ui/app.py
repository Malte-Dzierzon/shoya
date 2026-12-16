"""Streamlit entrypoint: sidebar nav, shelf persistence, zero idle overhead."""

from __future__ import annotations

import os
import time
from pathlib import Path

import streamlit as st

from components import ui
from components.config_store import load_pool_raw, pool_entries
from components.fs import bust_and_rerun, resolve_shelf, shelf_projects
from views import lexicon, monitor, overview, qa, settings

st.set_page_config(page_title="shoya", layout="wide")

ui.inject_global_css()


def _shelf_str() -> str:
    qp = st.query_params
    default = os.environ.get("SHOYA_SHELF", os.environ.get("HONYA_SHELF", str(Path.cwd())))
    if "shelf" not in st.session_state:
        st.session_state["shelf"] = qp.get("shelf", default)
    return str(st.session_state["shelf"])


def _overview_page() -> None:
    overview.render(_shelf)


def _project_page() -> None:
    from views.project import render as render_project

    render_project(_shelf)


def _monitor_page() -> None:
    monitor.render(_shelf)


def _lexicon_page() -> None:
    lexicon.render(_shelf)


def _qa_page() -> None:
    qa.render(_shelf)


def _settings_page() -> None:
    settings.render(_shelf)


pg_overview = st.Page(_overview_page, title="Overview", icon=":material/library_books:",
                      url_path="overview")
pg_project = st.Page(_project_page, title="Project", icon=":material/menu_book:",
                     url_path="project")
pg_monitor = st.Page(_monitor_page, title="Monitor", icon=":material/monitoring:",
                     url_path="monitor")
pg_lexicon = st.Page(_lexicon_page, title="Lexicon", icon=":material/dictionary:",
                     url_path="lexicon")
pg_qa = st.Page(_qa_page, title="QA & Reader", icon=":material/fact_check:",
                url_path="qa")
pg_settings = st.Page(_settings_page, title="Settings", icon=":material/tune:",
                      url_path="settings")

st.session_state["_pages"] = {"monitor": pg_monitor, "overview": pg_overview,
                               "project": pg_project, "qa": pg_qa}

st.sidebar.markdown("# :material/auto_stories: shoya")

st.sidebar.text_input("Shelf directory", value=_shelf_str(), key="shelf-input",
                      placeholder="/path/to/shelf")
shelf_c1, shelf_c2 = st.sidebar.columns(2, gap="small")
with shelf_c1:
    _apply = st.button("Apply", icon=":material/check:", key="shelf-apply",
                       type="primary", width="stretch")
with shelf_c2:
    _rescan = st.button("Rescan", icon=":material/refresh:", key="rescan",
                        width="stretch")
if _apply:
    shelf = str(st.session_state.get("shelf-input", "")).strip()
    if shelf and shelf != st.session_state["shelf"]:
        st.session_state["shelf"] = shelf
        st.query_params["shelf"] = shelf
        st.rerun()

if _rescan:
    bust_and_rerun()

_shelf = resolve_shelf(st.session_state["shelf"])

try:
    _pool = pool_entries(load_pool_raw())
    _entries = _pool[0] if isinstance(_pool, tuple) else []
except Exception:
    _entries = []
_now = time.time()
_healthy = sum(1 for e in _entries
               if isinstance(e, dict)
               and float(e.get("cooldown_until", 0) or 0) <= _now)
try:
    _live = sum(1 for p in shelf_projects(_shelf)
                if isinstance(p, dict) and (p.get("run") or {}).get("running"))
except Exception:
    _live = 0
nav = st.navigation([pg_overview, pg_project, pg_monitor, pg_lexicon, pg_qa, pg_settings],
                    position="sidebar")
nav.run()

ui.render_sidebar_status(_live, _healthy, len(_entries))
