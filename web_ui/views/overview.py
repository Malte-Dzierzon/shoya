"""Books & Projects overview: card grid with cover, progress, actions, import."""

from __future__ import annotations

import time
from pathlib import Path

import streamlit as st

from components.actions import IMPORT_EXTS, export_epub, import_command_text, run_import, stop_run
from components.config_store import load_config, load_pool_raw, pool_entries
from components.fs import (
    bust_scan_cache,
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
    projects = shelf_projects(shelf)
    head_l, head_r = st.columns([3, 2])
    with head_l:
        st.header(":material/library_books: Books & Projects")
    with head_r:
        st.write("")
        with st.popover(":material/upload_file: Import Book",
                        use_container_width=True):
            _import_box(shelf)
    st.caption(_pool_status_line(projects))
    if not projects:
        st.info("No projects found — import a book above or check the shelf directory.")
        return
    for proj in projects:
        _card(proj)


def _pool_status_line(projects: list[dict]) -> str:
    """One-line server & pool health: translator/repair models, pool, live runs."""
    cfg = load_config() or {}
    models = cfg.get("models") if isinstance(cfg.get("models"), dict) else {}
    tr = models.get("translator") if isinstance(models.get("translator"), dict) else {}
    rp = models.get("repair") if isinstance(models.get("repair"), dict) else {}
    tr_id = str(tr.get("model") or "—")
    rp_id = str(rp.get("model") or "reviewer fallback")
    try:
        pool = pool_entries(load_pool_raw())
        entries = pool[0] if isinstance(pool, tuple) else []
    except Exception:
        entries = []
    now = time.time()
    healthy = sum(1 for e in entries if isinstance(e, dict)
                  and float(e.get("cooldown_until", 0) or 0) <= now)
    live = sum(1 for p in projects if isinstance(p, dict)
               and (p.get("run") or {}).get("running"))
    return (f"translator `{tr_id}` · repair `{rp_id}` · "
            f"pool {healthy}/{len(entries)} healthy · {live} live run(s)")


def _project_bio(proj_dir: Path) -> tuple[str, str]:
    """`(excerpt, full_body)` — scaffold lines filtered, max ~2 display lines."""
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
    if len(excerpt) > 160:
        excerpt = excerpt[:157].rstrip() + "…"
    return excerpt, body


def _card(proj: dict) -> None:
    pid = proj.get("id", "?")
    proj_dir = Path(proj.get("dir", ""))
    running = bool((proj.get("run") or {}).get("running"))
    with st.container(border=True):
        cover_c, info_c, dock_c = st.columns([1, 3, 1.3])
        with cover_c:
            cover = proj.get("cover") or find_cover(proj_dir)
            if cover:
                st.image(cover, use_container_width=True)
            else:
                st.caption(":material/menu_book: no cover")
        with info_c:
            st.subheader(proj.get("title") or pid)
            vols = proj.get("volumes") or []
            excerpt, full_body = _project_bio(proj_dir)
            meta_l, meta_r = st.columns([4, 1.6])
            with meta_l:
                st.caption(f"`{pid}` · {_direction(proj)} · {len(vols)} volumes")
            with meta_r:
                with st.popover(":material/edit: Edit Bio",
                                use_container_width=True):
                    draft = st.text_area("Bio (PROJECT.md body, `honya:data` preserved)",
                                         value=full_body, height=160,
                                         key=f"ov-bio-{pid}")
                    if st.button("Save Bio", icon=":material/save:",
                                 key=f"ov-bio-save-{pid}",
                                 use_container_width=True):
                        try:
                            save_body_preserving_data(proj_dir / "PROJECT.md", draft)
                        except OSError as exc:
                            st.error(f"save failed: {exc}")
                        else:
                            bust_scan_cache()
                            st.success("bio saved")
                            st.rerun()
            if excerpt:
                st.caption(excerpt)
            done = proj.get("done", 0) or 0
            total = proj.get("total", 0) or 0
            frac = (done / total) if total else 0.0
            st.progress(min(max(frac, 0.0), 1.0))
            needs = proj.get("needs_review", 0) or 0
            pending = max(total - done - needs, 0)
            stats = (f"Done {done} · NeedsReview {needs} · "
                     f"Pending {pending} · Total {total}")
            wd = watchdog_line(proj)
            if "—" not in wd:  # hide `watchdog: —` until a heartbeat exists
                stats += f" · {wd}"
            st.caption(stats)
        with dock_c:
            if st.button("Start / Resume", icon=":material/play_arrow:",
                         key=f"ov-start-{pid}", disabled=running,
                         type="primary", use_container_width=True):
                ok, msg = start_run(pid, proj_dir)
                (st.success if ok else st.warning)(msg)
                if ok:
                    bust_scan_cache()
                    st.rerun()
            if st.button("Stop", icon=":material/stop:",
                         key=f"ov-stop-{pid}", disabled=not running,
                         use_container_width=True):
                ok, msg = stop_run(proj_dir)
                (st.success if ok else st.warning)(msg)
                if ok:
                    st.rerun()
            pages = st.session_state.get("_pages") or {}
            if pages.get("monitor") is not None and st.button(
                    "Open Monitor", icon=":material/monitoring:",
                    key=f"ov-open-mon-{pid}", use_container_width=True):
                st.session_state["_monitor_pick"] = str(proj.get("dir", ""))
                st.switch_page(pages["monitor"])
            _export_popover(proj_dir, pid)
        # Live fragment ONLY while this project actually has a live run.
        if running:
            with st.expander("Live status (auto-refresh 6s)", icon=":material/sync:",
                             expanded=True):
                live_status_widget(proj.get("dir", ""))


def _export_popover(proj_dir: Path, pid: str) -> None:
    """Bilingual + EPUB export + direct download (CLI only offers EPUB)."""
    with st.popover(":material/download: Export", use_container_width=True):
        bilingual = st.toggle("Bilingual", value=True, key=f"ov-bi-{pid}")
        if st.button("Export EPUB", icon=":material/download:",
                     key=f"ov-epub-{pid}", use_container_width=True):
            ok, msg = export_epub(proj_dir, None, bool(bilingual))
            (st.success if ok else st.warning)(msg)
        try:
            epubs = sorted(proj_dir.glob("*.epub"),
                           key=lambda p: p.stat().st_mtime, reverse=True)
        except OSError:
            epubs = []
        if epubs:
            st.download_button("Download EPUB", data=epubs[0].read_bytes(),
                               file_name=epubs[0].name,
                               mime="application/epub+zip",
                               key=f"ov-dl-{pid}", use_container_width=True)
