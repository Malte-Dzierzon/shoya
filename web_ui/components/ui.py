"""Shared Streamlit UI primitives (design system foundation for web_ui).

Design contract: dark surfaces, blue accent, 4px radii on cards, buttons,
inputs, tabs and labels (3px only for decorative tags), 4px spacing scale,
clear typography (page > section > body > meta), labels bound to their
controls, and distinct primary / secondary / destructive buttons.

stdlib + streamlit only. Importing this module has no Streamlit runtime
side effect: every ``st.*`` call happens inside a ``render_*`` /
``inject_*`` / ``apply_*`` function, and the ``*_html`` helpers are pure
(unit-importable and testable).
"""

from __future__ import annotations

import html
import re

import streamlit as st

# --------------------------------------------------------------- tokens ---
# Single source of truth for web_ui colors, radii, spacing and type scale.
COLORS = {
    "bg": "#111418",
    "surface": "#171C23",
    "surface-2": "#1D242D",
    "surface-3": "#242C37",
    "border": "#2A323D",
    "border-strong": "#3A4554",
    "text": "#E6EDF3",
    "label": "#C9D2DC",
    "muted": "#9AA6B2",
    "subtle": "#78838F",
    "accent": "#3B82F6",
    "accent-hover": "#2563EB",
    "accent-text": "#BFDBFE",
    "accent-soft": "rgba(59, 130, 246, 0.14)",
    "focus": "#60A5FA",
    "danger": "#F87171",
    "danger-text": "#FCA5A5",
    "danger-bg": "rgba(248, 113, 113, 0.12)",
    "danger-border": "rgba(248, 113, 113, 0.45)",
    "danger-hover": "rgba(248, 113, 113, 0.22)",
}

RADIUS = "4px"
RADIUS_SM = "3px"
SPACING = {
    "1": "4px",
    "2": "8px",
    "3": "12px",
    "4": "16px",
    "6": "24px",
    "8": "32px",
}
TYPE_SCALE = {
    "page": "28px",
    "section": "18px",
    "body": "15px",
    "meta": "13px",
}

# Semantic badge colors (single source of truth for web_ui).
STATUS_COLORS = {
    "Done": "#22C55E",
    "Healthy": "#22C55E",
    "NeedsReview": "#F59E0B",
    "Running": "#60A5FA",
    "Pending": "#93C5FD",
    "Skipped": "#94A3B8",
    "Idle": "#94A3B8",
}

STATUS_ICONS = {
    "Done": ":material/check_circle:",
    "Healthy": ":material/check_circle:",
    "NeedsReview": ":material/warning:",
    "Running": ":material/sync:",
    "Pending": ":material/schedule:",
    "Skipped": ":material/schedule:",
    "Idle": ":material/schedule:",
}

# Backward-compatible private aliases.
_SURFACE = COLORS["surface"]
_SURFACE_BORDER = COLORS["border"]
_MUTED = COLORS["muted"]


def _root_vars() -> str:
    lines = [f"  --shoya-{name}: {value};" for name, value in COLORS.items()]
    lines += [f"  --shoya-space-{key}: {value};" for key, value in SPACING.items()]
    lines += [
        f"  --shoya-radius: {RADIUS};",
        f"  --shoya-radius-sm: {RADIUS_SM};",
        f"  --shoya-font-page: {TYPE_SCALE['page']};",
        f"  --shoya-font-section: {TYPE_SCALE['section']};",
        f"  --shoya-font-body: {TYPE_SCALE['body']};",
        f"  --shoya-font-meta: {TYPE_SCALE['meta']};",
    ]
    return "\n".join(lines)


_GLOBAL_RULES = """
/* ---- Base surfaces & typography ---------------------------------- */
.stApp, [data-testid="stAppViewContainer"] {
  background-color: var(--shoya-bg);
  color: var(--shoya-text);
}
[data-testid="stMainBlockContainer"], .block-container {
  font-size: var(--shoya-font-body);
  line-height: 1.55;
  padding-top: var(--shoya-space-8) !important;
  padding-bottom: var(--shoya-space-8) !important;
}
.stApp h1, .stApp h2 {
  color: var(--shoya-text);
  font-size: var(--shoya-font-page);
  font-weight: 650;
  line-height: 1.25;
  letter-spacing: -0.015em;
}
.stApp h3 {
  color: var(--shoya-text);
  font-size: var(--shoya-font-section);
  font-weight: 600;
  line-height: 1.35;
  letter-spacing: -0.005em;
}
.stApp h4 {
  color: var(--shoya-text);
  font-size: 15px;
  font-weight: 600;
}
[data-testid="stMarkdownContainer"] p { line-height: 1.55; }
[data-testid="stCaptionContainer"], .stCaption {
  font-size: var(--shoya-font-meta);
  color: var(--shoya-muted);
  line-height: 1.45;
}

/* ---- Labels bound to controls ------------------------------------ */
[data-testid="stWidgetLabel"] { margin-bottom: var(--shoya-space-1) !important; }
[data-testid="stWidgetLabel"] p,
[data-testid="stWidgetLabel"] label {
  margin: 0;
  color: var(--shoya-label) !important;
  font-size: var(--shoya-font-meta) !important;
  font-weight: 550 !important;
  line-height: 1.4 !important;
}
[data-testid="stCheckbox"] label p, [data-testid="stToggle"] label p,
[data-testid="stRadioOption"] p, [data-testid="stRadio"] label p {
  color: var(--shoya-text);
  font-size: 14px;
}

/* ---- Sidebar navigation & status --------------------------------- */
[data-testid="stSidebar"] {
  background-color: var(--shoya-surface);
  border-right: 1px solid var(--shoya-border);
}
[data-testid="stSidebarUserContent"] { padding-top: var(--shoya-space-4); }
[data-testid="stSidebar"] h1 {
  margin: 0 0 var(--shoya-space-4);
  color: var(--shoya-text);
  font-size: 20px;
  font-weight: 650;
  letter-spacing: -0.01em;
  line-height: 1.3;
}
[data-testid="stSidebarNavLink"] {
  border-radius: var(--shoya-radius) !important;
  margin: 2px 0;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  color: var(--shoya-muted) !important;
  font-size: 14px !important;
  font-weight: 500;
  transition: background-color 120ms ease, color 120ms ease;
}
[data-testid="stSidebarNavLink"] p,
[data-testid="stSidebarNavLink"] span {
  color: inherit !important;
  font-size: inherit !important;
}
[data-testid="stSidebarNavLink"]:hover {
  background-color: var(--shoya-surface-2) !important;
  color: var(--shoya-text) !important;
}
[data-testid="stSidebarNavLink"][aria-current="page"],
[data-testid="stSidebarNavLink"].active {
  background-color: var(--shoya-accent-soft) !important;
  color: var(--shoya-accent-text) !important;
  font-weight: 600 !important;
  box-shadow: inset 2px 0 0 var(--shoya-accent);
}

/* ---- Buttons: primary / secondary / tertiary / destructive ------- */
.stButton > button,
.stDownloadButton > button,
button[data-testid="stBaseButton-primary"],
button[data-testid="stBaseButton-secondary"],
button[data-testid="stBaseButton-tertiary"],
[data-testid="stFormSubmitButton"] button {
  min-height: 36px;
  padding: 6px 12px;
  border-radius: var(--shoya-radius) !important;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.4;
  box-shadow: none !important;
  transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}
button[data-testid="stBaseButton-primary"],
.stButton > button[kind="primary"] {
  background-color: var(--shoya-accent) !important;
  border: 1px solid var(--shoya-accent) !important;
  color: #FFFFFF !important;
}
button[data-testid="stBaseButton-primary"]:hover:not(:disabled),
.stButton > button[kind="primary"]:hover:not(:disabled) {
  background-color: var(--shoya-accent-hover) !important;
  border-color: var(--shoya-accent-hover) !important;
}
button[data-testid="stBaseButton-secondary"],
.stButton > button[kind="secondary"],
.stDownloadButton > button {
  background-color: var(--shoya-surface-2) !important;
  border: 1px solid var(--shoya-border-strong) !important;
  color: var(--shoya-text) !important;
}
button[data-testid="stBaseButton-secondary"]:hover:not(:disabled),
.stButton > button[kind="secondary"]:hover:not(:disabled),
.stDownloadButton > button:hover:not(:disabled) {
  background-color: var(--shoya-surface-3) !important;
  border-color: var(--shoya-accent) !important;
  color: #FFFFFF !important;
}
button[data-testid="stBaseButton-tertiary"],
.stButton > button[kind="tertiary"] {
  background-color: transparent !important;
  border: 1px solid transparent !important;
  color: var(--shoya-accent-text) !important;
}
button[data-testid="stBaseButton-tertiary"]:hover:not(:disabled),
.stButton > button[kind="tertiary"]:hover:not(:disabled) {
  background-color: var(--shoya-accent-soft) !important;
  border-color: var(--shoya-border) !important;
  color: var(--shoya-accent-text) !important;
}
button:disabled,
.stButton > button:disabled,
.stDownloadButton > button:disabled {
  opacity: 0.45 !important;
  cursor: not-allowed !important;
  box-shadow: none !important;
}
button:focus-visible, a:focus-visible, input:focus-visible,
textarea:focus-visible, [role="tab"]:focus-visible {
  outline: 2px solid var(--shoya-focus) !important;
  outline-offset: 2px !important;
}

/* ---- Cards, expanders, inputs, tabs ------------------------------ */
[data-testid="stVerticalBlock"] > [data-testid="stLayoutWrapper"] > [data-testid="stVerticalBlock"] {
  background-color: var(--shoya-surface);
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
}
[data-testid="stExpander"] {
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface);
  overflow: hidden;
}
[data-testid="stExpander"] details { border-radius: var(--shoya-radius) !important; }
[data-testid="stExpander"] summary {
  border-radius: var(--shoya-radius) !important;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
}
[data-testid="stExpander"] summary:hover { background-color: var(--shoya-surface-2); }

[data-testid="stTextInputRootElement"],
[data-baseweb="input"], [data-baseweb="textarea"],
[data-baseweb="select"] > div {
  border-radius: var(--shoya-radius) !important;
}
span[data-baseweb="tag"] {
  border-radius: var(--shoya-radius-sm) !important;
  border: 1px solid rgba(59, 130, 246, 0.35) !important;
  background-color: var(--shoya-accent-soft) !important;
  color: var(--shoya-accent-text) !important;
}

[data-testid="stButtonGroup"] { border-radius: var(--shoya-radius) !important; }
[data-testid="stButtonGroup"] button {
  border-radius: var(--shoya-radius) !important;
  border-color: var(--shoya-border) !important;
  color: var(--shoya-muted) !important;
  font-size: 14px !important;
  font-weight: 500;
}
[data-testid="stButtonGroup"] button[data-variant="segmented_control"]:hover {
  color: var(--shoya-text) !important;
}
[data-testid="stButtonGroup"] button[data-selected="true"],
[data-testid="stButtonGroup"] button[aria-pressed="true"] {
  background-color: var(--shoya-accent-soft) !important;
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-accent-text) !important;
  font-weight: 600;
}
[data-testid="stSegmentedControl"] button[aria-pressed="true"] {
  background-color: var(--shoya-accent-soft) !important;
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-accent-text) !important;
}

[data-testid="stTab"] {
  border-radius: var(--shoya-radius) var(--shoya-radius) 0 0 !important;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  color: var(--shoya-muted);
  font-size: 14px !important;
  font-weight: 550;
}
[data-testid="stTab"]:hover { color: var(--shoya-text); }
[data-testid="stTab"][aria-selected="true"] {
  color: var(--shoya-text);
  font-weight: 600;
}
[data-testid="stTabPanel"] { padding-top: var(--shoya-space-4); }

[data-testid="stProgressBarTrack"] {
  border-radius: var(--shoya-radius) !important;
  overflow: hidden !important;
  background-color: var(--shoya-surface-3) !important;
}
[data-testid="stProgressBarTrack"] > div { background-color: var(--shoya-accent) !important; }

div[role="radiogroup"] label:has(input:checked) {
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-accent-text) !important;
}
[data-testid="stRadioOption"][data-selected="true"] { color: var(--shoya-accent-text); }
div[data-testid="stCheckbox"] label:has(input:checked),
div[data-testid="stToggle"] label:has(input:checked) { color: var(--shoya-accent-text); }

[data-testid="stAlert"], [data-testid="stAlertContainer"] {
  border-radius: var(--shoya-radius) !important;
}
[data-testid="stPopoverBody"] {
  border: 1px solid var(--shoya-border-strong) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-3) !important;
}
div[data-baseweb="popover"] ul, div[data-baseweb="popover"] [role="listbox"] {
  border: 1px solid var(--shoya-border-strong) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-3) !important;
}
div[data-baseweb="popover"] li[role="option"] { border-radius: var(--shoya-radius-sm) !important; }

[data-testid="stCode"], [data-testid="stCode"] pre, .stMarkdown pre {
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-2) !important;
}
[data-testid="stCode"] { overflow: hidden; }
[data-testid="stDataFrame"], [data-testid="stTable"] {
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  overflow: hidden;
}
.block-container .stDataFrame, .block-container table, .block-container .stTable {
  font-size: 14px;
  line-height: 1.5;
}
[data-testid="stImage"] img { border-radius: var(--shoya-radius) !important; }

/* ---- Shared HTML components -------------------------------------- */
[data-testid="stElementContainer"]:has(style[data-shoya]) {
  display: none !important;
}
.shoya-badge {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border: 1px solid transparent;
  border-radius: var(--shoya-radius-sm);
  font-size: 12px;
  font-weight: 600;
  line-height: 1.5;
  letter-spacing: 0.01em;
  white-space: nowrap;
  vertical-align: middle;
}
.shoya-meta-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--shoya-space-1) var(--shoya-space-2);
  margin: var(--shoya-space-1) 0;
}
.shoya-meta {
  display: inline-flex;
  align-items: baseline;
  gap: var(--shoya-space-1);
  padding: 2px 8px;
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius-sm);
  background-color: var(--shoya-surface-2);
  font-size: 12px;
  line-height: 1.5;
  white-space: nowrap;
}
.shoya-meta-label { color: var(--shoya-muted); }
.shoya-meta-value { color: var(--shoya-text); font-weight: 600; }

.shoya-page-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: var(--shoya-space-4);
  margin-bottom: var(--shoya-space-4);
  padding: var(--shoya-space-4) var(--shoya-space-6);
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
}
.shoya-page-header-text {
  display: flex;
  flex-direction: column;
  gap: var(--shoya-space-1);
  min-width: 0;
}
.shoya-page-title {
  color: var(--shoya-text);
  font-size: var(--shoya-font-page);
  font-weight: 650;
  line-height: 1.2;
  letter-spacing: -0.015em;
}
.shoya-page-subtitle {
  color: var(--shoya-muted);
  font-size: 14px;
  line-height: 1.45;
}
.shoya-page-header-badge { flex: 0 0 auto; }

.shoya-empty-desc {
  margin-top: var(--shoya-space-1);
  color: var(--shoya-muted);
  font-size: var(--shoya-font-meta);
  line-height: 1.5;
}

.shoya-sidebar-status {
  display: flex;
  flex-direction: column;
  gap: var(--shoya-space-2);
  margin-top: var(--shoya-space-4);
  padding-top: var(--shoya-space-3);
  border-top: 1px solid var(--shoya-border);
}
.shoya-status-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--shoya-space-2);
}
.shoya-status-label {
  color: var(--shoya-muted);
  font-size: 12px;
  font-weight: 500;
  letter-spacing: 0.01em;
}
.shoya-status-value {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: var(--shoya-space-1);
}
.shoya-status-meta {
  color: var(--shoya-subtle);
  font-size: 12px;
}
"""

GLOBAL_CSS = f":root {{\n{_root_vars()}\n}}\n{_GLOBAL_RULES}"


def inject_global_css() -> None:
    """Inject the centralized design-system CSS once per app run."""
    st.markdown(f'<style data-shoya="global">{GLOBAL_CSS}</style>',
                unsafe_allow_html=True)


# ------------------------------------------------------------- helpers ---
def _esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def _rgba(hex_color: str, alpha: float) -> str:
    value = hex_color.lstrip("#")
    if len(value) == 3:
        value = "".join(ch * 2 for ch in value)
    r, g, b = (int(value[i:i + 2], 16) for i in (0, 2, 4))
    return f"rgba({r}, {g}, {b}, {alpha})"


def _tone(status: str) -> str:
    key = str(status or "").strip()
    if key in STATUS_COLORS:
        return key
    low = key.lower()
    for name in STATUS_COLORS:
        if name.lower() == low:
            return name
    return "Idle"


def _badge_html(label: str, tone: str) -> str:
    color = STATUS_COLORS[_tone(tone)]
    return (
        '<span class="shoya-badge" '
        f'style="color:{color};background:{_rgba(color, 0.12)};'
        f'border-color:{_rgba(color, 0.42)};">{_esc(label)}</span>'
    )


# ------------------------------------------------------- public widgets ---
def status_badge_html(status: str) -> str:
    """Pure HTML status badge (no Streamlit call)."""
    tone = _tone(status)
    return _badge_html(tone, tone)


def render_status_badge(status: str) -> None:
    tone = _tone(status)
    st.markdown(f"{STATUS_ICONS[tone]} {status_badge_html(tone)}",
                unsafe_allow_html=True)


def meta_pills_html(items: list[tuple[str, str]]) -> str:
    """Pure HTML metadata chip row (no Streamlit call; pills are 3px tags)."""
    chips = []
    for label, value in items or []:
        chips.append(
            '<span class="shoya-meta">'
            f'<span class="shoya-meta-label">{_esc(label)}</span>'
            f'<span class="shoya-meta-value">{_esc(value)}</span>'
            "</span>"
        )
    return f'<div class="shoya-meta-row">{"".join(chips)}</div>'


def render_meta_pills(items: list[tuple[str, str]]) -> None:
    if not items:
        return
    st.markdown(meta_pills_html(items), unsafe_allow_html=True)


def render_page_header(title: str, subtitle: str | None = None,
                       right_badge: str | None = None) -> None:
    sub = (f'<div class="shoya-page-subtitle">{_esc(subtitle)}</div>'
           if subtitle else "")
    right = (f'<div class="shoya-page-header-badge">{status_badge_html(right_badge)}</div>'
             if right_badge else "")
    st.markdown(
        '<div class="shoya-page-header">'
        f'<div class="shoya-page-header-text">'
        f'<div class="shoya-page-title">{_esc(title)}</div>{sub}</div>'
        f"{right}</div>",
        unsafe_allow_html=True,
    )


def render_empty_state(icon: str, title: str, description: str) -> None:
    icon_prefix = f"{icon} " if str(icon or "").strip() else ""
    with st.container(border=True):
        st.markdown(f"{icon_prefix}**{_esc(title)}**")
        st.markdown(f'<div class="shoya-empty-desc">{_esc(description)}</div>',
                    unsafe_allow_html=True)


def sidebar_status_html(live: int, healthy: int, total: int) -> str:
    """Pure HTML sidebar status panel (no Streamlit call)."""
    worker = "Running" if live > 0 else "Idle"
    pool_tone = ("Healthy" if healthy >= total
                 else ("NeedsReview" if healthy > 0 else "Idle"))
    return (
        '<div class="shoya-sidebar-status">'
        '<div class="shoya-status-row">'
        '<span class="shoya-status-label">Worker</span>'
        f'<span class="shoya-status-value">{_badge_html(worker, worker)}</span>'
        "</div>"
        '<div class="shoya-status-row">'
        '<span class="shoya-status-label">Model Pool</span>'
        f'<span class="shoya-status-value">{_badge_html(pool_tone, pool_tone)}'
        f'<span class="shoya-status-meta">{_esc(healthy)}/{_esc(total)} healthy</span>'
        "</span>"
        "</div>"
        "</div>"
    )


def render_sidebar_status(live: int, healthy: int, total: int) -> None:
    """Compact two-row status panel for the sidebar."""
    st.sidebar.markdown(sidebar_status_html(live, healthy, total),
                        unsafe_allow_html=True)


# --------------------------------------------------- button variants -----
_BUTTON_VARIANTS = {"primary", "secondary", "tertiary", "danger"}


def _key_class(key: str) -> str:
    safe = re.sub(r"[^a-zA-Z0-9_-]", "-", str(key).strip())
    return f"st-key-{safe}"


def button_variant_css(key: str, variant: str = "secondary") -> str:
    """Scoped CSS giving one keyed Streamlit button a design-system variant."""
    if not str(key or "").strip():
        return ""
    name = variant if variant in _BUTTON_VARIANTS else "secondary"
    k = _key_class(key)
    sel = f".{k} .stButton button, .{k} button"
    if name == "danger":
        return (
            f"{sel} {{ background-color: var(--shoya-danger-bg) !important;"
            " border: 1px solid var(--shoya-danger-border) !important;"
            " color: var(--shoya-danger-text) !important; }\n"
            f"{sel}:hover:not(:disabled) {{ background-color: var(--shoya-danger-hover) !important;"
            " border-color: var(--shoya-danger) !important; color: #FEE2E2 !important; }\n"
        )
    if name == "primary":
        return (
            f"{sel} {{ background-color: var(--shoya-accent) !important;"
            " border: 1px solid var(--shoya-accent) !important;"
            " color: #FFFFFF !important; }\n"
            f"{sel}:hover:not(:disabled) {{ background-color: var(--shoya-accent-hover) !important;"
            " border-color: var(--shoya-accent-hover) !important; }\n"
        )
    if name == "tertiary":
        return (
            f"{sel} {{ background-color: transparent !important;"
            " border: 1px solid transparent !important;"
            " color: var(--shoya-accent-text) !important; }\n"
            f"{sel}:hover:not(:disabled) {{ background-color: var(--shoya-accent-soft) !important; }}\n"
        )
    return (
        f"{sel} {{ background-color: var(--shoya-surface-2) !important;"
        " border: 1px solid var(--shoya-border-strong) !important;"
        " color: var(--shoya-text) !important; }\n"
        f"{sel}:hover:not(:disabled) {{ background-color: var(--shoya-surface-3) !important;"
        " border-color: var(--shoya-accent) !important; color: #FFFFFF !important; }\n"
    )


def apply_button_variant(key: str, variant: str = "secondary") -> None:
    """Apply a button variant (``primary``/``secondary``/``tertiary``/``danger``)."""
    css = button_variant_css(key, variant)
    if css:
        st.markdown(f'<style data-shoya="button-variant">{css}</style>',
                    unsafe_allow_html=True)


# Plan-compatible aliases (UI_OVERHAUL_PLAN.md Worker 1 names).
def pill(label: str, tone: str = "Idle") -> str:
    return _badge_html(label, tone)


def pills(items: list[tuple[str, str]]) -> None:
    render_meta_pills(items)


def status_line(live: int, healthy: int, total: int) -> None:
    render_sidebar_status(live, healthy, total)


def empty_state(icon: str, title: str, description: str) -> None:
    render_empty_state(icon, title, description)
