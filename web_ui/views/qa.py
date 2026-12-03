"""QA & Reader: NeedsReview chapters with diagnoses + raw/translated diff."""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components.fs import mtime, read_json_cached, read_text_cached, shelf_projects


def render(shelf: Path) -> None:
    st.header(":material/fact_check: QA & Reader")
    projects = shelf_projects(shelf)
    if not projects:
        st.info("No projects found.")
        return
    flagged = [(p, v, c)
               for p in projects for v in p["volumes"] for c in v["chapters"]
               if c["status"] == "NeedsReview"]
    if not flagged:
        st.success("Nothing flagged — no chapter carries the review-needed marker.")
        return

    st.caption(f"{len(flagged)} chapter(s) with `NeedsReview` flag")
    labels = {f"{p['id']} · Vol {v['number']:02} · ch {c['number']:03} — {c['title'][:40]}": (p, v, c)
              for p, v, c in flagged}
    proj, vol, ch = labels[st.selectbox("Flagged chapter", list(labels), key="qa-pick")]
    _render_case(Path(proj["dir"]), vol["number"], ch)


def _render_case(proj_dir: Path, vol_no: int, ch: dict) -> None:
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
    left, right = st.columns(2)
    with left:
        st.markdown("**Raw (source)**")
        st.text(raw or "(missing)")
    with right:
        st.markdown("**Translated**")
        st.text(tra or "(missing)")
