"""QA & Reader: chapter reader with line gutters, marker toggle, review filter."""

from __future__ import annotations

import html
import os
import re
from pathlib import Path

import streamlit as st

from components import ui
from components.fs import (
    lexicon_highlights, mtime, read_json_cached, read_text_cached,
    shelf_projects,
)

_MARKER_RE = re.compile(r"<!--\s*honya:(?:chunk|chunks-total|review-needed)\b.*?-->")
_REVIEW_NEEDED_RE = re.compile(r"<!--\s*honya:review-needed\b.*?-->")
# Rust emits a human-readable review banner into translated output, e.g.
# `> ⚠ **[ÜBERPRÜFUNG ERFORDERLICH]** …` or `> ⚠ **[REVIEW NEEDED]** …`
# plus `>`-quoted diagnosis lines — display-only, never part of prose.
_REVIEW_BANNER_RE = re.compile(
    r"^\s*>\s*⚠.*\b(REVIEW\s+NEEDED|ÜBERPRÜFUNG\s+ERFORDERLICH)\b.*$")
_QUOTE_RE = re.compile(r"^\s*>")
# Legacy Thai auto-fail boilerplate + reviewer prefix: stripped from display.
_THAI_SENTENCE_RE = re.compile(r"แปลอัตโนมัติ[^\n/]*(\([^)]*\)[^\n/]*)?")
_THAI_REASON_RE = re.compile(r"เหตุผลจากผู้ตรวจ\s*:?")
# Banner title tags + chunk prefix + per-language auto-fail detail sentences.
_REVIEW_TAG_RE = re.compile(r"\[?(REVIEW NEEDED|ÜBERPRÜFUNG ERFORDERLICH)\]?")
_BANNER_CHUNK_PREFIX_RE = re.compile(r"^\s*chunk\s+\d+\s*[—–\-–]\s*",
                                     re.IGNORECASE)
_BANNER_DETAIL_RES = (
    re.compile(r"automatische Übersetzung nach \d+ Versuchen nicht freigegeben"
               r"\s*(\(manuell prüfen\))?", re.IGNORECASE),
    re.compile(r"automatic translation not approved after \d+ attempts"
               r"\s*(\(needs manual review\))?", re.IGNORECASE),
)
_CHUNK_NO_RE = re.compile(r"chunk\s+(\d+)", re.IGNORECASE)

_GUTTER = ("text-align:right;color:#757575;user-select:none;-webkit-user-select:none;"
           "padding:0 10px 0 2px;vertical-align:top;white-space:nowrap;min-width:2.2em")
_BODY = "white-space:pre-wrap;word-break:break-word;vertical-align:top"

# Blue glossary/character inline highlights, mirroring the Rust reader rules
# (`src/app/screens/reader.rs` / `src/ui/markdown.rs`): case-insensitive,
# stem-based (German inflections, genitive `'s`), with native `title` tooltip.
_HIGHLIGHT_STYLE = ("background: rgba(59, 130, 246, 0.18); color: #93C5FD; "
                    "border-bottom: 1px solid #3B82F6; border-radius: 3px; "
                    "padding: 0 3px;")
_HIGHLIGHT_LATIN_RE = re.compile(r"[A-Za-zÀ-ÖØ-öø-ÿ]")
_HIGHLIGHT_COMPILED: dict = {}


def _stem_alternative(term: str) -> str:
    if _HIGHLIGHT_LATIN_RE.search(term):
        return r"(?<!\w){}\w*(?:'s)?".format(re.escape(term))
    return re.escape(term)


def _highlight_compiled(terms: list) -> tuple:
    key = hash(tuple(t.lower() for t, _ in terms))
    hit = _HIGHLIGHT_COMPILED.get(key)
    if hit is None:
        tips = {t.lower(): tip for t, tip in terms}
        alt = "|".join("(?:{})".format(_stem_alternative(t)) for t, _ in terms)
        try:
            pat = re.compile(alt, re.IGNORECASE) if alt else None
        except re.error:
            pat = None
        hit = (pat, tips)
        _HIGHLIGHT_COMPILED[key] = hit
    return hit


def highlight_line_html(line: str, terms, fallback_terms=None) -> str:
    """Escape `line` and wrap lexicon hits in blue `<span title=…>` markers."""
    text = str(line or "")
    if not text or (not terms and not fallback_terms):
        return html.escape(text)

    def _wrap_gap(seg: str, pat, tips) -> str:
        if not seg or pat is None:
            return html.escape(seg)
        parts, pos = [], 0
        for m in pat.finditer(seg):
            word = m.group(0)
            if not word:
                continue
            start = m.start()
            if start > pos:
                parts.append(html.escape(seg[pos:start]))
            low = word.lower()
            tip = ""
            for t in tips:  # longest-first: first prefix hit wins (stem match)
                if low.startswith(t):
                    tip = tips[t]
                    break
            title = (f' title="{html.escape(tip, quote=True)}"'
                     if tip else "")
            parts.append(f'<span style="{_HIGHLIGHT_STYLE}"{title}>'
                         f"{html.escape(word)}</span>")
            pos = m.end()
        parts.append(html.escape(seg[pos:]))
        return "".join(parts)

    pat, tips = _highlight_compiled(list(terms or []))
    fpat, ftips = (_highlight_compiled(list(fallback_terms))
                   if fallback_terms else (None, {}))
    if pat is None:
        return _wrap_gap(text, fpat, ftips)
    out, pos = [], 0
    for m in pat.finditer(text):
        word = m.group(0)
        if not word:
            continue
        start = m.start()
        if start > pos:
            out.append(_wrap_gap(text[pos:start], fpat, ftips))
        low = word.lower()
        tip = ""
        for t in tips:  # longest-first: first prefix hit wins (stem match)
            if low.startswith(t):
                tip = tips[t]
                break
        title = (f' title="{html.escape(tip, quote=True)}"'
                 if tip else "")
        out.append(f'<span style="{_HIGHLIGHT_STYLE}"{title}>'
                   f"{html.escape(word)}</span>")
        pos = m.end()
    out.append(_wrap_gap(text[pos:], fpat, ftips))
    return "".join(out)


def _display_lines(text: str, show_markers: bool) -> list[str]:
    """Split into displayed lines; hide markers + review blocks unless toggled."""
    lines = text.splitlines() or [""]
    if show_markers:
        return lines
    out: list[str] = []
    i, n = 0, len(lines)
    while i < n:
        if _REVIEW_BANNER_RE.match(lines[i]):
            # Drop the banner block (banner + `>` diagnoses + blank padding)
            # and the blank line that separated it from the prose above.
            while out and not out[-1].strip():
                out.pop()
            i += 1
            while i < n and (_QUOTE_RE.match(lines[i]) or not lines[i].strip()):
                i += 1
            continue
        line = lines[i]
        if _MARKER_RE.search(line):
            stripped = _MARKER_RE.sub("", line).strip()
            if not stripped:
                i += 1
                continue  # marker-only line: drop it from the reading view
            line = _MARKER_RE.sub("", line)
        out.append(line)
        i += 1
    return out or [""]


def _clean_banner_text(line: str) -> str:
    """Readable banner text: drop `>` quoting, ⚠ marker and bold markup."""
    s = re.sub(r"^\s*>+\s*", "", line or "")
    s = s.replace("⚠", "").replace("**", "").strip()
    return re.sub(r"\s+", " ", s)


def _review_banner_blocks(text: str) -> list[list[str]]:
    """Review-banner blocks (banner + following `>` diagnosis lines)."""
    blocks: list[list[str]] = []
    lines = (text or "").splitlines()
    i, n = 0, len(lines)
    while i < n:
        if _REVIEW_BANNER_RE.match(lines[i]):
            blk = [lines[i]]
            i += 1
            while i < n and (_QUOTE_RE.match(lines[i]) or not lines[i].strip()):
                blk.append(lines[i])
                i += 1
            blocks.append(blk)
        else:
            i += 1
    return blocks


def _clean_point(line: str) -> str:
    """One banner/sidecar line -> display bullet, Thai/German/English auto-fail
    boilerplate removed (chunk label + points carry the diagnosis alone)."""
    s = re.sub(r"^\s*>+\s*", "", line or "")
    s = s.replace("⚠", "").replace("**", "")
    s = _THAI_SENTENCE_RE.sub("", s)
    s = _THAI_REASON_RE.sub("", s)
    s = _REVIEW_TAG_RE.sub("", s)
    s = _BANNER_CHUNK_PREFIX_RE.sub("", s)
    for rx in _BANNER_DETAIL_RES:
        s = rx.sub("", s)
    s = re.sub(r"\s+", " ", s).strip(" /—–-")
    return "" if s in ("", "⚠", "⚠️") else s.strip()


def _banner_chunk_label(title: str, fallback_idx: int) -> str:
    m = _CHUNK_NO_RE.search(title or "")
    return f"Chunk {m.group(1)}" if m else f"Chunk {fallback_idx + 1}"


def _clear_review_flags(text: str) -> str:
    """Drop review-needed markers + Rust review-banner blocks; keep chunks."""
    raw = (text or "").splitlines()
    lines: list[str] = []
    i, n = 0, len(raw)
    while i < n:
        if _REVIEW_BANNER_RE.match(raw[i]):
            # Skip the whole banner block (banner + `>` diagnoses + padding).
            i += 1
            while i < n and (_QUOTE_RE.match(raw[i]) or not raw[i].strip()):
                i += 1
            while lines and not lines[-1].strip():
                lines.pop()  # blank line that separated block from prose
            continue
        stripped = _REVIEW_NEEDED_RE.sub("", raw[i])
        if _REVIEW_NEEDED_RE.search(raw[i]) and not stripped.strip():
            i += 1
            continue  # marker-only line: drop it, keep genuine blank lines
        lines.append(stripped)
        i += 1
    out = "\n".join(lines)
    return out + "\n" if (text or "").endswith("\n") and not out.endswith("\n") else out


def _numbered_html(text: str, show_markers: bool, terms: tuple = (),
                   fallback_terms: tuple = ()) -> str:
    """Line-numbered gutter table; gutter is `user-select:none` for clean copy.
    Lexicon `terms` get blue inline highlights (none when empty); optional
    `fallback_terms` highlight only spans the first pass left plain."""
    rows = "".join(
        f"<tr><td style=\"{_GUTTER}\">{i}</td>"
        f"<td style=\"{_BODY}\">"
        f"{highlight_line_html(line, terms, fallback_terms) or '&nbsp;'}</td></tr>"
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
    ui.render_meta_pills([("chapters", str(len(entries))),
                          ("needs review", str(len(flagged)))])

    # Single compact toolbar: filter + chapter nav + marker toggle.
    filt_c, nav_c, mark_c = st.columns([3, 5, 1.4],
                                          vertical_alignment="bottom")
    with filt_c:
        mode = st.segmented_control("Chapter filter",
                                    ("NeedsReview only", "All chapters"),
                                    default="NeedsReview only",
                                    key="qa-filter") or "NeedsReview only"
    with mark_c:
        show_markers = st.toggle("Markers", value=False, key="qa-markers",
                                 help="Show honya markers + review banners inline.")

    chosen = flagged if mode == "NeedsReview only" else entries
    if not chosen:
        st.info("Nothing flagged — no chapter carries the review-needed marker.")
        return
    def _display(pid: str, vol_no: int, num: int, title: str) -> str:
        short = (title or "")[:40]
        tail = "…" if len(title or "") > 40 else ""
        return f"{pid} · Vol {vol_no:02} · ch {num:03} — {short}{tail}"

    labels = {(p["id"], v["number"], c["number"]): (p, v, c)
              for p, v, c in chosen}
    display = {k: _display(k[0], k[1], k[2], v[2].get("title") or "")
               for k, v in labels.items()}
    hint = str(st.session_state.get("_monitor_pick") or "")
    if hint:
        ordered = sorted(labels,
                         key=lambda k: str(labels[k][0].get("dir", "")) != hint)
        labels = {k: labels[k] for k in ordered}
        display = {k: display[k] for k in ordered}
    if st.session_state.get("qa-pick") not in labels:
        st.session_state.pop("qa-pick", None)
    nav_opts = list(labels)
    cur_idx = nav_opts.index(st.session_state["qa-pick"]) \
        if st.session_state.get("qa-pick") in nav_opts else 0
    with nav_c:
        sel_l, sel_m, sel_r = st.columns([1.2, 5, 1.2],
                                          vertical_alignment="bottom",
                                          gap="small")
        with sel_l:
            if st.button("Prev", icon=":material/chevron_left:", key="qa-prev",
                         disabled=cur_idx <= 0, width="stretch"):
                st.session_state["qa-pick"] = nav_opts[cur_idx - 1]
                st.rerun()
        with sel_m:
            proj, vol, ch = labels[st.selectbox(
                "Chapter", nav_opts, index=cur_idx, key="qa-pick",
                format_func=lambda k: display.get(k, str(k)))]
        with sel_r:
            if st.button("Next", icon=":material/chevron_right:", key="qa-next",
                         disabled=cur_idx >= len(nav_opts) - 1,
                         width="stretch"):
                st.session_state["qa-pick"] = nav_opts[cur_idx + 1]
                st.rerun()
    _render_case(Path(proj["dir"]), vol["number"], ch, show_markers)


def _render_case(proj_dir: Path, vol_no: int, ch: dict, show_markers: bool) -> None:
    from components.fs import atomic_write_text, bust_and_rerun

    vol_dir = proj_dir / f"Vol_{vol_no:02}"
    reasons_path = vol_dir / f"review-reasons-{ch['number']:02}.json"
    reasons = read_json_cached(str(reasons_path), mtime(reasons_path))
    raw = read_text_cached(str(vol_dir / "raw" / f"ch_{ch['number']:03}.md"),
                           mtime(vol_dir / "raw" / f"ch_{ch['number']:03}.md"))
    tra_path = vol_dir / "translated" / f"ch_{ch['number']:03}.md"
    tra = read_text_cached(str(tra_path), mtime(tra_path))
    edit_key = f"qa-edit-{vol_no}-{ch['number']}"
    blocks = _review_banner_blocks(tra or "")
    has_flags = (reasons is not None
                 or bool(_REVIEW_NEEDED_RE.search(tra or ""))
                 or bool(blocks))

    diagnoses: list = []
    for i, blk in enumerate(blocks):
        label = _banner_chunk_label(blk[0] if blk else "", i)
        points = [p for p in (_clean_point(b) for b in blk[1:]) if p]
        if label or points:
            diagnoses.append([label, points])
    if isinstance(reasons, dict) and reasons:
        order = sorted(reasons,
                       key=lambda k: int(k) if str(k).isdigit() else str(k))
        for idx in order:
            label = (f"Chunk {int(idx) + 1}"
                     if str(idx).isdigit() else f"Chunk {idx}")
            val = reasons[idx]
            lines = val.splitlines() if isinstance(val, str) else [str(val)]
            points = [p for p in (_clean_point(v) for v in lines) if p]
            for lbl_pts in diagnoses:  # merge sidecar into banner same chunk
                if lbl_pts[0] == label:
                    lbl_pts[1].extend(p for p in points if p not in lbl_pts[1])
                    break
            else:
                diagnoses.append([label, points])
    if diagnoses and not show_markers:
        st.subheader("Reviewer diagnoses")
        for label, points in diagnoses:
            body = f":material/warning: **{label}**" if label else ":material/warning:"
            if points:
                body += "\n\n" + "\n".join(f"- {p}" for p in points)
            st.warning(body)

    read_mode = (st.segmented_control(
        "Mode", ("Read (Highlighted)", "Edit Translation"),
        default="Read (Highlighted)",
        key=f"qa-mode-{vol_no}-{ch['number']}") or "Read (Highlighted)") \
        == "Read (Highlighted)"
    raw_terms, tra_terms = lexicon_highlights(proj_dir, vol_no)

    def _approve(key_suffix: str = "") -> None:
        if st.button("Approve & Clear Flag", icon=":material/check_circle:",
                     key=f"qa-approve-{vol_no}-{ch['number']}{key_suffix}",
                     disabled=not has_flags):
            try:
                atomic_write_text(tra_path, _clear_review_flags(tra or ""))
                bak = reasons_path.with_suffix(".json.cleared.bak")
                if reasons_path.exists():
                    os.replace(reasons_path, bak)
            except OSError as exc:
                st.error(f"approve failed: {exc}")
            else:
                bust_and_rerun("review flags cleared",
                               icon=":material/check_circle:")

    if read_mode:
        act_c, _spacer = st.columns([1, 2], gap="small")
        with act_c:
            _approve()
    else:
        st.text_area("Translated text", value=tra or "", key=edit_key,
                     height=420)
        eb1, eb2, _spacer = st.columns([1, 1, 2], gap="small")
        with eb1:
            if st.button("Save Translation", icon=":material/save:",
                         key=f"qa-save-{vol_no}-{ch['number']}"):
                draft = str(st.session_state.get(edit_key, tra or ""))
                try:
                    atomic_write_text(tra_path,
                                      draft if draft.endswith("\n")
                                      else draft + "\n")
                except OSError as exc:
                    st.error(f"save failed: {exc}")
                else:
                    bust_and_rerun("translation saved", icon=":material/save:")
        with eb2:
            _approve("-edit")

    if not read_mode:
        return
    left, right = st.columns(2)
    with left:
        st.markdown("**Raw (source)**")
        st.markdown(_numbered_html(raw or "(missing)", show_markers, raw_terms),
                    unsafe_allow_html=True)
    with right:
        st.markdown("**Translated**")
        st.markdown(_numbered_html(tra or "(missing)", show_markers, tra_terms,
                                    raw_terms),
                    unsafe_allow_html=True)
