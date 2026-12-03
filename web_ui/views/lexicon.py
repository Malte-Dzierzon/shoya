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

from components.fs import (
    CATEGORY_OPTIONS,
    CHARACTER_COLS,
    GLOSSARY_COLS,
    GLOSSARY_POLICIES,
    STYLE_LINE_CAP,
    REGISTERS,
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
    split_body_data,
    style_line_count,
)

FILES = ("GLOSSARY.md", "CHARACTERS.md", "STYLE.md")

GLOSSARY_MAIN = ("Source", "Target", "Category", "Protected", "Policy", "Notes")
GLOSSARY_ADV = ("Romaji", "DoNotTranslate", "Forbidden", "FirstCh")
CHARACTER_MAIN = ("Character", "Target", "Aliases", "Register", "Notes")

STYLE_TEMPLATES = {
    "Erzählstimme & Tempus": "- Erzählstimme und Tempus dieses Buchs hier festhalten.",
    "Anrede (Du/Sie)": "- Anrede: …",
    "Deutsche Typografie": "- Wörtliche Rede in „…“, Zitate im Zitat in ‚…‘.",
    "Eigennamen & Titel": "- Eigennamen und Titel: …",
}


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
        st.success("saved — data block byte-identical")
        _bump(skey)
        st.rerun()


def _pills(label: str, options: list[str], key: str, default: str) -> str:
    """Pill selector (segmented control with radio fallback)."""
    if hasattr(st, "segmented_control"):
        sel = st.segmented_control(label, options, key=key, default=default)
        return sel if sel is not None else default
    idx = options.index(default) if default in options else 0
    return st.radio(label, options, key=key, horizontal=True, index=idx)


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


def _table_height(n: int, lo: int, hi: int) -> int:
    return min(max(n * 40 + 68, lo), hi)


def _match_query(r: dict, q: str) -> bool:
    if not q:
        return True
    q = q.casefold()
    return any(q in str(v or "").casefold() for v in r.values())


# ------------------------------------------------------------------ glossary ---
def _glossary_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    if st.toggle("Raw Markdown Mode", key=f"lex-raw-{skey}"):
        edited = st.text_area("GLOSSARY.md (raw)", value=body, height=420,
                              key=f"lex-rawtext-{skey}")
        if st.button("Save GLOSSARY.md", key=f"lex-rawsave-{skey}",
                     icon=":material/save:"):
            _save_body(path, skey, edited)
        return

    slot = _slot(skey, body, parse_glossary_body)
    full = slot["rows"]

    fq1, fq2, fq3 = st.columns([3, 2, 2])
    with fq1:
        q = st.text_input("Search", key=f"lex-q-{skey}",
                          placeholder="Source, Target, Notes …")
    with fq2:
        scope = _pills("Scope", ["All", "Protected only"], key=f"lex-scope-{skey}",
                       default="All")
    with fq3:
        cats = sorted({str(r.get("Category", "") or "")
                       for r in full} - {""})
        catf = st.selectbox("Category", ["All", *cats], key=f"lex-catf-{skey}")
    filtered = bool(q.strip()) or scope != "All" or catf != "All"
    shown = [r for r in full
             if _match_query(r, q.strip())
             and (scope == "All" or r.get("Protected") is True)
             and (catf == "All" or str(r.get("Category", "")) == catf)]
    slot["shown"] = [r.get("_key") for r in shown]

    with st.expander("+ Add Term"):
        a1, a2 = st.columns(2)
        with a1:
            ns = st.text_input("Source *", key=f"lex-add-s-{skey}")
            nt = st.text_input("Target", key=f"lex-add-t-{skey}")
            nc = st.selectbox("Category", list(CATEGORY_OPTIONS),
                              key=f"lex-add-c-{skey}")
        with a2:
            np = st.selectbox("Policy", list(GLOSSARY_POLICIES),
                              key=f"lex-add-p-{skey}")
            nprot = st.checkbox("Protected", key=f"lex-add-prot-{skey}")
            nn = st.text_input("Context / Notes", key=f"lex-add-n-{skey}")
        if st.button("Add term", key=f"lex-add-go-{skey}",
                     icon=":material/add:"):
            if not ns.strip():
                st.error("Source is required.")
            else:
                slot["rows"] = [{"Source": ns.strip(), "Target": nt.strip(),
                                 "Romaji": "", "Category": nc, "Policy": np,
                                 "Protected": bool(nprot),
                                 "DoNotTranslate": np == "do-not-translate",
                                 "Forbidden": "", "FirstCh": "",
                                 "Notes": nn.strip(),
                                 "_key": slot["next"]}, *slot["rows"]]
                slot["next"] += 1
                _bump(skey)
                st.rerun()

    adv = st.toggle("Show advanced columns (Romaji, Forbidden, First Ch)",
                    key=f"lex-adv-{skey}")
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
            "Protected", help="Sperrt den Eintrag gegen automatisches Überschreiben."),
        "Policy": st.column_config.SelectboxColumn(
            "Policy", width="small", options=list(GLOSSARY_POLICIES),
            help="strict = hart gesperrt; do-not-translate = nicht übersetzen."),
        "Notes": st.column_config.TextColumn("Context / Notes", width="large"),
        "Romaji": st.column_config.TextColumn("Romaji", width="small"),
        "DoNotTranslate": st.column_config.CheckboxColumn("Do-not-translate"),
        "Forbidden": st.column_config.TextColumn("Forbidden", width="medium",
                                                 help="Kommagetrennt."),
        "FirstCh": st.column_config.TextColumn("First Ch", width="small"),
    }
    order = list(GLOSSARY_MAIN) + (list(GLOSSARY_ADV) if adv else [])
    wkey = f"lex-ed-{skey}-v{_ver(skey)}"
    edited = st.data_editor(
        shown, column_order=order, column_config=cfg, num_rows="dynamic",
        height=_table_height(len(shown), 280, 920), width="stretch",
        hide_index=True, key=wkey)
    merged = _merge_view(full, set(slot["shown"]), edited, filtered)
    if merged is not None:
        slot["rows"] = merged
    elif filtered:
        st.error("Filter aktiv und Zeilen-Identität verloren — "
                 "Save verweigert, damit keine Zeilen verloren gehen.")

    with st.expander("Import / Paste Entries"):
        pasted = st.text_area("Paste entries",
                              placeholder="Source | Target | Category",
                              key=f"lex-paste-{skey}")
        if st.button("Import", key=f"lex-paste-go-{skey}",
                     icon=":material/upload:") and pasted.strip():
            added = parse_import_lines(pasted, "glossary")
            base = slot["rows"] if merged is None else merged
            for r in added:
                r["_key"] = slot["next"]
                slot["next"] += 1
            slot["rows"] = [*base, *added]
            _bump(skey)
            st.rerun()
        st.caption("Format: `Source | Target | Category` oder Markdown-Tabellenzeilen.")

    c1, c2 = st.columns([1, 3])
    with c1:
        if st.button("Save GLOSSARY.md", key=f"lex-save-{skey}",
                     icon=":material/save:", disabled=merged is None):
            kept = [r for r in merged if not is_blank_row(r)]
            _save_body(path, skey, render_glossary_body(kept))
    with c2:
        st.caption("honya:data: " + ("present" if data else "missing")
                   + (" · Filter aktiv — versteckte Zeilen bleiben erhalten"
                      if filtered else ""))


# ---------------------------------------------------------------- characters ---
def _characters_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    if st.toggle("Raw Markdown Mode", key=f"lex-raw-{skey}"):
        edited = st.text_area("CHARACTERS.md (raw)", value=body, height=420,
                              key=f"lex-rawtext-{skey}")
        if st.button("Save CHARACTERS.md", key=f"lex-rawsave-{skey}",
                     icon=":material/save:"):
            _save_body(path, skey, edited)
        return

    slot = _slot(skey, body, parse_characters_body)
    full = slot["rows"]

    q = st.text_input("Search", key=f"lex-q-{skey}",
                      placeholder="Character, target name, notes …")
    filtered = bool(q.strip())
    shown = [r for r in full if _match_query(r, q.strip())]
    slot["shown"] = [r.get("_key") for r in shown]

    with st.expander("+ Add Character"):
        a1, a2 = st.columns(2)
        with a1:
            nc = st.text_input("Character *", key=f"lex-add-c-{skey}")
            nt = st.text_input("Target Name", key=f"lex-add-t-{skey}")
        with a2:
            na = st.text_input("Aliases (kommagetrennt)",
                               key=f"lex-add-a-{skey}")
            nr = st.selectbox("Register", list(REGISTERS),
                              key=f"lex-add-r-{skey}")
            nn = st.text_input("Role / Notes", key=f"lex-add-n-{skey}")
        if st.button("Add character", key=f"lex-add-go-{skey}",
                     icon=":material/add:"):
            if not nc.strip():
                st.error("Character is required.")
            else:
                slot["rows"] = [{"ID": "", "Character": nc.strip(),
                                 "Target": nt.strip(), "Romaji": "",
                                 "Gender": "", "Honorific": "",
                                 "Register": "" if nr == "—" else nr,
                                 "Relations": "", "FirstCh": "",
                                 "Notes": nn.strip(), "Aliases": na.strip(),
                                 "_key": slot["next"]}, *slot["rows"]]
                slot["next"] += 1
                _bump(skey)
                st.rerun()

    exotic = {str(r.get("Register", "") or "")
              for r in full} - {"", "Du", "Sie", "—"}
    if exotic:
        reg_col = st.column_config.TextColumn(
            "Register", width="small",
            help="Fremdwerte vorhanden — als Text editierbar.")
    else:
        reg_col = st.column_config.SelectboxColumn(
            "Register", width="small", options=list(REGISTERS))
    cfg = {
        "Character": st.column_config.TextColumn("Character", width="medium",
                                                 required=True),
        "Target": st.column_config.TextColumn("Target Name", width="medium"),
        "Aliases": st.column_config.TextColumn(
            "Aliases", width="medium",
            help="Kommagetrennt; bloßer Vorname für Namens-Matching."),
        "Register": reg_col,
        "Notes": st.column_config.TextColumn("Role / Notes", width="large"),
    }
    wkey = f"lex-ed-{skey}-v{_ver(skey)}"
    edited = st.data_editor(
        shown, column_order=list(CHARACTER_MAIN), column_config=cfg,
        num_rows="dynamic", height=_table_height(len(shown), 260, 850),
        width="stretch", hide_index=True, key=wkey)
    merged = _merge_view(full, set(slot["shown"]), edited, filtered)
    if merged is not None:
        slot["rows"] = merged
    elif filtered:
        st.error("Filter aktiv und Zeilen-Identität verloren — "
                 "Save verweigert, damit keine Zeilen verloren gehen.")

    with st.expander("Import / Paste Entries"):
        pasted = st.text_area("Paste entries",
                              placeholder="Character | Target | Aliases",
                              key=f"lex-paste-{skey}")
        if st.button("Import", key=f"lex-paste-go-{skey}",
                     icon=":material/upload:") and pasted.strip():
            added = parse_import_lines(pasted, "characters")
            base = slot["rows"] if merged is None else merged
            for r in added:
                r["_key"] = slot["next"]
                slot["next"] += 1
            slot["rows"] = [*base, *added]
            _bump(skey)
            st.rerun()

    c1, c2 = st.columns([1, 3])
    with c1:
        if st.button("Save CHARACTERS.md", key=f"lex-save-{skey}",
                     icon=":material/save:", disabled=merged is None):
            kept = [r for r in merged if not is_blank_row(r)]
            _save_body(path, skey, render_characters_body(kept))
    with c2:
        st.caption("honya:data: " + ("present" if data else "missing")
                   + (" · Filter aktiv — versteckte Zeilen bleiben erhalten"
                      if filtered else ""))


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


def _style_editor(path: Path, body: str, data: str | None, skey: str) -> None:
    if st.toggle("Raw Markdown Mode", key=f"lex-raw-{skey}"):
        edited = st.text_area("STYLE.md (raw)", value=body, height=420,
                              key=f"lex-rawtext-{skey}")
        st.caption(f"{style_line_count(edited)} / {STYLE_LINE_CAP} lines used")
        if st.button("Save STYLE.md", key=f"lex-rawsave-{skey}",
                     icon=":material/save:"):
            _save_body(path, skey, edited)
        return

    slot = _style_slot(skey, body)
    blocks, ver = slot["blocks"], _ver(skey)

    fixed = [t for k, t in blocks if k == "fixed"]
    with st.expander(f"Header & Struktur ({len(fixed)} Zeilen, wird erhalten)"):
        st.markdown("\n".join(fixed) if [t for t in fixed if t.strip()]
                    else "_Kein Header vorhanden._")

    current = _harvest_style(skey, slot["rules"])
    preview = render_style_blocks(blocks, [r for r in current if r.strip()])
    total = style_line_count(preview)
    if total < STYLE_LINE_CAP - 7:
        st.markdown(f":green[{total} / {STYLE_LINE_CAP} lines used]")
    elif total <= STYLE_LINE_CAP:
        st.markdown(f":orange[{total} / {STYLE_LINE_CAP} lines used]")
    else:
        st.markdown(f":red[{total} / {STYLE_LINE_CAP} lines used — "
                    "über dem Limit, honya kappt den KV-Präfix!]")
    st.progress(min(total / STYLE_LINE_CAP, 1.0))

    for i, text in enumerate(slot["rules"]):
        key = f"{skey}-rule-v{ver}-{i}"
        with st.container(border=True):
            h1, h2, h3, h4 = st.columns([6, 1, 1, 1])
            with h1:
                st.markdown(f"**#{i + 1}**")
            with h2:
                up = st.button("↑", key=f"{key}-up", disabled=i == 0,
                              help="Nach oben verschieben")
            with h3:
                down = st.button("↓", key=f"{key}-dn",
                                 disabled=i == len(slot["rules"]) - 1,
                                 help="Nach unten verschieben")
            with h4:
                delete = st.button("", icon=":material/delete:", key=f"{key}-del",
                                   help="Regel entfernen")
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
            st.text_area(f"Regel #{i + 1}", value=text, key=key,
                         label_visibility="collapsed",
                         height=min(max(96, 28 * lines + 24), 320))

    with st.container(border=True):
        st.markdown("**+ Add Style Rule**")
        new_key = f"{skey}-new-v{ver}"
        tcols = st.columns(len(STYLE_TEMPLATES))
        for (name, tpl), col in zip(STYLE_TEMPLATES.items(), tcols):
            with col:
                if st.button(name, key=f"{skey}-tpl-{ver}-{name}"):
                    st.session_state[new_key] = tpl
                    st.rerun()
        st.text_area("Neue Regel", key=new_key, height=100,
                     placeholder="Regeltext … (mehrzeilig möglich)")
        if st.button("Add rule", key=f"{skey}-add-go",
                     icon=":material/add:"):
            addition = str(st.session_state.get(new_key, "") or "").rstrip()
            if not addition.strip():
                st.error("Regeltext ist leer.")
            else:
                slot["rules"] = _harvest_style(skey, slot["rules"]) + [addition]
                st.session_state[new_key] = ""
                _bump(skey)
                st.rerun()

    c1, c2 = st.columns([1, 3])
    with c1:
        if st.button("Save STYLE.md", key=f"lex-save-{skey}",
                     icon=":material/save:"):
            rules = [r for r in _harvest_style(skey, slot["rules"])
                     if r.strip()]
            _save_body(path, skey, render_style_blocks(blocks, rules))
    with c2:
        st.caption("honya:data: " + ("present" if data else "missing"))


# ------------------------------------------------------------------------ view ---
def render(shelf: Path) -> None:
    st.header(":material/dictionary: Lexicon & Style Editor")
    st.caption("Tabellen und Stilregeln — der `honya:data`-Block bleibt "
               "byte-identisch, Writes sind atomar.")

    projects = shelf_projects(shelf)
    if not projects:
        st.warning("no projects on this shelf yet")
        return
    labels = [p.get("label") or p.get("id") for p in projects]
    sel = st.selectbox("Project", labels, key="lex-proj")
    proj = next(p for p in projects
                if (p.get("label") or p.get("id")) == sel)
    vol_dirs = sorted((shelf / proj["id"]).glob("Vol_*"))
    vlabel = [f"Project root ({proj['id']})",
              *[f"Vol_{d.name.split('_', 1)[1]}" for d in vol_dirs]]
    vsel = st.selectbox("Volume", vlabel, key="lex-vol")
    base = shelf / proj["id"] if vsel.startswith("Project") \
        else shelf / proj["id"] / f"Vol_{vsel.split('_', 1)[1]}"

    name = st.selectbox("File", FILES, key="lex-file")
    skey = f"{proj['id']}/{vsel}/{name}"
    path = base / name
    raw = read_text_cached(str(path), mtime(path))
    if raw is None:
        st.warning(f"{name} not found here yet")
        return
    body, data = split_body_data(raw)

    if name == "GLOSSARY.md":
        _glossary_editor(path, body, data, skey)
    elif name == "CHARACTERS.md":
        _characters_editor(path, body, data, skey)
    else:
        _style_editor(path, body, data, skey)

    st.caption(f"mtime: {mtime(path):.0f}")
