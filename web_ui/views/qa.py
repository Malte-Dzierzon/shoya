"""QA & Reader: chapter reader with line gutters, marker toggle, review filter."""

from __future__ import annotations

import html
import re
from pathlib import Path

import streamlit as st

from components.fs import mtime, read_json_cached, read_text_cached, shelf_projects

_MARKER_RE = re.compile(r"<!--\s*honya:(?:chunk|chunks-total|review-needed)\b.*?-->")

_GUTTER = ("text-align:right;color:#757575;user-select:none;-webkit-user-select:none;"
           "padding:0 10px 0 2px;vertical-align:top;white-space:nowrap;min-width:2.2em")
_BODY = "white-space:pre-wrap;word-break:break-word;vertical-align:top"


def _display_lines(text: str, show_markers: bool) -> list[str]:
    """Split into displayed lines; hide honya markers unless toggled on."""
    if show_markers:
        return text.splitlines() or [""]
    out: list[str] = []
    for line in text.splitlines():
        if _MARKER_RE.search(line):
            stripped = _MARKER_RE.sub("", line).strip()
            if not stripped:
                continue  # marker-only line: drop it from the reading view
            line = _MARKER_RE.sub("", line)
        out.append(line)
    return out or [""]


def _numbered_html(text: str, show_markers: bool) -> str:
    """Line-numbered gutter table; gutter is `user-select:none` for clean copy."""
    rows = "".join(
        f"<tr><td style=\"{_GUTTER}\">{i}</td>"
        f"<td style=\"{_BODY}\">{html.escape(line) or '&nbsp;'}</td></tr>"
        for i, line in enumerate(_display_lines(text, show_markers), 1)
    )
    return (f"<div style=\"max-height:640px;overflow:auto;border:1px solid #333;"
            f"border-radius:8px;padding:8px\"><table style=\"border-collapse:collapse;"
            f"width:100%;font-family:monospace;font-size:0.85em\">{rows}</table></div>")


def render(shelf: Path) -> None:
    st.header(":material/fact_check: QA & Reader")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return
    entries = [(p, v, c)
               for p in projects for v in p["volumes"] for c in v["chapters"]]
    flagged = [(p, v, c) for p, v, c in entries if c["status"] == "NeedsReview"]

    top_left, top_right = st.columns([3, 1])
    with top_left:
        mode = st.radio("Chapter filter", ("NeedsReview only", "All chapters"),
                        horizontal=True, key="qa-filter")
    with top_right:
        show_markers = st.toggle("Show honya markers", value=False, key="qa-markers")

    chosen = flagged if mode == "NeedsReview only" else entries
    if not chosen:
        st.success("Nothing flagged — no chapter carries the review-needed marker.")
        return
    labels = {f"{p['id']} · Vol {v['number']:02} · ch {c['number']:03}"
              f" — {c['title'][:40]}": (p, v, c) for p, v, c in chosen}
    hint = str(st.session_state.get("_monitor_pick") or "")
    if hint:
        ordered = sorted(labels, key=lambda lbl: str(labels[lbl][0].get("dir", "")) != hint)
        labels = {lbl: labels[lbl] for lbl in ordered}
    if st.session_state.get("qa-pick") not in labels:
        st.session_state.pop("qa-pick", None)
    proj, vol, ch = labels[st.selectbox("Chapter", list(labels), key="qa-pick")]
    _render_case(Path(proj["dir"]), vol["number"], ch, show_markers)


def _render_case(proj_dir: Path, vol_no: int, ch: dict, show_markers: bool) -> None:
    vol_dir = proj_dir / f"Vol_{vol_no:02}"
    reasons_path = vol_dir / f"review-reasons-{ch['number']:02}.json"
    reasons = read_json_cached(str(reasons_path), mtime(reasons_path))
    if isinstance(reasons, dict) and reasons:
        st.markdown("#### Reviewer diagnoses")
        for idx in sorted(reasons, key=lambda k: int(k) if str(k).isdigit() else str(k)):
            st.warning(f"chunk {idx}: {reasons[idx]}")
    elif reasons is None:
        st.caption("No `review-reasons-….json` sidecar for this chapter.")

    raw = read_text_cached(str(vol_dir / "raw" / f"ch_{ch['number']:03}.md"),
                           mtime(vol_dir / "raw" / f"ch_{ch['number']:03}.md"))
    tra = read_text_cached(str(vol_dir / "translated" / f"ch_{ch['number']:03}.md"),
                           mtime(vol_dir / "translated" / f"ch_{ch['number']:03}.md"))
    st.caption("Line numbers refer to displayed lines (markers hidden unless toggled).")
    left, right = st.columns(2)
    with left:
        st.markdown("**Raw (source)**")
        st.markdown(_numbered_html(raw or "(missing)", show_markers),
                    unsafe_allow_html=True)
    with right:
        st.markdown("**Translated**")
        st.markdown(_numbered_html(tra or "(missing)", show_markers),
                    unsafe_allow_html=True)
