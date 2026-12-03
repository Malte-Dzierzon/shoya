"""Lexicon & Style editor: GLOSSARY / CHARACTERS / STYLE with data-block safety."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.fs import mtime, read_text_cached, save_body_preserving_data, shelf_projects, split_body_data

FILES = ("GLOSSARY.md", "CHARACTERS.md", "STYLE.md")


def render(shelf: Path) -> None:
    st.header(":material/dictionary: Lexicon & Style Editor")
    st.caption("Only the Markdown body above the `<!-- honya:data … -->` block is edited — "
               "the machine block at the file end is byte-preserved on save (temp → flush → rename).")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return
    by_id = {f"{p['title']} ({p['id']})": p for p in projects}
    proj = by_id[st.selectbox("Project", list(by_id), key="lex-proj")]
    proj_dir = Path(proj["dir"])

    name = st.selectbox("File", FILES, key="lex-file")
    path = proj_dir / name
    raw = read_text_cached(str(path), mtime(path)) if path.is_file() else ""
    body, data = split_body_data(raw)

    key = f"lex-body-{proj['id']}-{name}"
    edited = st.text_area(f"{name} — editable body", value=body, height=420, key=key)
    c1, c2 = st.columns(2)
    with c1:
        st.caption(f"honya:data block: {'present (preserved)' if data else 'absent'} · {len(raw)} bytes on disk")
    with c2:
        if st.button("Save", icon=":material/save:", key=f"lex-save-{proj['id']}-{name}"):
            try:
                save_body_preserving_data(path, edited)
            except OSError as exc:
                st.error(f"save failed: {exc}")
            else:
                st.success(f"{name} saved — data block intact")
                st.rerun()
