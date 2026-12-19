"""Lexicon & Style editor: native tables for GLOSSARY / CHARACTERS, rule cards
for STYLE. Only the Markdown body above the `<!-- honya:data … -->` block is
edited — the machine block at the file end is preserved byte-identically by
`save_body_preserving_data` (atomic temp → flush → rename).

Merge rule: saving with an active filter never drops hidden rows — edited
view rows carry a view-local `_key` and are merged back into the full store.
"""

from __future__ import annotations

from pathlib import Path

import streamlit as st

from components import ui
from components.fs import (
    CATEGORY_OPTIONS,
    CHARACTER_COLS,
    GLOSSARY_COLS,
    GLOSSARY_POLICIES,
    STYLE_LINE_CAP,
    REGISTERS,
    _artifact_lang,
    _project_lang,
    is_blank_row,
    mtime,
    parse_characters_body,
    parse_glossary_body,
    parse_import_lines,
    parse_style_blocks,
    read_text_cached,
    render_characters_body,
    render_glossary_body,
    render_style_blocks,
    save_body_preserving_data,
    shelf_projects,
    split_data_block,
    style_line_count,
)

FILES = ("GLOSSARY.md", "CHARACTERS.md", "STYLE.md")
_SECTION_LABELS = {"GLOSSARY.md": "Glossary", "CHARACTERS.md": "Characters",
                   "STYLE.md": "Style"}


def _section_label(name: str) -> str:
    return _SECTION_LABELS.get(name, name)


GLOSSARY_MAIN = ("Source", "Target", "Category", "Protected", "Policy", "Notes")
GLOSSARY_ADV = ("Romaji", "DoNotTranslate", "Forbidden", "FirstCh")
CHARACTER_MAIN = ("Character", "Target", "Aliases", "Register", "Notes")

def _style_templates(lang: str) -> dict[str, str]:
    """Starter rule snippets in the project's target language (W3;
    generic/unknown codes fall back to the English set)."""
    de = {
        "Erzählstimme & Tempus": "- Erzählstimme und Tempus dieses Buchs hier festhalten.",
        "Anrede (Du/Sie)": "- Anrede: …",
        "Deutsche Typografie": "- Wörtliche Rede in „…“, Zitate im Zitat in ‚…‘.",
        "Eigennamen & Titel": "- Eigennamen und Titel: …",
    }
    en = {
        "Voice & tense": "- Record this book's narrative voice and tense here.",
        "Address forms": "- Address forms: … (honorifics, self-pronouns, forms of address)",
        "Typography": "- Direct speech in “…” quotes; keep punctuation consistent.",
        "Names & titles": "- Names and titles: … (spelling, order, established forms)",
    }
    table = {
        "de": de,
        "en": en,
        "fr": {
            "Voix et temps": "- Consignez ici la voix narrative et le temps de ce livre.",
            "Formes d'adresse": "- Formes d'adresse : … (honorifiques, pronoms, appellations)",
            "Typographie": "- Discours direct entre « … » ; ponctuation uniforme.",
            "Noms et titres": "- Noms et titres : … (orthographe, ordre, formes établies)",
        },
        "ja": {
            "語り口と時制": "- 本書の語り口と時制をここに記録してください。",
            "呼称": "- 呼称：…（敬称、自称、呼びかけ）",
            "表記": "- 会話文と引用符の規則、句読点を統一してください。",
            "名前と題名": "- 名前と題名：…（表記、順序、定型）",
        },
        "zh": {
            "叙述声音与时态": "- 在此记录本书的叙述声音与时态。",
            "称呼形式": "- 称呼形式：…（敬称、自称、称谓）",
            "排版标点": "- 直接引语与嵌套引号保持统一，标点一致。",
            "名称与标题": "- 名称与标题：…（拼写、顺序、既定形式）",
        },
        "ko": {
            "서술 목소리와 시제": "- 이 책의 서술 목소리와 시제를 여기에 기록하세요.",
            "호칭 형태": "- 호칭 형태: …(경어, 1인칭, 호칭)",
            "타이포그래피": "- 직접 화법과 중첩 인용 부호를 통일하고 구두점을 일관되게 유지하세요.",
            "이름과 제목": "- 이름과 제목: …(철자, 순서, 확립된 형태)",
        },
        "th": {
            "น้ำเสียงและกาล": "- บันทึกน้ำเสียงการเล่าและกาลของเรื่องไว้ที่นี่",
            "รูปแบบการเรียกขาน": "- รูปแบบการเรียกขาน: … (คำลงท้าย สรรพนามบุรุษที่ 1)",
            "ตัวพิมพ์และเครื่องหมายวรรคตอน": "- บทพูดใช้เครื่องหมายอัญประกาศอย่างสม่ำเสมอ",
            "ชื่อและชื่อเรื่อง": "- ชื่อและชื่อเรื่อง: … (การสะกด ลำดับ รูปแบบที่กำหนด)",
        },
    }
    return table.get(_artifact_lang(lang), en)


STYLE_TEMPLATES = _style_templates("de")


# ------------------------------------------------------------ state helpers ---
def _slot(skey: str, body: str, parse_fn):
    """Parse-once slot: `{body, rows, shown, next}`; `_key` tracks row identity
    across filtering so saves can merge instead of overwriting."""
    stt = st.session_state.setdefault("_lex_state", {})
    slot = stt.get(skey)
    if slot is None or slot.get("body") != body:
        rows = parse_fn(body)
        for i, r in enumerate(rows):
            r["_key"] = i + 1
        slot = {"body": body, "rows": rows, "shown": [], "next": len(rows) + 1}
        stt[skey] = slot
    return slot


def _ver(skey: str) -> int:
    return st.session_state.setdefault("_lex_ver", {}).setdefault(skey, 0)


def _bump(skey: str) -> None:
    st.session_state.setdefault("_lex_ver", {})[skey] = _ver(skey) + 1


def _save_body(path: Path, skey: str, new_body: str) -> None:
    try:
        save_body_preserving_data(path, new_body)
    except OSError as exc:
        st.error(f"save failed: {exc}")
    else:
        st.toast("saved — data block byte-identical", icon=":material/save:")
        _bump(skey)
        st.rerun()


def _segmented(label: str, options: list[str], key: str, default: str,
               format_func=None) -> str:
    """Single-choice segmented control (radio fallback); never returns None."""
    if hasattr(st, "segmented_control"):
        sel = st.segmented_control(label, options, key=key, default=default,
                                   format_func=format_func, width="stretch")
        return sel if sel is not None else default
    idx = options.index(default) if default in options else 0
    kw = {"format_func": format_func} if format_func is not None else {}
    return st.radio(label, options, key=key, horizontal=True, index=idx, **kw)


def _merge_view(full: list[dict], shown_ids: set, view: list, filtered: bool):
    """Merge edited (possibly filtered) view rows into the full store by `_key`.

    Returns None when identity is lost on a filtered view — the caller must
    then refuse the save so hidden rows are never lost.
    """
    view = [dict(r) for r in (view or [])]
    missing = [r for r in view if r.get("_key") in (None, "")]
    if missing and len(missing) == len(view):
        if filtered or len(view) != len(full):
            return None
        for r, f in zip(view, full):  # `_key` column dropped: positional pairing
            r["_key"] = f.get("_key")
        missing = []
    nxt = max([int(r.get("_key") or 0) for r in full] + [0]) + 1
    for r in missing:
        r["_key"] = nxt
        nxt += 1
    if not filtered:
        return view
    by_id = {r.get("_key"): r for r in view}
    out = []
    for r in full:
        k = r.get("_key")
        if k in by_id:
            out.append(by_id.pop(k))
        elif k not in shown_ids:
            out.append(r)  # hidden by the filter -> keep untouched
        # else: deleted from the filtered view -> drop
    out.extend(by_id.values())  # brand-new rows land at the end
    return out


_FILTER_LOST_MSG = ("Filter is active and row identity was lost — "
                    "save refused so no rows are lost.")


def _commit_merge(slot: dict, full: list[dict], edited: list, filtered: bool) -> list | None:
    """Fold an edited view back into the slot store (refuses save on identity loss)."""
    merged = _merge_view(full, set(slot["shown"]), edited, filtered)
    if merged is not None:
        slot["rows"] = merged
    elif filtered:
        st.error(_FILTER_LOST_MSG)
    return merged


def _paste_import(slot: dict, skey: str, kind: str, placeholder: str) -> None:
    """Import / Paste popover shared by the table editors (empty + filled)."""
    with st.popover("Import / Paste", icon=":material/content_paste:",
                    width="stretch"):
        st.caption(f"Format: `{placeholder}` lines or Markdown table rows.")
        pasted = st.text_area("Paste entries", placeholder=placeholder,
                              height=140, key=f"lex-paste-{skey}")
        if st.button("Import entries", key=f"lex-paste-go-{skey}",
                     icon=":material/upload:", type="primary",
                     disabled=not pasted.strip(),
                     width="stretch") and pasted.strip():
            added = parse_import_lines(pasted, kind)
            for r in added:
                r["_key"] = slot["next"]
                slot["next"] += 1
            slot["rows"] = [*slot["rows"], *added]
            _bump(skey)
            st.rerun()


def _first_entry_button(slot: dict, skey: str, blank: dict) -> None:
    """`+ Add First Entry` for the zero-entry empty state (no tall grid)."""
    if st.button("Add first entry", icon=":material/add:", type="primary",
                 key=f"lex-first-{skey}", width="stretch"):
        blank["_key"] = slot["next"]
        slot["next"] += 1
        slot["rows"] = [blank]
        _bump(skey)
        st.rerun()


def _synced_badge() -> None:
    """Shared metadata status tag shown next to save actions."""
    st.markdown(ui.pill("Metadata synced", "Healthy"),
                unsafe_allow_html=True)


def _raw_editor(path: Path, skey: str, body: str, filename: str,
                note: str = "") -> None:
    """Raw Markdown mode shared by GLOSSARY / CHARACTERS / STYLE."""
    with st.container(border=True):
        st.caption(note or "Raw Markdown — saving keeps the trailing "
                           "`honya:data` block byte-identical.")
        edited = st.text_area(f"{filename} (raw)", value=body, height=420,
                              key=f"lex-rawtext-{skey}",
                              label_visibility="collapsed")
        c1, c2 = st.columns([1.2, 3], gap="small", vertical_alignment="center")
        with c1:
            save = st.button(f"Save {filename}", key=f"lex-rawsave-{skey}",
                             icon=":material/save:", type="primary",
                             width="stretch")
        with c2:
            _synced_badge()
        if save:
            _save_body(path, skey, edited)


def _save_bar(label: str, key: str, disabled: bool = False,
              filtered: bool = False) -> bool:
    """Bottom save bar shared by the table and style editors."""
    with st.container(border=True):
        c1, c2 = st.columns([1.2, 3], gap="small", vertical_alignment="center")
        with c1:
            clicked = st.button(label, key=key, icon=":material/save:",
                                type="primary", disabled=disabled,
                                width="stretch")
        with c2:
            _synced_badge()
            if disabled:
                st.caption(":red[Save disabled — see warning above.]")
            elif filtered:
                st.caption("Filter active — hidden rows are kept when saving.")
    return clicked


def _table_height(n: int) -> int:
    """Editor height that grows with the row count (never 11 tall empties)."""
    return min(640, max(180, (n + 1) * 38 + 42))


def _match_query(r: dict, q: str) -> bool:
    if not q:
        return True
    q = q.casefold()
    return any(q in str(v or "").casefold() for v in r.values())


# ------------------------------------------------------------------ glossary ---
@st.fragment
def _glossary_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    st.subheader("Glossary")
    st.caption("Terms and names that must translate consistently. Inline edits "
               "are written to `GLOSSARY.md`; the trailing data block is kept.")
    t1, t2, t3 = st.columns([1.1, 1.6, 2.4], vertical_alignment="bottom")
    with t1:
        raw_mode = st.toggle("Raw Markdown", key=f"lex-raw-{skey}",
                             help="Edit the raw GLOSSARY.md body.")
    with t2:
        adv = st.toggle("Advanced columns", key=f"lex-adv-{skey}",
                        help="Show Romaji, DoNotTranslate, Forbidden, and FirstCh.")
    if raw_mode:
        _raw_editor(path, skey, body, "GLOSSARY.md")
        return

    slot = _slot(skey, body, parse_glossary_body)
    full = slot["rows"]
    if not full:
        ui.render_empty_state(
            ":material/book:", "No glossary entries yet",
            "Add terms here so names and key words translate consistently.",
            in_card=True)
        e1, e2, _ = st.columns([1.2, 1.2, 2.4], gap="small")
        with e1:
            _first_entry_button(slot, skey, {"Source": "", "Target": "",
                                             "Romaji": "", "Category": "",
                                             "Policy": "preferred",
                                             "Protected": False,
                                             "DoNotTranslate": False,
                                             "Forbidden": "", "FirstCh": "",
                                             "Notes": ""})
        with e2:
            _paste_import(slot, skey, "glossary",
                          "Source | Target | Category")
        return

    with t3:
        a1, a2 = st.columns(2, gap="small")
        with a1:
            with st.popover(":material/add: Add term", width="stretch"):
                ns = st.text_input("Source *", key=f"lex-add-s-{skey}")
                nt = st.text_input("Target", key=f"lex-add-t-{skey}")
                nc = st.selectbox("Category", list(CATEGORY_OPTIONS),
                                  key=f"lex-add-c-{skey}")
                np_ = st.selectbox("Policy", list(GLOSSARY_POLICIES),
                                   key=f"lex-add-p-{skey}")
                nprot = st.checkbox(
                    "Protected", key=f"lex-add-prot-{skey}",
                    help="Locks the entry against automatic overwriting.")
                nn = st.text_input("Context / Notes", key=f"lex-add-n-{skey}")
                if st.button("Add term", key=f"lex-add-go-{skey}",
                             icon=":material/add:", type="primary",
                             width="stretch"):
                    if not ns.strip():
                        st.error("Source is required.")
                    else:
                        slot["rows"] = [
                            {"Source": ns.strip(), "Target": nt.strip(),
                             "Romaji": "", "Category": nc, "Policy": np_,
                             "Protected": bool(nprot),
                             "DoNotTranslate": np_ == "do-not-translate",
                             "Forbidden": "", "FirstCh": "",
                             "Notes": nn.strip(),
                             "_key": slot["next"]}, *slot["rows"]]
                        slot["next"] += 1
                        _bump(skey)
                        st.rerun()
        with a2:
            _paste_import(slot, skey, "glossary",
                          "Source | Target | Category")

    with st.container(border=True):
        fq1, fq2, fq3 = st.columns([3, 2, 2], vertical_alignment="bottom")
        with fq1:
            q = st.text_input("Search", key=f"lex-q-{skey}",
                              placeholder="Source, target, category, notes …")
        with fq2:
            scope = _segmented("Scope", ["All", "Protected only"],
                               key=f"lex-scope-{skey}", default="All")
        with fq3:
            cats = sorted({str(r.get("Category", "") or "")
                           for r in full} - {""})
            catf = st.selectbox("Category", ["All", *cats],
                                key=f"lex-catf-{skey}")
    filtered = bool(q.strip()) or scope != "All" or catf != "All"
    shown = [r for r in full
             if _match_query(r, q.strip())
             and (scope == "All" or r.get("Protected") is True)
             and (catf == "All" or str(r.get("Category", "")) == catf)]
    slot["shown"] = [r.get("_key") for r in shown]
    st.caption(f"Showing **{len(shown)}** of **{len(full)}** entries."
               + (" Filter active — hidden rows are kept when saving."
                  if filtered else ""))

    # Legacy categories outside the fixed list stay selectable (no data loss).
    cat_opts = list(CATEGORY_OPTIONS) + sorted(
        {c for c in cats if c not in CATEGORY_OPTIONS})
    cfg = {
        "Source": st.column_config.TextColumn("Source", width="medium",
                                              required=True),
        "Target": st.column_config.TextColumn("Target", width="medium",
                                              required=True),
        "Category": st.column_config.SelectboxColumn(
            "Category", width="small", options=cat_opts),
        "Protected": st.column_config.CheckboxColumn(
            "Protected", help="Locks the entry against automatic overwriting."),
        "Policy": st.column_config.SelectboxColumn(
            "Policy", width="small", options=list(GLOSSARY_POLICIES),
            help="strict = hard-locked; do-not-translate = never translate."),
        "Notes": st.column_config.TextColumn("Context / Notes", width="large"),
        "Romaji": st.column_config.TextColumn("Romaji", width="small"),
        "DoNotTranslate": st.column_config.CheckboxColumn("Do-not-translate"),
        "Forbidden": st.column_config.TextColumn("Forbidden", width="medium",
                                                 help="Comma-separated."),
        "FirstCh": st.column_config.TextColumn("First Ch", width="small"),
    }
    order = list(GLOSSARY_MAIN) + (list(GLOSSARY_ADV) if adv else [])
    wkey = f"lex-ed-{skey}-v{_ver(skey)}"
    edited = st.data_editor(
        shown, column_order=order, column_config=cfg, num_rows="dynamic",
        height=_table_height(len(shown)), width="stretch",
        hide_index=True, key=wkey)
    merged = _commit_merge(slot, full, edited, filtered)

    if _save_bar("Save GLOSSARY.md", f"lex-save-{skey}",
                 disabled=merged is None, filtered=filtered) \
            and merged is not None:
        kept = [r for r in merged if not is_blank_row(r)]
        _save_body(path, skey, render_glossary_body(kept, _artifact_lang(_project_lang(path.parent))))


# ---------------------------------------------------------------- characters ---
@st.fragment
def _characters_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    st.subheader("Characters")
    st.caption("Cast names and readings. List every reading in **Aliases** "
               "(comma-separated, e.g. `Klein, Herr Klein`) — bare first names "
               "are highlighted blue in the QA reader.")
    t1, _t2, t3 = st.columns([1.1, 1.6, 2.4], vertical_alignment="bottom")
    with t1:
        raw_mode = st.toggle("Raw Markdown", key=f"lex-raw-{skey}",
                             help="Edit the raw CHARACTERS.md body.")
    if raw_mode:
        _raw_editor(path, skey, body, "CHARACTERS.md")
        return

    slot = _slot(skey, body, parse_characters_body)
    full = slot["rows"]
    if not full:
        ui.render_empty_state(
            ":material/person:", "No characters yet",
            "Add the cast here so names stay consistent across chapters.",
            in_card=True)
        e1, e2, _ = st.columns([1.2, 1.2, 2.4], gap="small")
        with e1:
            _first_entry_button(slot, skey, {"ID": "", "Character": "",
                                             "Target": "", "Romaji": "",
                                             "Gender": "", "Honorific": "",
                                             "Register": "", "Relations": "",
                                             "FirstCh": "", "Notes": "",
                                             "Aliases": ""})
        with e2:
            _paste_import(slot, skey, "characters",
                          "Character | Target | Aliases")
        return

    with t3:
        a1, a2 = st.columns(2, gap="small")
        with a1:
            with st.popover(":material/add: Add character", width="stretch"):
                nc = st.text_input("Character *", key=f"lex-add-c-{skey}")
                nt = st.text_input("Target Name", key=f"lex-add-t-{skey}")
                na = st.text_input("Aliases (comma-separated)",
                                   key=f"lex-add-a-{skey}",
                                   help="Add bare first names here (e.g. Klein) "
                                        "so the reader highlights them blue.")
                nr = st.selectbox("Register", list(REGISTERS),
                                  key=f"lex-add-r-{skey}")
                nn = st.text_input("Role / Notes", key=f"lex-add-n-{skey}")
                if st.button("Add character", key=f"lex-add-go-{skey}",
                             icon=":material/add:", type="primary",
                             width="stretch"):
                    if not nc.strip():
                        st.error("Character is required.")
                    else:
                        slot["rows"] = [
                            {"ID": "", "Character": nc.strip(),
                             "Target": nt.strip(), "Romaji": "",
                             "Gender": "", "Honorific": "",
                             "Register": "" if nr == "—" else nr,
                             "Relations": "", "FirstCh": "",
                             "Notes": nn.strip(), "Aliases": na.strip(),
                             "_key": slot["next"]}, *slot["rows"]]
                        slot["next"] += 1
                        _bump(skey)
                        st.rerun()
        with a2:
            _paste_import(slot, skey, "characters",
                          "Character | Target | Aliases")

    with st.container(border=True):
        q = st.text_input("Search", key=f"lex-q-{skey}",
                          placeholder="Character, target name, notes …")
    filtered = bool(q.strip())
    shown = [r for r in full if _match_query(r, q.strip())]
    slot["shown"] = [r.get("_key") for r in shown]
    st.caption(f"Showing **{len(shown)}** of **{len(full)}** characters."
               + (" Filter active — hidden rows are kept when saving."
                  if filtered else ""))

    exotic = {str(r.get("Register", "") or "")
              for r in full} - {"", "Du", "Sie", "—"}
    if exotic:
        reg_col = st.column_config.TextColumn(
            "Register", width="small",
            help="Non-standard values present — editable as text.")
    else:
        reg_col = st.column_config.SelectboxColumn(
            "Register", width="small", options=list(REGISTERS))
    cfg = {
        "Character": st.column_config.TextColumn("Character", width="medium",
                                                 required=True),
        "Target": st.column_config.TextColumn("Target Name", width="medium"),
        "Aliases": st.column_config.TextColumn(
            "Aliases", width="medium",
            help="Comma-separated readings — add bare first names (e.g. "
                 "Klein) so the reader highlights them blue."),
        "Register": reg_col,
        "Notes": st.column_config.TextColumn("Role / Notes", width="large"),
    }
    wkey = f"lex-ed-{skey}-v{_ver(skey)}"
    edited = st.data_editor(
        shown, column_order=list(CHARACTER_MAIN), column_config=cfg,
        num_rows="dynamic", height=_table_height(len(shown)),
        width="stretch", hide_index=True, key=wkey)
    merged = _commit_merge(slot, full, edited, filtered)

    if _save_bar("Save CHARACTERS.md", f"lex-save-{skey}",
                 disabled=merged is None, filtered=filtered) \
            and merged is not None:
        kept = [r for r in merged if not is_blank_row(r)]
        _save_body(path, skey, render_characters_body(kept, _artifact_lang(_project_lang(path.parent))))


# --------------------------------------------------------------------- style ---
def _style_slot(skey: str, body: str) -> dict:
    stt = st.session_state.setdefault("_lex_state", {})
    slot = stt.get(skey)
    if slot is None or slot.get("body") != body:
        blocks = parse_style_blocks(body)
        slot = {"body": body, "blocks": blocks,
                "rules": [t for k, t in blocks if k == "rule"]}
        stt[skey] = slot
    return slot


def _harvest_style(skey: str, rules: list[str]) -> list[str]:
    ver = _ver(skey)
    return [str(st.session_state.get(f"{skey}-rule-v{ver}-{i}", d) or "")
            for i, d in enumerate(rules)]


def _save_style(path: Path, skey: str, blocks: list[tuple[str, str]],
                rules: list[str]) -> None:
    """Harvest live rule edits and save them over the preserved block skeleton."""
    kept = [r for r in _harvest_style(skey, rules) if r.strip()]
    _save_body(path, skey, render_style_blocks(blocks, kept))


def _style_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    st.subheader("Style Rules")
    st.caption("Writing and formatting rules rendered into `STYLE.md`. Rules "
               "enter the model prompt, so stay within the line budget.")
    t1, _t2, t3 = st.columns([1.1, 1.6, 2.4], vertical_alignment="bottom")
    with t1:
        raw_mode = st.toggle(
            "Raw Markdown", key=f"lex-raw-{skey}",
            help=f"Edit the raw STYLE.md body (budget: {STYLE_LINE_CAP} lines max).")
    if raw_mode:
        _raw_editor(path, skey, body, "STYLE.md",
                    note=f"Raw Markdown · style budget: {STYLE_LINE_CAP} lines max.")
        return

    slot = _style_slot(skey, body)
    blocks, ver = slot["blocks"], _ver(skey)

    with t3:
        act1, act2 = st.columns(2, gap="small")
        with act1:
            new_key = f"{skey}-new-v{ver}"
            with st.popover(":material/add: Add Rule", width="stretch"):
                st.caption("Start from a template or write a custom rule.")
                for name, tpl in _style_templates(_artifact_lang(_project_lang(path.parent))).items():
                    if st.button(name, key=f"{skey}-tpl-{ver}-{name}",
                                 width="stretch"):
                        st.session_state[new_key] = tpl
                        st.rerun()
                st.text_area("New rule", key=new_key, height=100,
                             placeholder="Rule text … (multi-line allowed)")
                if st.button("Add rule", key=f"{skey}-add-go",
                             icon=":material/add:", type="primary",
                             width="stretch"):
                    addition = str(st.session_state.get(new_key, "") or "").rstrip()
                    if not addition.strip():
                        st.error("Rule text is empty.")
                    else:
                        slot["rules"] = (
                            _harvest_style(skey, slot["rules"]) + [addition])
                        st.session_state[new_key] = ""
                        _bump(skey)
                        st.rerun()
        with act2:
            if st.button("Save", icon=":material/save:", key=f"{skey}-save-top",
                         width="stretch"):
                _save_style(path, skey, blocks, slot["rules"])

    fixed = [t for k, t in blocks if k == "fixed"]
    with st.expander(f"Header & structure ({len(fixed)} lines, preserved)"):
        st.markdown("\n".join(fixed) if [t for t in fixed if t.strip()]
                    else "_No header present._")

    current = _harvest_style(skey, slot["rules"])
    preview = render_style_blocks(blocks, [r for r in current if r.strip()])
    total = style_line_count(preview)
    with st.container(border=True):
        if total < STYLE_LINE_CAP - 7:
            st.markdown(f":green[{total} / {STYLE_LINE_CAP} lines used]")
        elif total <= STYLE_LINE_CAP:
            st.markdown(f":orange[{total} / {STYLE_LINE_CAP} lines used]")
        else:
            st.markdown(f":red[{total} / {STYLE_LINE_CAP} lines used — "
                        "over the limit, shoya truncates the KV prefix!]")
        st.progress(min(total / STYLE_LINE_CAP, 1.0))

    if not slot["rules"]:
        ui.render_empty_state(
            ":material/format_quote:", "No style rules yet",
            "Use Add Rule to write a rule or pick a template.",
            in_card=True)
    for i, text in enumerate(slot["rules"]):
        key = f"{skey}-rule-v{ver}-{i}"
        with st.container(border=True):
            head = st.columns([6, 1, 1, 1], gap="small",
                              vertical_alignment="center")
            with head[0]:
                st.markdown(f"**Rule #{i + 1}**")
            up = head[1].button("Up", icon=":material/arrow_upward:",
                                key=f"{key}-up", disabled=i == 0,
                                width="stretch")
            down = head[2].button("Down", icon=":material/arrow_downward:",
                                  key=f"{key}-dn",
                                  disabled=i == len(slot["rules"]) - 1,
                                  width="stretch")
            delete = head[3].button("Delete", icon=":material/delete:",
                                    key=f"{key}-del", width="stretch")
            if up or down or delete:
                rules = _harvest_style(skey, slot["rules"])
                if up:
                    rules[i - 1], rules[i] = rules[i], rules[i - 1]
                elif down:
                    rules[i + 1], rules[i] = rules[i], rules[i + 1]
                else:
                    rules.pop(i)
                slot["rules"] = rules
                _bump(skey)
                st.rerun()
            lines = max(len(str(st.session_state.get(key, text)).splitlines()), 1)
            st.text_area(f"Rule #{i + 1}", value=text, key=key,
                         label_visibility="collapsed",
                         height=min(max(96, 28 * lines + 24), 320))

    if _save_bar("Save STYLE.md", f"lex-save-{skey}"):
        _save_style(path, skey, blocks, slot["rules"])


# ------------------------------------------------------------------------ view ---
def render(shelf: Path) -> None:
    ui.render_page_header(
        "Lexicon & Style Editor",
        "Glossary terms, character names, and writing rules for this project.")

    projects = shelf_projects(shelf)
    if not projects:
        ui.render_empty_state(
            ":material/library_books:", "No projects on this shelf",
            "Import a book or check the shelf directory.")
        return
    with st.container(border=True):
        c1, c2, c3 = st.columns([2.2, 1.8, 2.6], vertical_alignment="bottom")
        labels = [p.get("title") or p.get("id") for p in projects]
        with c1:
            sel = st.selectbox("Project", labels, key="lex-proj")
        proj = next(p for p in projects
                    if (p.get("title") or p.get("id")) == sel)
        vol_dirs = sorted((shelf / proj["id"]).glob("Vol_*"))
        vlabel = [f"Project root ({proj['id']})",
                  *[f"Vol_{d.name.split('_', 1)[1]}" for d in vol_dirs]]
        with c2:
            vsel = st.selectbox("Volume", vlabel, key="lex-vol")
        with c3:
            picked = _segmented("Section", list(FILES), key="lex-file",
                                default=FILES[0], format_func=_section_label)
            name = picked if picked in FILES else FILES[0]
    base = shelf / proj["id"] if vsel.startswith("Project") \
        else shelf / proj["id"] / f"Vol_{vsel.split('_', 1)[1]}"
    skey = f"{proj['id']}/{vsel}/{name}"
    path = base / name
    raw = read_text_cached(str(path), mtime(path))
    if raw is None or not path.is_file():
        ui.render_empty_state(
            ":material/file_off:", f"{name} not found",
            "No such file in the selected folder yet. Create it in the "
            "project or volume directory to edit it here.")
        return
    try:
        rel = path.relative_to(shelf)
    except ValueError:
        rel = path
    st.caption(f"Editing `{rel}` — saves keep the trailing `honya:data` "
               "block byte-identical.")
    body, data = split_data_block(raw)

    if name == "GLOSSARY.md":
        _glossary_editor(path, body, data, skey)
    elif name == "CHARACTERS.md":
        _characters_editor(path, body, data, skey)
    else:
        _style_editor(path, body, data, skey)
