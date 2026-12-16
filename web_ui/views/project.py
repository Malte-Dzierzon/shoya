"""Project tab: structured project / volume / chapter management."""

from __future__ import annotations

from html import escape
from pathlib import Path

import streamlit as st

from components import ui
from components.actions import requeue_chapter, stop_run
from components.fs import (
    bust_and_rerun,
    mtime,
    read_text_cached,
    shelf_projects,
    split_data_block,
)
from components.runner import requeue_needs_review, start_run

_FILTERS = ("All", "NeedsReview", "Pending", "Done")

# Inline tile tokens for the local stat strip (no global CSS rules).
_TILE_BG = "#1E1E1E"
_TILE_BORDER = "#1E293B"
_MUTED = "#A1A1AA"
_TEXT = "#F3F4F6"
_TILE_RADIUS = "4px"


def _esc(value: object) -> str:
    return escape(str(value), quote=True)


def _stat_strip(items: list[tuple[str, str, str | None]]) -> None:
    """Compact 4px-radius stat tiles; semantic colors come from shared ui."""
    cells = []
    for label, value, tone in items:
        color = ui.STATUS_COLORS.get(tone, _TEXT) if tone else _TEXT
        cells.append(
            '<div style="flex:1 1 104px;min-width:104px;padding:8px 12px;'
            f"border:1px solid {_TILE_BORDER};border-radius:{_TILE_RADIUS};"
            f'background:{_TILE_BG};">'
            f'<div style="font-size:12px;line-height:16px;color:{_MUTED};">'
            f"{_esc(label)}</div>"
            f'<div style="font-size:20px;line-height:28px;font-weight:600;'
            f'color:{color};">{_esc(value)}</div>'
            "</div>"
        )
    st.markdown(
        '<div style="display:flex;flex-wrap:wrap;gap:8px;margin-top:4px;">'
        f"{''.join(cells)}</div>",
        unsafe_allow_html=True,
    )


def _vol_label(vol: dict) -> str:
    label = vol.get("label") or vol.get("title") or vol.get("name") or "-"
    return f"Vol {vol.get('number', 0):02} — {label}"


def _bible_popover(proj_dir: Path, vol_no: int) -> None:
    path = proj_dir / f"Vol_{vol_no:02}" / "VOLUME_BIBLE.md"
    with st.popover(":material/menu_book: Bible", width="stretch"):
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
    n_c, b_c = st.columns([5, 1], gap="small", vertical_alignment="center")
    with n_c:
        (st.success if ok else st.warning)(msg)
    with b_c:
        pages = st.session_state.get("_pages") or {}
        if st.button(":material/monitoring: Open Monitor",
                     key="pr-notice-mon", width="stretch"):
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


_CHAPTER_TOP = [0.55, 3.0, 1.25, 0.95, 2.5]


def _chapter_top_cols():
    """Shared weights for the single-line dense chapter row."""
    return st.columns(_CHAPTER_TOP, gap="small", vertical_alignment="center")


def _chapter_row(pid: str, proj_dir: Path, vol: dict, ch: dict) -> None:
    number = int(ch.get("number", 0) or 0)
    vol_no = int(vol.get("number", 0) or 0)
    vol_dir = proj_dir / f"Vol_{vol_no:02}"
    status = ch.get("status", "Pending")
    tr = "Yes" if ch.get("has_translated") else "—"
    # Single-line dense row: # | title | status badge | translated | actions.
    num_c, title_c, pill_c, tr_c, act_c = _chapter_top_cols()
    with num_c:
        st.markdown(f"**{number:03}**")
    with title_c:
        st.markdown(ch.get("title") or f"Chapter {number:03}")
    with pill_c:
        ui.render_status_badge(status)
    with tr_c:
        st.markdown(tr)
    with act_c:
        a1_c, a2_c, a3_c = st.columns(3, gap="small")
        with a1_c:
            # Rendered-but-disabled on Skipped keeps every row aligned.
            if st.button("Requeue", icon=":material/restart_alt:",
                         key=f"pr-req-{pid}-{vol_no}-{number}",
                         disabled=(status == "Skipped"),
                         width="stretch"):
                ok, msg = requeue_chapter(vol_dir, number)
                _notify(msg, ok)
                st.rerun()
        with a2_c:
            if st.button("Translate", icon=":material/play_arrow:",
                         key=f"pr-tr-{pid}-{vol_no}-{number}",
                         width="stretch"):
                ok, msg = start_run(pid, proj_dir, volume=vol_no, chapter=number)
                if ok:
                    st.session_state["_monitor_pick"] = str(proj_dir)
                _notify(msg, ok)
                st.rerun()
        with a3_c:
            if st.button("Reader", icon=":material/menu_book:",
                         key=f"pr-rd-{pid}-{vol_no}-{number}",
                         width="stretch"):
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
        ui.render_empty_state(":material/menu_book:", "No projects",
                              "No projects on this shelf — import one from "
                              "the Overview tab.")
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
    with st.container(border=True):
        sel_c, vol_c = st.columns([3, 2], gap="small",
                                  vertical_alignment="bottom")
        with sel_c:
            proj = by_label[st.selectbox("Project", labels, index=default_idx,
                                         key="pr-proj")]
        proj_dir = Path(proj.get("dir", ""))
        pid = proj.get("id", "?")
        vols = proj.get("volumes") or []
        vol_labels = {_vol_label(v): v for v in vols}
        with vol_c:
            vol = vol_labels[st.selectbox(
                "Volume", list(vol_labels), key="pr-vol")] if vol_labels else None
    if vol is None:
        ui.render_empty_state(":material/folder_off:", "No volumes",
                              "No volumes (`Vol_NN`) in this project.")
        return
    vol_no = int(vol.get("number", 0) or 0)

    run = proj.get("run") or {}
    running = bool(run.get("running"))
    done_proj = proj.get("done", 0) or 0
    total_proj = proj.get("total", 0) or 0
    needs_proj = proj.get("needs_review", 0) or 0
    if running:
        status_tone = "Running"
    elif needs_proj:
        status_tone = "NeedsReview"
    elif total_proj > 0 and done_proj >= total_proj:
        status_tone = "Done"
    else:
        status_tone = "Idle"

    vol_chapters = vol.get("chapters") or []
    _done_n = sum(1 for c in vol_chapters if c.get("status") == "Done")
    _nr_n = sum(1 for c in vol_chapters if c.get("status") == "NeedsReview")
    _skip_n = sum(1 for c in vol_chapters if c.get("status") == "Skipped")
    _pend_n = len(vol_chapters) - _done_n - _nr_n - _skip_n
    _active_n = len(vol_chapters) - _skip_n

    with st.container(border=True):
        info_c, badge_c = st.columns([5, 1], gap="small",
                                     vertical_alignment="center")
        with info_c:
            st.subheader(proj.get("title") or pid)
            st.caption(f"{pid} · {len(vols)} volume(s)")
        with badge_c:
            ui.render_status_badge(status_tone)
        _bar(done_proj, total_proj)
        _stat_strip([
            ("Project done", f"{done_proj} / {total_proj}", None),
            ("NeedsReview", str(needs_proj), "NeedsReview"),
            ("Volumes", str(len(vols)), None),
        ])
        st.divider()
        vol_head_c, bible_c = st.columns([5, 1], gap="small",
                                         vertical_alignment="center")
        with vol_head_c:
            st.markdown(f"#### {_vol_label(vol)}")
        with bible_c:
            _bible_popover(proj_dir, vol_no)
        _bar(vol.get("done", 0) or 0, vol.get("total", 0) or 0)
        _stat_strip([
            ("Active", str(_active_n), None),
            ("Done", str(_done_n), "Done"),
            ("NeedsReview", str(_nr_n), "NeedsReview"),
            ("Pending", str(_pend_n), "Pending"),
            ("Skipped", str(_skip_n), "Skipped"),
        ])

    with st.container(border=True):
        cols = st.columns([1.2, 1.3, 1.1, 1.6, 0.8], gap="small")
        with cols[0]:
            if st.button("Start / Resume", icon=":material/play_arrow:",
                         key="pr-start", disabled=running, width="stretch",
                         type="primary"):
                ok, msg = start_run(pid, proj_dir)
                _notify(msg, ok)
                if ok:
                    bust_and_rerun()
        with cols[1]:
            if st.button("Translate Volume", icon=":material/translate:",
                         key="pr-vol-run", disabled=running, width="stretch"):
                ok, msg = start_run(pid, proj_dir, volume=vol_no)
                if ok:
                    st.session_state["_monitor_pick"] = str(proj_dir)
                _notify(msg, ok)
                st.rerun()
        with cols[2]:
            if st.button("Requeue All", icon=":material/restart_alt:",
                         key="pr-req-all", width="stretch"):
                done, msg = requeue_needs_review(proj_dir, vol)
                _notify(msg, bool(done))
                st.rerun()
        with cols[3]:
            if st.button("Translate NeedsReview", icon=":material/translate:",
                         key="pr-tr-all-nr", disabled=running,
                         width="stretch",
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
                         disabled=not running, width="stretch"):
                ok, msg = stop_run(proj_dir)
                _notify(msg, ok)
                if ok:
                    st.rerun()

    _notice_banner(proj_dir)

    with st.container(border=True):
        f_c, s_c = st.columns([2, 3], gap="small",
                              vertical_alignment="bottom")
        with f_c:
            filt = st.segmented_control("Filter", _FILTERS, default="All",
                                        key="pr-filter")
        with s_c:
            query = st.text_input("Search chapters", key="pr-search",
                                  placeholder="number or title…").strip().lower()
        chapters = vol.get("chapters") or []
        shown = [c for c in chapters if _matches(c, filt or "All", query)]
        # Pagination: 50 rows per page, compact toolbar above the table.
        _PAGE = 50
        _pages_n = max(1, (len(shown) + _PAGE - 1) // _PAGE)
        _page = int(st.session_state.get("pr-page", 0) or 0)
        _page = min(max(_page, 0), _pages_n - 1)
        meta_c, pg_l, pg_m, pg_r = st.columns(
            [5, 0.9, 1.1, 0.9], gap="small", vertical_alignment="center")
        with meta_c:
            st.caption(f"{len(shown)} / {len(chapters)} chapters")
        with pg_l:
            if st.button("Prev", icon=":material/chevron_left:", key="pr-prev",
                         disabled=(_page <= 0), width="stretch"):
                st.session_state["pr-page"] = _page - 1
                st.rerun()
        with pg_m:
            st.caption(f"Page {_page + 1} of {_pages_n}")
        with pg_r:
            if st.button("Next", icon=":material/chevron_right:", key="pr-next",
                         disabled=(_page >= _pages_n - 1), width="stretch"):
                st.session_state["pr-page"] = _page + 1
                st.rerun()
        window = shown[_page * _PAGE:(_page + 1) * _PAGE]
        if not window:
            ui.render_empty_state(":material/search:", "No chapters",
                                  "No chapters match this filter — clear the "
                                  "search or pick another filter.")
            return
        st.divider()
        h1, h2, h3, h4, h5 = _chapter_top_cols()
        with h1:
            st.caption("#")
        with h2:
            st.caption("Chapter")
        with h3:
            st.caption("Status")
        with h4:
            st.caption("Translated")
        with h5:
            st.caption("Actions")
        for ch in window:
            _chapter_row(pid, proj_dir, vol, ch)
