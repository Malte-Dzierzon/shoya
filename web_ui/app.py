"""honya web UI: zero-idle dashboard (run: streamlit run web_ui/app.py)."""

from __future__ import annotations

import sys
from pathlib import Path

import streamlit as st

sys.path.insert(0, str(Path(__file__).resolve().parent))

from views import lexicon, monitor, overview, qa, settings  # noqa: E402

st.set_page_config(page_title="honya", layout="wide", page_icon="📚")

PAGES = [
    ("Overview", overview.render),
    ("Monitor", monitor.render),
    ("Lexicon", lexicon.render),
    ("QA", qa.render),
    ("Settings", settings.render),
]

with st.sidebar:
    st.title("📚 honya")
    shelf_raw = st.text_input("Shelf directory", value=".", key="shelf-dir")
    page = st.radio("Page", [name for name, _ in PAGES], key="nav")
    if st.button("🔄 Rescan", key="rescan"):
        st.cache_data.clear()
        st.rerun()

shelf = Path(shelf_raw or ".").expanduser()
if not shelf.is_dir():
    st.error(f"not a directory: {shelf}")
    st.stop()

dict(PAGES)[page](shelf.resolve())
