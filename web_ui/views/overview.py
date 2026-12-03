"""Books & Projects overview: card grid with cover, progress, actions, import."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.actions import IMPORT_EXTS, import_command_text, run_import
from components.fs import (
    bust_scan_cache,
    find_cover,
    read_text,
    shelf_projects,
    split_data_block,
)
from components.widgets import (
    live_status_widget,
    progress_line,
    render_progress,
    render_run_actions,
    watchdog_line,
)

_PILL_COLORS = {
    "Done": ("#166534", "#4ade80"),
    "NeedsReview": ("#78350f", "#fbbf24"),
    "Running": ("#155e75", "#38bdf8"),
    "Pending": ("#1e293b", "#93c5fd"),
    "Idle": ("#1e293b", "#93c5fd"),
    "Skipped": ("#27272a", "#a1a1aa"),
}
_PILL_ICONS = {
    "Done": ":material/check_circle:",
    "NeedsReview": ":material/warning:",
    "Running": ":material/sync:",
    "Idle": ":material/schedule:",
    "Skipped": ":material/skip_next:",
}


def _project_pill(proj: dict) -> str:
    """Colored status pill (same canonical states as `widgets.status_badge`)."""
    run = proj.get("run") or {}
    if run.get("running"):
        status = "Running"
    elif proj.get("needs_review"):
        status = "NeedsReview"
    elif (proj.get("total") or 0) > 0 and (proj.get("done") or 0) >= (proj.get("total") or 0):
        status = "Done"
    else:
        status = "Idle"
    bg, fg = _PILL_COLORS[status]
    return (f"{_PILL_ICONS[status]} <span style=\"background:{bg};color:{fg};"
            f"border:1px solid {fg};border-radius:999px;padding:1px 12px;"
            f"font-weight:600;white-space:nowrap;\">{status}</span>")

_SOURCE_KEYS = ("source_language", "sourceLanguage", "source_lang")


def _direction(proj: dict) -> str:
    """`source -> target` with a clean fallback; never raises KeyError."""
    target = (proj.get("target_language") or "?").strip() or "?"
    src = "auto"
    try:
        _, data = split_data_block(read_text(Path(proj.get("dir", "")) / "PROJECT.md"))
    except OSError:
        data = None
    if isinstance(data, dict):
        for key in _SOURCE_KEYS:
            if data.get(key):
                src = str(data[key]).strip() or "auto"
                break
    return f"{src} → {target}"


def _loose_sources(shelf: Path) -> list[Path]:
    try:
        entries = sorted(shelf.iterdir())
    except OSError:
        return []
    return [p for p in entries
            if p.is_file() and p.suffix.lower() in IMPORT_EXTS]


def _import_box(shelf: Path) -> None:
    with st.expander("Import Book", icon=":material/upload_file:"):
        st.caption("Drop a source file into the shelf and run the Rust importer "
                   "(`--import <file> [--project <name>]`, exit 0 = project created).")
        uploaded = st.file_uploader(
            "Upload source file", type=[e.lstrip(".") for e in IMPORT_EXTS],
            key="ov-import-upload")
        if uploaded is not None and st.button("Save & import upload",
                                              icon=":material/upload_file:",
                                              key="ov-import-do-upload"):
            dest = shelf / uploaded.name
            try:
                dest.write_bytes(uploaded.getvalue())
            except OSError as exc:
                st.error(f"could not save upload: {exc}")
            else:
                _run_import(dest, None)

        loose = _loose_sources(shelf)
        if loose:
            picked = st.selectbox("Or pick a file already in the shelf",
                                  [p.name for p in loose], key="ov-import-loose")
            name = st.text_input("Project name (optional)", key="ov-import-name",
                                 placeholder="defaults to the file stem")
            if st.button("Import selected file", icon=":material/upload_file:",
                         key="ov-import-do-loose"):
                _run_import(shelf / picked, name.strip() or None)
        else:
            st.caption("No loose source files in the shelf — upload one above.")


def _run_import(source: Path, project: str | None) -> None:
    ok, msg = run_import(source, project)
    if ok:
        bust_scan_cache()
        st.success(msg)
        st.rerun()
    else:
        st.error(msg)
        with st.expander("Copy-paste equivalent"):
            st.code(import_command_text(source, project), language="bash")


def render(shelf: Path) -> None:
    st.header(":material/library_books: Books & Projects")
    _import_box(shelf)
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found — import a book above or check the shelf directory.")
        return
    for proj in projects:
        _card(proj)


def _card(proj: dict) -> None:
    pid = proj.get("id", "?")
    with st.container(border=True):
        cols = st.columns([1, 3])
        with cols[0]:
            cover = proj.get("cover") or find_cover(Path(proj.get("dir", "")))
            if cover:
                st.image(cover, width=150)
        with cols[1]:
            st.subheader(proj.get("title") or pid)
            st.caption(f"`{pid}` · {_direction(proj)}")
            st.markdown(_project_pill(proj), unsafe_allow_html=True)
            render_progress(proj)
            vols = proj.get("volumes") or []
            st.caption(f"{len(vols)} volumes · {progress_line(proj)} · {watchdog_line(proj)}")
        render_run_actions(proj, key_prefix=f"ov-{pid}")
        pages = st.session_state.get("_pages") or {}
        if pages.get("monitor") is not None and st.button(
                "Open Monitor", icon=":material/monitoring:",
                key=f"ov-open-mon-{pid}"):
            st.session_state["_monitor_pick"] = str(proj.get("dir", ""))
            st.switch_page(pages["monitor"])
        # Live fragment ONLY while this project actually has a live run.
        if (proj.get("run") or {}).get("running"):
            with st.expander("Live status (auto-refresh 6s)", icon=":material/sync:",
                             expanded=True):
                live_status_widget(proj.get("dir", ""))
