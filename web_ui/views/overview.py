"""Books & Projects overview: card grid with cover, progress, actions, import."""

from __future__ import annotations

import io
import textwrap
from pathlib import Path

import streamlit as st
from PIL import Image, ImageOps

from components import ui
from components.actions import (
    IMPORT_EXTS,
    export_volume,
    import_command_text,
    run_import,
    stop_run,
)
from components.fs import (
    bust_and_rerun,
    clean_bio_body,
    find_cover,
    mtime,
    read_text,
    read_text_cached,
    save_body_preserving_data,
    shelf_projects,
    split_data_block,
)
from components.runner import start_run
from components.widgets import (
    live_status_widget,
    watchdog_line,
)

_SOURCE_KEYS = ("source_language", "sourceLanguage", "source_lang")
_COVER_SIZE = (300, 450)  # 2:3 book-cover thumbnail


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
        bust_and_rerun(msg, icon=":material/upload_file:")
    else:
        st.error(msg)
        with st.expander("Copy-paste equivalent"):
            st.code(import_command_text(source, project), language="bash")


def render(shelf: Path) -> None:
    projects = shelf_projects(shelf)
    running = sum(1 for p in projects
                  if isinstance(p, dict) and (p.get("run") or {}).get("running"))
    head_l, head_r = st.columns([4, 1], gap=16, vertical_alignment="bottom")
    with head_l:
        st.header(":material/library_books: Books & Projects")
        summary = f"{len(projects)} project{'s' if len(projects) != 1 else ''}"
        if running:
            summary += f" · {running} running"
        st.caption(summary)
    with head_r:
        with st.container(horizontal=True, horizontal_alignment="right"):
            with st.popover("Import Book", icon=":material/upload_file:"):
                _import_box(shelf)
    if not projects:
        ui.render_empty_state(":material/library_books:", "No projects",
                              "No projects found — import a book above or check "
                              "the shelf directory.")
        return
    for proj in projects:
        _card(proj)


@st.cache_data(show_spinner=False)
def _cover_jpeg(path_str: str, mtime_key: float) -> bytes | None:
    """Centre-crop a cover to 2:3, cached by path+mtime; None if unreadable."""
    try:
        with Image.open(path_str) as img:
            img = ImageOps.exif_transpose(img)
            if img.mode != "RGB":
                img = img.convert("RGB")
            fitted = ImageOps.fit(img, _COVER_SIZE,
                                  method=Image.Resampling.LANCZOS)
            out = io.BytesIO()
            fitted.save(out, format="JPEG", quality=88)
            return out.getvalue()
    except (OSError, ValueError):
        return None


def _render_cover(proj: dict, proj_dir: Path) -> None:
    cover = proj.get("cover") or find_cover(proj_dir)
    data = _cover_jpeg(cover, mtime(Path(cover))) if cover else None
    if data is None:
        st.caption(":material/menu_book: no cover")
        return
    title = proj.get("title") or proj.get("id") or "project"
    st.image(data, width="stretch", alt=f"Cover of {title}")


def _project_bio(proj_dir: Path) -> tuple[str, str]:
    """`(excerpt, full_body)` — scaffold lines filtered, clean 2-3 line cut."""
    path = proj_dir / "PROJECT.md"
    try:
        body, _ = split_data_block(
            read_text_cached(str(path), mtime(path)))
    except OSError:
        return "", ""
    cleaned = clean_bio_body(body)
    paras = [p.strip() for p in cleaned.splitlines() if p.strip()
             and not p.strip().startswith("#")
             and "|" not in p and set(p.strip()) != {"-"}]
    excerpt = " ".join(paras)
    # Clean cut at a word boundary with one trailing ellipsis.
    excerpt = textwrap.shorten(excerpt, width=280, placeholder="…")
    return excerpt, body


def _card(proj: dict) -> None:
    pid = proj.get("id", "?")
    proj_dir = Path(proj.get("dir", ""))
    running = bool((proj.get("run") or {}).get("running"))
    vols = proj.get("volumes") or []
    excerpt, full_body = _project_bio(proj_dir)
    done = proj.get("done", 0) or 0
    total = proj.get("total", 0) or 0
    needs = proj.get("needs_review", 0) or 0
    pending = max(total - done - needs, 0)
    with st.container(border=True):
        # 2:3 cover | flexible details | compact action dock.
        cover_c, info_c, dock_c = st.columns(
            [0.9, 6.0, 2.1], gap=16, vertical_alignment="top")
        with cover_c:
            _render_cover(proj, proj_dir)
        with info_c:
            title_c, status_c, edit_c = st.columns(
                [8, 1.7, 0.7], gap=8, vertical_alignment="center")
            with title_c:
                st.subheader(proj.get("title") or pid)
            with status_c:
                ui.render_status_badge("Running" if running else "Idle")
            with edit_c:
                with st.popover(":material/edit:", type="tertiary",
                                help="Edit synopsis"):
                    draft = st.text_area(
                        "Bio (PROJECT.md body, `honya:data` preserved)",
                        value=full_body, height=160, key=f"ov-bio-{pid}")
                    if st.button("Save Bio", icon=":material/save:",
                                 key=f"ov-bio-save-{pid}",
                                 width="stretch"):
                        try:
                            save_body_preserving_data(proj_dir / "PROJECT.md", draft)
                        except OSError as exc:
                            st.error(f"save failed: {exc}")
                        else:
                            bust_and_rerun("bio saved", icon=":material/save:")
            ui.render_meta_pills([("direction", _direction(proj)),
                                  ("volumes", str(len(vols))),
                                  ("slug", pid)])
            if excerpt:
                st.caption(excerpt)
            else:
                # Muted prompt — never raw scaffold bullets.
                st.caption("_No synopsis yet — add one via Edit Synopsis._")
            frac = min(max((done / total) if total else 0.0, 0.0), 1.0)
            pct = round(frac * 100)
            progress_text = (f"{done}/{total} chapters · {pct}%"
                             if total else "No chapters yet")
            st.progress(frac, text=progress_text)
            _stat_items = [("Done", str(done)),
                           ("Needs review", str(needs)),
                           ("Pending", str(pending))]
            wd = watchdog_line(proj)
            if "—" not in wd:  # hide `watchdog: —` until a heartbeat exists
                _stat_items.append(("Watchdog", wd.split(": ", 1)[-1]))
            ui.render_meta_pills(_stat_items)
        with dock_c:
            # Run controls first: Start / Resume is the single primary action.
            if st.button("Start / Resume", icon=":material/play_arrow:",
                         key=f"ov-start-{pid}", disabled=running,
                         type="primary", width="stretch"):
                ok, msg = start_run(pid, proj_dir)
                if ok:
                    bust_and_rerun(msg, icon=":material/play_arrow:")
                else:
                    st.warning(msg)
            if st.button("Stop", icon=":material/stop:", key=f"ov-stop-{pid}",
                         disabled=not running, type="secondary",
                         width="stretch"):
                ok, msg = stop_run(proj_dir)
                if ok:
                    st.toast(msg, icon=":material/stop:")
                    st.rerun()
                else:
                    st.warning(msg)
            pages = st.session_state.get("_pages") or {}
            if pages.get("project") is not None and st.button(
                    "Open Project", icon=":material/menu_book:",
                    key=f"ov-open-proj-{pid}", type="tertiary",
                    width="stretch"):
                st.session_state["_project_pick"] = str(proj.get("dir", ""))
                st.switch_page(pages["project"])
            if pages.get("monitor") is not None and st.button(
                    "Open Monitor", icon=":material/monitoring:",
                    key=f"ov-open-mon-{pid}", type="tertiary",
                    width="stretch"):
                st.session_state["_monitor_pick"] = str(proj.get("dir", ""))
                st.switch_page(pages["monitor"])
            _export_popover(proj_dir, pid)
        # Live fragment ONLY while this project actually has a live run.
        if running:
            with st.expander("Live status (auto-refresh 6s)", icon=":material/sync:",
                             expanded=True):
                live_status_widget(proj.get("dir", ""))


def _export_popover(proj_dir: Path, pid: str) -> None:
    """Bilingual export + direct downloads (the CLI writes Markdown · EPUB · DOCX)."""
    with st.popover(":material/download: Export", type="tertiary",
                    width="stretch"):
        bilingual = st.toggle("Bilingual", value=True, key=f"ov-bi-{pid}")
        if st.button("Export all formats", icon=":material/download:",
                     key=f"ov-epub-{pid}", width="stretch"):
            ok, msg = export_volume(proj_dir, None, bool(bilingual))
            (st.success if ok else st.warning)(msg)
        for ext, label, mime in (
            ("epub", "EPUB", "application/epub+zip"),
            ("md", "Markdown", "text/markdown"),
            ("docx", "DOCX",
             "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        ):
            try:
                files = sorted((proj_dir / "exports").glob(f"*.{ext}"),
                               key=lambda p: p.stat().st_mtime, reverse=True)
            except OSError:
                files = []
            if files:
                st.download_button(f"Download {label}", data=files[0].read_bytes(),
                                   file_name=files[0].name, mime=mime,
                                   key=f"ov-dl-{pid}-{ext}", width="stretch")
