"""Project tab: structured project / volume / chapter management."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.actions import requeue_chapter, stop_run
from components.fs import (
    bust_scan_cache,
    mtime,
    read_text_cached,
    shelf_projects,
    split_data_block,
)
from components.runner import requeue_needs_review, start_run

_PILL_COLORS = {
    "Done": ("#166534", "#4ade80"),
    "NeedsReview": ("#78350f", "#fbbf24"),
    "Pending": ("#1e293b", "#93c5fd"),
    "Partial": ("#1e293b", "#93c5fd"),
    "Skipped": ("#27272a", "#a1a1aa"),
}
_FILTERS = ("All", "NeedsReview", "Pending", "Done")


def _pill(status: str) -> str:
    bg, fg = _PILL_COLORS.get(status, _PILL_COLORS["Pending"])
    return (f"<span style=\"background:{bg};color:{fg};border:1px solid {fg};"
            f"border-radius:999px;padding:1px 12px;font-weight:600;"
            f"white-space:nowrap;\">{status}</span>")


def _vol_label(vol: dict) -> str:
    label = vol.get("label") or vol.get("title") or vol.get("name") or "-"
    return f"Vol {vol.get('number', 0):02} — {label}"


def _bible_popover(proj_dir: Path, vol_no: int) -> None:
    path = proj_dir / f"Vol_{vol_no:02}" / "VOLUME_BIBLE.md"
    with st.popover(":material/menu_book: Bible", use_container_width=True):
        try:
            body, _ = split_data_block(
                read_text_cached(str(path), mtime(path)))
        except OSError:
            body = ""
        st.markdown(body[:2000] if body.strip() else "_No VOLUME_BIBLE.md yet._")


def _bar(done: int, total: int) -> None:
    st.progress(min(max((done / total) if total else 0.0, 0.0), 1.0))


def _notify(msg: str, ok: bool = True) -> None:
    """Toast + one-line banner above the chapter list (never inside a row)."""
    st.session_state["_pr_notice"] = (msg, ok)
    st.toast(msg, icon=":material/play_arrow:" if ok else ":material/warning:")


def _notice_banner(proj_dir: Path) -> None:
    notice = st.session_state.get("_pr_notice")
    if not notice:
        return
    msg, ok = notice
    n_c, b_c = st.columns([4, 1])
    with n_c:
        (st.success if ok else st.warning)(msg)
    with b_c:
        pages = st.session_state.get("_pages") or {}
        if st.button(":material/monitoring: Open Monitor",
                     key="pr-notice-mon", use_container_width=True):
            st.session_state["_monitor_pick"] = str(proj_dir)
            if pages.get("monitor") is not None:
                st.switch_page(pages["monitor"])


def _matches(ch: dict, filt: str, query: str) -> bool:
    status = ch.get("status", "Pending")
    norm = "Pending" if status == "Partial" else status
    if filt == "NeedsReview" and norm != "NeedsReview":
        return False
    if filt == "Pending" and norm not in ("Pending", "Partial"):
        return False
    if filt == "Done" and norm != "Done":
        return False
    if filt == "All" and norm == "Skipped" and query == "":
        return True  # skipped rows stay visible in the unfiltered list
    if query and query not in f"{ch.get('number', 0):03} {(ch.get('title') or '').lower()}":
        return False
    return True


def _chapter_row(pid: str, proj_dir: Path, vol: dict, ch: dict) -> None:
    number = int(ch.get("number", 0) or 0)
    vol_no = int(vol.get("number", 0) or 0)
    vol_dir = proj_dir / f"Vol_{vol_no:02}"
    status = ch.get("status", "Pending")
    tr = "Yes" if ch.get("has_translated") else "—"
    title_c, pill_c, tr_c, b1_c, b2_c, b3_c = st.columns([4.2, 1.6, 1.0, 1.1, 1.1, 1.1])
    with title_c:
        st.markdown(f"**{number:03}** · {ch.get('title') or f'Chapter {number:03}'}")
    with pill_c:
        st.markdown(_pill(status), unsafe_allow_html=True)
    with tr_c:
        st.caption(tr)
    with b1_c:
        if st.button("Requeue", icon=":material/restart_alt:",
                     key=f"pr-req-{pid}-{vol_no}-{number}",
                     use_container_width=True):
            ok, msg = requeue_chapter(vol_dir, number)
            _notify(msg, ok)
            st.rerun()
    with b2_c:
        if st.button("Translate", icon=":material/play_arrow:",
                     key=f"pr-tr-{pid}-{vol_no}-{number}",
                     use_container_width=True):
            ok, msg = start_run(pid, proj_dir, volume=vol_no, chapter=number)
            if ok:
                st.session_state["_monitor_pick"] = str(proj_dir)
            _notify(msg, ok)
            st.rerun()
    with b3_c:
        if st.button("Reader", icon=":material/menu_book:",
                     key=f"pr-rd-{pid}-{vol_no}-{number}",
                     use_container_width=True):
            st.session_state["qa-proj"] = pid
            st.session_state["qa-vol"] = vol_no
            st.session_state["qa-ch"] = number
            pages = st.session_state.get("_pages") or {}
            if pages.get("qa") is not None:
                st.switch_page(pages["qa"])
            else:
                st.warning("QA & Reader page is not registered")


def render(shelf: Path) -> None:
    st.header(":material/menu_book: Project")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects on this shelf — import one from the Overview tab.")
        return
    by_label = {f"{p.get('title') or p.get('id')} ({p.get('id')})": p
                for p in projects}
    labels = list(by_label)
    pick = st.session_state.get("_project_pick")
    default_idx = 0
    for idx, label in enumerate(labels):
        if by_label[label].get("dir") == pick:
            default_idx = idx
            break
    sel_c, vol_c = st.columns(2)
    with sel_c:
        proj = by_label[st.selectbox("Project", labels, index=default_idx,
                                     key="pr-proj")]
    proj_dir = Path(proj.get("dir", ""))
    pid = proj.get("id", "?")
    vols = proj.get("volumes") or []
    vol_labels = {_vol_label(v): v for v in vols}
    with vol_c:
        vol = vol_labels[st.selectbox("Volume", list(vol_labels),
                                      key="pr-vol")] if vol_labels else None
    if vol is None:
        st.info("No volumes (`Vol_NN`) in this project.")
        return
    vol_no = int(vol.get("number", 0) or 0)

    st.subheader(proj.get("title") or pid)
    _bar(proj.get("done", 0) or 0, proj.get("total", 0) or 0)
    st.caption(f"Project Done {proj.get('done', 0) or 0} / "
               f"{proj.get('total', 0) or 0} · "
               f"NeedsReview {proj.get('needs_review', 0) or 0}")
    prog_c, bible_c = st.columns([4, 1])
    with prog_c:
        _bar(vol.get("done", 0) or 0, vol.get("total", 0) or 0)
        st.caption(f"Vol {vol_no:02} Done {vol.get('done', 0)} / "
                   f"{vol.get('total', 0)}")
    with bible_c:
        _bible_popover(proj_dir, vol_no)

    run = proj.get("run") or {}
    running = bool(run.get("running"))
    cols = st.columns(5)
    with cols[0]:
        if st.button("Start / Resume Project", icon=":material/play_arrow:",
                     key="pr-start", disabled=running, use_container_width=True):
            ok, msg = start_run(pid, proj_dir)
            (st.success if ok else st.warning)(msg)
            if ok:
                bust_scan_cache()
                st.rerun()
    with cols[1]:
        if st.button("Translate Selected Volume", icon=":material/translate:",
                     key="pr-vol-run", disabled=running, use_container_width=True):
            ok, msg = start_run(pid, proj_dir, volume=vol_no)
            if ok:
                st.session_state["_monitor_pick"] = str(proj_dir)
            _notify(msg, ok)
            st.rerun()
    with cols[2]:
        if st.button("Requeue All NeedsReview", icon=":material/restart_alt:",
                     key="pr-req-all", use_container_width=True):
            done, msg = requeue_needs_review(proj_dir, vol)
            _notify(msg, bool(done))
            st.rerun()
    with cols[3]:
        if st.button("Translate All NeedsReview", icon=":material/translate:",
                     key="pr-tr-all-nr", disabled=running,
                     use_container_width=True,
                     help="Requeue translated NeedsReview chapters, then "
                          "start a headless run for this volume"):
            done, msg = requeue_needs_review(proj_dir, vol)
            if not done:
                _notify(msg, False)
            else:
                ok, run_msg = start_run(pid, proj_dir, volume=vol_no)
                if ok:
                    st.session_state["_monitor_pick"] = str(proj_dir)
                _notify(f"{msg} — {run_msg}", ok)
            st.rerun()
    with cols[4]:
        if st.button("Stop", icon=":material/stop:", key="pr-stop",
                     disabled=not running, use_container_width=True):
            ok, msg = stop_run(proj_dir)
            (st.success if ok else st.warning)(msg)
            if ok:
                st.rerun()

    st.divider()
    _notice_banner(proj_dir)
    f_c, s_c = st.columns([2, 3])
    with f_c:
        filt = st.segmented_control("Filter", _FILTERS, default="All",
                                    key="pr-filter")
    with s_c:
        query = st.text_input("Search chapters", key="pr-search",
                              placeholder="number or title…").strip().lower()
    chapters = vol.get("chapters") or []
    shown = [c for c in chapters if _matches(c, filt or "All", query)]
    st.caption(f"{len(shown)} / {len(chapters)} chapters")
    h1, h2, h3, _, _, _ = st.columns([4.2, 1.6, 1.0, 1.1, 1.1, 1.1])
    with h1:
        st.caption("Chapter")
    with h2:
        st.caption("Status")
    with h3:
        st.caption("Translated")
    for ch in shown:
        _chapter_row(pid, proj_dir, vol, ch)
