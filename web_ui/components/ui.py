"""Shared Streamlit UI primitives (design system foundation for web_ui).

Design contract: dark surfaces, blue accent, 4px radii on cards, buttons,
inputs, tabs and labels (3px only for decorative tags, 2px inline code),
4px spacing scale, clear typography (page > section > body > meta), labels
bound to their controls, and distinct primary / secondary / ghost / danger
buttons. Token tables live in ``components/theme.py`` and are re-exported
here (``COLORS``, ``STATUS_COLORS``, ...) so existing imports keep working.

stdlib + streamlit only. Importing this module has no Streamlit runtime
side effect: every ``st.*`` call happens inside a ``render_*`` /
``inject_*`` / ``apply_*`` function, and the ``*_html`` helpers are pure
(unit-importable and testable).
"""

from __future__ import annotations

import html
import re

import streamlit as st

from .theme import (
    BACKDROP,
    COLORS,
    FONT_MONO,
    FONT_SANS,
    LIGHT_COLORS,
    RADIUS,
    RADIUS_SM,
    RADIUS_XS,
    SHADOW_POP,
    SHADOW_SM,
    SPACING,
    STATUS_COLORS,
    STATUS_ICONS,
    STATUS_TONES,
    TYPE_SCALE,
)

# Backward-compatible private aliases.
_SURFACE = COLORS["surface"]
_SURFACE_BORDER = COLORS["border"]
_MUTED = COLORS["muted"]
_SEMANTIC_TONES = {"ok", "warn", "bad", "info", "neutral"}


def _root_vars() -> str:
    lines = [f"  --shoya-{name}: {value};" for name, value in COLORS.items()]
    lines += [f"  --shoya-space-{key}: {value};" for key, value in SPACING.items()]
    lines += [
        f"  --shoya-radius-xs: {RADIUS_XS};",
        f"  --shoya-radius: {RADIUS};",
        f"  --shoya-radius-sm: {RADIUS_SM};",
        f"  --shoya-font-sans: {FONT_SANS};",
        f"  --shoya-font-mono: {FONT_MONO};",
        f"  --shoya-font-page: {TYPE_SCALE['page']};",
        f"  --shoya-font-section: {TYPE_SCALE['section']};",
        f"  --shoya-font-body: {TYPE_SCALE['body']};",
        f"  --shoya-font-meta: {TYPE_SCALE['meta']};",
        f"  --shoya-font-control: {TYPE_SCALE['control']};",
        f"  --shoya-font-small: {TYPE_SCALE['small']};",
        f"  --shoya-shadow-sm: {SHADOW_SM};",
        f"  --shoya-shadow-pop: {SHADOW_POP};",
        f"  --shoya-backdrop: {BACKDROP};",
    ]
    return "\n".join(lines)


_GLOBAL_RULES = """
/* ---- Base surfaces & typography ---------------------------------- */
.stApp, [data-testid="stAppViewContainer"] {
  background-color: var(--shoya-bg);
  color: var(--shoya-text);
  font-family: var(--shoya-font-sans);
  -webkit-font-smoothing: antialiased;
}
[data-testid="stMainBlockContainer"], .block-container {
  font-size: var(--shoya-font-body);
  line-height: 1.55;
  padding-top: var(--shoya-space-8) !important;
  padding-bottom: var(--shoya-space-8) !important;
}
.stApp button, .stApp input, .stApp textarea, .stApp select {
  box-sizing: border-box;
  font-family: var(--shoya-font-sans);
}
.stApp h1, .stApp h2 {
  color: var(--shoya-text);
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-page);
  font-weight: 600;
  line-height: 1.25;
  letter-spacing: -0.015em;
}
.stApp h3 {
  color: var(--shoya-text);
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-section);
  font-weight: 600;
  line-height: 1.35;
  letter-spacing: -0.005em;
}
.stApp h4 {
  color: var(--shoya-text);
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-body);
  font-weight: 600;
  line-height: 1.4;
}
[data-testid="stMarkdownContainer"], [data-testid="stCaptionContainer"],
[data-testid="stWidgetLabel"] { font-family: var(--shoya-font-sans); }
[data-testid="stMarkdownContainer"] p { line-height: 1.55; }
[data-testid="stCaptionContainer"], .stCaption {
  font-size: var(--shoya-font-meta);
  color: var(--shoya-muted);
  line-height: 1.45;
}
.stApp a { color: var(--shoya-accent); text-decoration: none; transition: color 120ms ease; }
.stApp a:hover { text-decoration: underline; text-underline-offset: 3px; }
.num { font-family: var(--shoya-font-mono); font-variant-numeric: tabular-nums; }

/* ---- Labels bound to controls ------------------------------------ */
[data-testid="stWidgetLabel"] { margin-bottom: var(--shoya-space-1) !important; }
[data-testid="stWidgetLabel"] p,
[data-testid="stWidgetLabel"] label {
  margin: 0;
  color: var(--shoya-label) !important;
  font-size: var(--shoya-font-meta) !important;
  font-weight: 600 !important;
  line-height: 1.4 !important;
}
[data-testid="stCheckbox"] label p, [data-testid="stToggle"] label p,
[data-testid="stRadioOption"] p, [data-testid="stRadio"] label p,
label:has(> span input[role="switch"]) p {
  color: var(--shoya-text);
  font-size: var(--shoya-font-control);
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
  font-weight: 600;
  letter-spacing: -0.01em;
  line-height: 1.3;
}
[data-testid="stSidebarNavLink"] {
  border-radius: var(--shoya-radius) !important;
  margin: 2px 0;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  color: var(--shoya-muted) !important;
  font-size: var(--shoya-font-control) !important;
  font-weight: 500;
  transition: background-color 120ms ease, color 120ms ease;
}
[data-testid="stSidebarNavLink"] p,
[data-testid="stSidebarNavLink"] span { color: inherit !important; font-size: inherit !important; }
[data-testid="stSidebarNavLink"]:hover {
  background-color: var(--shoya-surface-2) !important;
  color: var(--shoya-text) !important;
  text-decoration: none;
}
[data-testid="stSidebarNavLink"][aria-current="page"],
[data-testid="stSidebarNavLink"].active {
  background-color: var(--shoya-accent-soft) !important;
  color: var(--shoya-accent-text) !important;
  font-weight: 600 !important;
  box-shadow: inset 2px 0 0 var(--shoya-accent);
}

/* ---- Buttons: primary / secondary / ghost / danger -------------- */
.stButton > button,
.stDownloadButton > button,
button[data-testid="stBaseButton-primary"],
button[data-testid="stBaseButton-secondary"],
button[data-testid="stBaseButton-tertiary"],
[data-testid="stFormSubmitButton"] button {
  min-height: 36px;
  padding: 6px 12px;
  border-radius: var(--shoya-radius) !important;
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-control);
  font-weight: 600;
  line-height: 1.4;
  align-items: center;
  justify-content: center;
  box-shadow: none !important;
  cursor: pointer;
  transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}
.stButton > button:active, .stDownloadButton > button:active,
button[data-testid="stBaseButton-primary"]:active,
button[data-testid="stBaseButton-secondary"]:active,
button[data-testid="stBaseButton-tertiary"]:active { filter: none !important; }
button[data-testid="stBaseButton-primary"],
.stButton > button[kind="primary"] {
  background-color: var(--shoya-accent) !important;
  border: 1px solid var(--shoya-accent) !important;
  color: var(--shoya-accent-fg) !important;
}
button[data-testid="stBaseButton-primary"]:hover:not(:disabled),
button[data-testid="stBaseButton-primary"]:active:not(:disabled),
.stButton > button[kind="primary"]:hover:not(:disabled),
.stButton > button[kind="primary"]:active:not(:disabled) {
  background-color: var(--shoya-accent-hover) !important;
  border-color: var(--shoya-accent-hover) !important;
  color: var(--shoya-accent-fg) !important;
}
button[data-testid="stBaseButton-secondary"],
.stButton > button[kind="secondary"],
.stDownloadButton > button {
  background-color: var(--shoya-surface-2) !important;
  border: 1px solid var(--shoya-border-strong) !important;
  color: var(--shoya-text) !important;
}
button[data-testid="stBaseButton-secondary"]:hover:not(:disabled),
button[data-testid="stBaseButton-secondary"]:active:not(:disabled),
.stButton > button[kind="secondary"]:hover:not(:disabled),
.stButton > button[kind="secondary"]:active:not(:disabled),
.stDownloadButton > button:hover:not(:disabled),
.stDownloadButton > button:active:not(:disabled) {
  background-color: var(--shoya-surface-3) !important;
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-text) !important;
}
button[data-testid="stBaseButton-tertiary"],
.stButton > button[kind="tertiary"] {
  background-color: transparent !important;
  border: 1px solid transparent !important;
  color: var(--shoya-accent-text) !important;
}
button[data-testid="stBaseButton-tertiary"]:hover:not(:disabled),
button[data-testid="stBaseButton-tertiary"]:active:not(:disabled),
.stButton > button[kind="tertiary"]:hover:not(:disabled),
.stButton > button[kind="tertiary"]:active:not(:disabled) {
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

/* ---- Focus-visible on every interactive control ------------------ */
:focus-visible,
[data-testid="stSidebarNavLink"]:focus-visible,
[data-testid="stExpander"] summary:focus-visible,
[data-testid="stButtonGroup"] button:focus-visible,
[data-testid="stSegmentedControl"] button:focus-visible,
[data-testid="stSelectboxVirtualDropdown"] [role="option"]:focus-visible,
[data-testid="stMultiSelectDropdown"] [role="option"]:focus-visible,
div[data-baseweb="popover"] [role="option"]:focus-visible,
[data-testid="stCheckbox"] label:has(input:focus-visible),
[data-testid="stRadioOption"] label:has(input:focus-visible),
div[role="radiogroup"] label:has(input:focus-visible) {
  outline: 2px solid var(--shoya-focus) !important;
  outline-offset: 2px !important;
}
[data-testid="stTab"]:focus-visible,
[data-testid="stButtonGroup"] button:focus-visible,
[data-testid="stSegmentedControl"] button:focus-visible {
  outline-offset: -2px !important;
}

/* ---- Cards, empty states, expanders ------------------------------ */
[data-testid="stVerticalBlock"] > [data-testid="stLayoutWrapper"] > [data-testid="stVerticalBlock"] {
  padding: var(--shoya-space-4);
  background-color: var(--shoya-surface);
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  box-shadow: none;
}
[data-testid="stVerticalBlock"] > [data-testid="stLayoutWrapper"] > [data-testid="stVerticalBlock"]:has(> [data-testid="stElementContainer"] .shoya-empty--in-card) {
  background-color: transparent !important;
  border: none !important;
  border-radius: 0 !important;
}
[data-testid="stVerticalBlock"]:has(> [data-testid="stElementContainer"] .shoya-empty) {
  padding: var(--shoya-space-6) var(--shoya-space-4) !important;
  text-align: center;
}
[data-testid="stVerticalBlock"]:has(> [data-testid="stElementContainer"] .shoya-empty) > [data-testid="stElementContainer"] [data-testid="stMarkdownContainer"] p {
  margin: 0 auto;
  max-width: 52ch;
  color: var(--shoya-text);
  font-size: var(--shoya-font-body);
  font-weight: 600;
  line-height: 1.4;
  text-align: center;
}
[data-testid="stVerticalBlock"]:has(> [data-testid="stElementContainer"] .shoya-empty) > [data-testid="stElementContainer"] [data-testid="stMarkdownContainer"] p strong { font-weight: 600; }
[data-testid="stVerticalBlock"]:has(> [data-testid="stElementContainer"] .shoya-empty) > [data-testid="stElementContainer"] [data-testid="stMarkdownContainer"] p [role="img"] {
  font-size: 24px;
  line-height: 1;
  color: var(--shoya-muted);
  vertical-align: middle;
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
  background-color: var(--shoya-surface) !important;
  color: var(--shoya-text) !important;
  font-size: var(--shoya-font-body);
  font-weight: 600;
  transition: background-color 120ms ease, color 120ms ease;
}
[data-testid="stExpander"] summary:hover { background-color: var(--shoya-surface-2) !important; }
[data-testid="stExpanderDetails"] { padding: var(--shoya-space-3) var(--shoya-space-4) !important; }

/* ---- Inputs, selects, textareas, multiselect tags --------------- */
[data-testid="stTextInputRootElement"],
[data-testid="stTextAreaRootElement"],
[data-testid="stNumberInputContainer"],
[data-baseweb="input"], [data-baseweb="textarea"],
[data-baseweb="select"] > div,
[data-testid="stSelectbox"] .react-aria-ComboBox > div[role="group"],
[data-testid="stMultiSelect"] .react-aria-ComboBox > div[role="group"] {
  border-radius: var(--shoya-radius) !important;
  border: 1px solid var(--shoya-border) !important;
  background-color: var(--shoya-surface-2) !important;
  color: var(--shoya-text) !important;
  font-size: var(--shoya-font-control) !important;
  line-height: 1.5;
  transition: border-color 120ms ease, background-color 120ms ease, color 120ms ease;
}
[data-testid="stTextInputRootElement"]:hover,
[data-testid="stTextAreaRootElement"]:hover,
[data-testid="stNumberInputContainer"]:hover,
[data-baseweb="input"]:hover, [data-baseweb="textarea"]:hover,
[data-baseweb="select"] > div:hover,
[data-testid="stSelectbox"] .react-aria-ComboBox > div[role="group"]:hover,
[data-testid="stMultiSelect"] .react-aria-ComboBox > div[role="group"]:hover {
  border-color: var(--shoya-border-strong) !important;
}
[data-testid="stTextInputRootElement"]:focus-within,
[data-testid="stTextAreaRootElement"]:focus-within,
[data-testid="stNumberInputContainer"]:focus-within,
[data-baseweb="input"]:focus-within, [data-baseweb="textarea"]:focus-within,
[data-baseweb="select"] > div:focus-within,
[data-testid="stSelectbox"] .react-aria-ComboBox > div[role="group"]:focus-within,
[data-testid="stMultiSelect"] .react-aria-ComboBox > div[role="group"]:focus-within {
  border-color: var(--shoya-accent) !important;
}
[data-testid="stTextInputRootElement"]:has(input:disabled),
[data-testid="stTextAreaRootElement"]:has(textarea:disabled),
[data-testid="stNumberInputContainer"]:has(input:disabled),
[data-baseweb="input"]:has(input:disabled),
[data-baseweb="textarea"]:has(textarea:disabled) {
  opacity: 0.45;
  cursor: not-allowed;
}
[data-testid="stTextInputRootElement"]:has(input[aria-invalid="true"]),
[data-testid="stTextAreaRootElement"]:has(textarea[aria-invalid="true"]),
[data-testid="stSelectbox"] [role="group"]:has([aria-invalid="true"]),
[data-testid="stMultiSelect"] [role="group"]:has([aria-invalid="true"]),
[data-baseweb="input"]:has(input[aria-invalid="true"]),
[data-baseweb="textarea"]:has(textarea[aria-invalid="true"]) {
  border-color: var(--shoya-danger) !important;
}
[data-testid="stTextInputRootElement"]:has(input[readonly]) { color: var(--shoya-muted) !important; }
[data-testid="stTextInputRootElement"] input,
[data-testid="stTextAreaRootElement"] textarea,
[data-testid="stNumberInputContainer"] input,
[data-baseweb="input"] input, [data-baseweb="textarea"] textarea,
[data-testid="stSelectbox"] input,
[data-testid="stMultiSelect"] input {
  min-height: 36px;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  background-color: transparent !important;
  color: var(--shoya-text) !important;
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-control) !important;
  line-height: 1.5 !important;
}
[data-testid="stTextAreaRootElement"] textarea,
[data-baseweb="textarea"] textarea {
  min-height: 80px;
  resize: vertical;
}
.stApp input::placeholder, .stApp textarea::placeholder { color: var(--shoya-subtle) !important; }
[data-testid="stMultiSelect"] [data-tag],
span[data-baseweb="tag"] {
  border-radius: var(--shoya-radius-sm) !important;
  border: 1px solid var(--shoya-accent-border) !important;
  background-color: var(--shoya-accent-soft) !important;
  color: var(--shoya-accent-text) !important;
}
[data-testid="stMultiSelect"] [data-tag] span { color: var(--shoya-accent-text) !important; }
[data-testid="stSelectboxVirtualDropdown"],
[data-testid="stMultiSelectDropdown"],
div[data-baseweb="popover"] ul, div[data-baseweb="popover"] [role="listbox"] {
  border: 1px solid var(--shoya-border-strong) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-3) !important;
  box-shadow: var(--shoya-shadow-pop) !important;
}
[data-testid="stSelectboxVirtualDropdown"] [role="option"],
[data-testid="stMultiSelectDropdown"] [role="option"],
div[data-baseweb="popover"] li[role="option"] {
  min-height: 32px;
  padding: 6px 8px;
  border-radius: var(--shoya-radius-sm) !important;
  color: var(--shoya-text);
  transition: background-color 120ms ease, color 120ms ease;
}
[data-testid="stSelectboxVirtualDropdown"] [role="option"]:hover,
[data-testid="stSelectboxVirtualDropdown"] [role="option"][data-focused="true"],
[data-testid="stSelectboxVirtualDropdown"] [role="option"][data-selected="true"],
[data-testid="stSelectboxVirtualDropdown"] [role="option"][aria-selected="true"],
[data-testid="stMultiSelectDropdown"] [role="option"]:hover,
[data-testid="stMultiSelectDropdown"] [role="option"][data-focused="true"],
[data-testid="stMultiSelectDropdown"] [role="option"][data-selected="true"],
[data-testid="stMultiSelectDropdown"] [role="option"][aria-selected="true"],
div[data-baseweb="popover"] li[role="option"]:hover,
div[data-baseweb="popover"] li[role="option"][aria-selected="true"] {
  background-color: var(--shoya-accent-soft) !important;
  color: var(--shoya-accent-text) !important;
}
[data-testid="stCheckbox"] label:hover,
div[role="radiogroup"] label:hover { border-color: var(--shoya-accent) !important; }
div[role="radiogroup"] label:has(input:checked) {
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-accent-text) !important;
}
[data-testid="stRadioOption"][data-selected="true"],
[data-testid="stRadioOption"]:has(input:checked) { color: var(--shoya-accent-text); }
[data-testid="stCheckbox"] label:has(input:checked),
[data-testid="stToggle"] label:has(input:checked) { color: var(--shoya-accent-text); }

/* ---- Tabs & segmented controls ----------------------------------- */
[data-testid="stTabs"] [role="tablist"] {
  border-bottom: 1px solid var(--shoya-border);
  gap: var(--shoya-space-4);
}
[data-testid="stTab"] {
  min-height: 36px;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  border-radius: var(--shoya-radius) var(--shoya-radius) 0 0 !important;
  color: var(--shoya-muted) !important;
  font-size: var(--shoya-font-control) !important;
  font-weight: 500;
  transition: color 120ms ease, background-color 120ms ease;
}
[data-testid="stTab"]:hover { color: var(--shoya-text) !important; }
[data-testid="stTab"][aria-selected="true"],
[data-testid="stTab"][data-selected="true"] {
  color: var(--shoya-text) !important;
  font-weight: 600;
  box-shadow: inset 0 -2px 0 var(--shoya-accent);
}
[data-testid="stTab"] .react-aria-SelectionIndicator {
  background-color: var(--shoya-accent) !important;
  height: 2px !important;
  border-radius: 0 !important;
}
[data-testid="stTabPanel"] { padding-top: var(--shoya-space-4); }
[data-testid="stButtonGroup"] [role="radiogroup"], [data-testid="stSegmentedControl"] {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-2) !important;
}
[data-testid="stButtonGroup"] button, [data-testid="stSegmentedControl"] button {
  min-height: 32px;
  margin: 0 !important;
  padding: var(--shoya-space-1) var(--shoya-space-3) !important;
  border-radius: var(--shoya-radius-sm) !important;
  border: 1px solid transparent !important;
  background-color: transparent !important;
  color: var(--shoya-muted) !important;
  font-family: var(--shoya-font-sans);
  font-size: var(--shoya-font-control) !important;
  font-weight: 500;
  box-shadow: none !important;
  transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}
[data-testid="stButtonGroup"] button:hover,
[data-testid="stSegmentedControl"] button:hover { color: var(--shoya-text) !important; }
[data-testid="stButtonGroup"] button[data-selected="true"],
[data-testid="stButtonGroup"] button[aria-checked="true"],
[data-testid="stButtonGroup"] button[aria-pressed="true"],
[data-testid="stSegmentedControl"] button[aria-pressed="true"] {
  background-color: var(--shoya-accent-soft) !important;
  border-color: var(--shoya-accent) !important;
  color: var(--shoya-accent-text) !important;
  font-weight: 600;
}

/* ---- Progress, alerts, popovers, code, tables -------------------- */
[data-testid="stProgressBarTrack"] {
  height: 4px !important;
  border-radius: var(--shoya-radius) !important;
  overflow: hidden !important;
  background-color: var(--shoya-surface-3) !important;
}
[data-testid="stProgressBarTrack"] > div {
  background-color: var(--shoya-accent) !important;
  transition: transform 200ms ease-out !important;
}
[data-testid="stAlert"], [data-testid="stAlertContainer"] {
  border-radius: var(--shoya-radius) !important;
}
[data-testid="stPopoverBody"], [data-testid="stToast"] {
  border: 1px solid var(--shoya-border-strong) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-3) !important;
  color: var(--shoya-text) !important;
  box-shadow: var(--shoya-shadow-pop) !important;
}
[data-testid="stPopoverBody"] p, [data-testid="stToast"] p,
[data-testid="stPopoverBody"] span, [data-testid="stToast"] span {
  color: var(--shoya-text) !important;
}
[data-testid="stCode"] pre, .stMarkdown pre {
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  background-color: var(--shoya-surface-2) !important;
  color: var(--shoya-text) !important;
}
[data-testid="stCode"] pre, [data-testid="stCode"] code,
.shoya-md pre, .shoya-md pre code {
  font-family: var(--shoya-font-mono) !important;
  font-size: var(--shoya-font-meta) !important;
  line-height: 1.6 !important;
}
[data-testid="stCode"] {
  overflow: hidden;
  border: none !important;
  border-radius: var(--shoya-radius) !important;
  background-color: transparent !important;
}
[data-testid="stCode"] pre, .shoya-md pre { padding: var(--shoya-space-3) var(--shoya-space-4) !important; }
[data-testid="stDataFrame"], [data-testid="stTable"] {
  border: 1px solid var(--shoya-border) !important;
  border-radius: var(--shoya-radius) !important;
  overflow: hidden;
  background-color: var(--shoya-surface);
}
[data-testid="stTable"] > div {
  border: none !important;
  border-radius: 0 !important;
}
[data-testid="stTable"] table { width: 100%; border-collapse: collapse; }
[data-testid="stTable"] thead th {
  background-color: var(--shoya-surface-2) !important;
  color: var(--shoya-label) !important;
  font-size: var(--shoya-font-small) !important;
  font-weight: 600 !important;
  text-align: inherit;
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  border: none !important;
  border-bottom: 1px solid var(--shoya-border) !important;
}
[data-testid="stTable"] tbody td {
  padding: var(--shoya-space-2) var(--shoya-space-3) !important;
  border: none !important;
  border-bottom: 1px solid var(--shoya-border) !important;
  background-color: transparent !important;
  color: var(--shoya-text);
  font-size: var(--shoya-font-control);
  line-height: 1.5;
}
[data-testid="stTable"] tbody tr:last-child td { border-bottom: none !important; }
[data-testid="stTable"] tbody tr:hover td { background-color: var(--shoya-surface-2) !important; }
.block-container .stDataFrame, .block-container table, .block-container .stTable {
  font-size: var(--shoya-font-control);
  line-height: 1.5;
}
[data-testid="stDataFrame"] { font-variant-numeric: tabular-nums; }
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
  font-size: var(--shoya-font-small);
  font-weight: 600;
  line-height: 1.5;
  letter-spacing: 0.01em;
  white-space: nowrap;
  vertical-align: middle;
}
.shoya-badge[data-tone="ok"] { color: var(--shoya-ok); background-color: var(--shoya-ok-subtle); border-color: var(--shoya-ok-border); }
.shoya-badge[data-tone="warn"] { color: var(--shoya-warn); background-color: var(--shoya-warn-subtle); border-color: var(--shoya-warn-border); }
.shoya-badge[data-tone="bad"] { color: var(--shoya-bad); background-color: var(--shoya-bad-subtle); border-color: var(--shoya-bad-border); }
.shoya-badge[data-tone="info"] { color: var(--shoya-info); background-color: var(--shoya-info-subtle); border-color: var(--shoya-info-border); }
.shoya-badge[data-tone="neutral"] { color: var(--shoya-neutral); background-color: var(--shoya-neutral-subtle); border-color: var(--shoya-neutral-border); }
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
  font-size: var(--shoya-font-small);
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
.shoya-page-header-text { display: flex; flex-direction: column; gap: var(--shoya-space-1); min-width: 0; }
.shoya-page-title {
  color: var(--shoya-text);
  font-size: var(--shoya-font-page);
  font-weight: 600;
  line-height: 1.2;
  letter-spacing: -0.015em;
}
.shoya-page-subtitle { color: var(--shoya-muted); font-size: var(--shoya-font-control); line-height: 1.45; }
.shoya-page-header-badge { flex: 0 0 auto; }
.shoya-empty { max-width: 52ch; margin: 0 auto; text-align: center; }
.shoya-empty-desc {
  margin: var(--shoya-space-1) auto 0;
  max-width: 52ch;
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
.shoya-status-row { display: flex; align-items: center; justify-content: space-between; gap: var(--shoya-space-2); }
.shoya-status-label { color: var(--shoya-muted); font-size: var(--shoya-font-small); font-weight: 500; letter-spacing: 0.01em; }
.shoya-status-value { display: inline-flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: var(--shoya-space-1); }
.shoya-status-meta { color: var(--shoya-subtle); font-size: var(--shoya-font-small); }
.shoya-kicker {
  margin: 0 0 var(--shoya-space-1);
  color: var(--shoya-muted);
  font-size: var(--shoya-font-small);
  font-weight: 600;
  letter-spacing: 0.06em;
  line-height: 1.5;
  text-transform: uppercase;
}
.shoya-status-dot { display: inline-block; width: 8px; height: 8px; border-radius: 999px; background-color: var(--shoya-neutral); }
.shoya-status-dot[data-tone="ok"] { background-color: var(--shoya-ok); }
.shoya-status-dot[data-tone="warn"] { background-color: var(--shoya-warn); }
.shoya-status-dot[data-tone="bad"] { background-color: var(--shoya-bad); }
.shoya-status-dot[data-tone="info"] { background-color: var(--shoya-info); }
.shoya-status-dot[data-tone="neutral"] { background-color: var(--shoya-neutral); }

/* ---- Monitor helpers --------------------------------------------- */
.shoya-section-label {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--shoya-space-3);
  margin: var(--shoya-space-6) 0 var(--shoya-space-2);
  padding-top: var(--shoya-space-3);
  border-top: 1px solid var(--shoya-border);
}
.shoya-section-label .shoya-kicker { margin-bottom: 0; letter-spacing: 0.08em; }
.shoya-section-meta { color: var(--shoya-muted); font-size: var(--shoya-font-small); white-space: nowrap; }
.shoya-muted-line { padding: var(--shoya-space-1) 0; color: var(--shoya-muted); font-size: var(--shoya-font-meta); }
.shoya-progress-row { display: flex; align-items: baseline; justify-content: space-between; gap: var(--shoya-space-3); margin-bottom: var(--shoya-space-1); }
.shoya-progress-label { color: var(--shoya-text); font-size: var(--shoya-font-control); }
.shoya-progress-meta { color: var(--shoya-muted); font-size: var(--shoya-font-small); white-space: nowrap; }
.shoya-facts { display: flex; flex-wrap: wrap; gap: var(--shoya-space-2) var(--shoya-space-6); padding: var(--shoya-space-2) 0; }
.shoya-facts[data-tight="true"] { padding-bottom: 0; }
.shoya-fact { display: flex; flex-direction: column; gap: var(--shoya-space-1); min-width: 0; }
.shoya-fact-key { color: var(--shoya-muted); font-size: var(--shoya-font-small); letter-spacing: 0.06em; text-transform: uppercase; }
.shoya-fact-value { color: var(--shoya-text); font-size: var(--shoya-font-meta); overflow-wrap: anywhere; }
.shoya-pipeline { display: flex; align-items: stretch; flex-wrap: wrap; gap: var(--shoya-space-2); }
.shoya-pipeline-stage {
  flex: 1 1 120px;
  min-width: 0;
  padding: var(--shoya-space-2) var(--shoya-space-3);
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
}
.shoya-pipeline-stage[data-hot="true"] { border-color: var(--shoya-accent); }
.shoya-pipeline-arrow { align-self: center; color: var(--shoya-subtle); font-size: var(--shoya-font-meta); }
.shoya-pipeline-role {
  margin-bottom: var(--shoya-space-1);
  color: var(--shoya-muted);
  font-size: var(--shoya-font-small);
  font-weight: 600;
  letter-spacing: 0.06em;
  text-transform: uppercase;
}
.shoya-pipeline-stage[data-hot="true"] .shoya-pipeline-role { color: var(--shoya-accent-text); }
.shoya-pipeline-model { color: var(--shoya-text); font-family: var(--shoya-font-mono); font-size: var(--shoya-font-small); overflow-wrap: anywhere; }
.shoya-hero {
  padding: var(--shoya-space-4) var(--shoya-space-6);
  border: 1px solid var(--shoya-border);
  border-left: 3px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
}
.shoya-hero[data-running="true"] { border-left-color: var(--shoya-accent); }
.shoya-hero-top { display: flex; align-items: center; justify-content: space-between; gap: var(--shoya-space-2); margin-bottom: var(--shoya-space-2); }
.shoya-hero-status { display: flex; align-items: center; gap: var(--shoya-space-2); }
.shoya-hero-status-label {
  color: var(--shoya-neutral);
  font-size: var(--shoya-font-small);
  font-weight: 600;
  letter-spacing: 0.08em;
  text-transform: uppercase;
}
.shoya-hero-status-label[data-tone="ok"] { color: var(--shoya-ok); }
.shoya-hero-status-label[data-tone="warn"] { color: var(--shoya-warn); }
.shoya-hero-status-label[data-tone="bad"] { color: var(--shoya-bad); }
.shoya-hero-status-label[data-tone="info"] { color: var(--shoya-info); }
.shoya-hero-meta { color: var(--shoya-muted); font-family: var(--shoya-font-mono); font-size: var(--shoya-font-small); }
.shoya-hero-title { margin-bottom: var(--shoya-space-1); color: var(--shoya-text); font-size: 22px; font-weight: 600; line-height: 1.25; }
.shoya-hero-detail { color: var(--shoya-muted); font-size: var(--shoya-font-meta); }

/* ---- Project stat tiles ------------------------------------------ */
.shoya-stat-strip { display: flex; flex-wrap: wrap; gap: var(--shoya-space-2); margin-top: var(--shoya-space-1); }
.shoya-stat-tile {
  flex: 1 1 104px;
  min-width: 104px;
  padding: var(--shoya-space-2) var(--shoya-space-3);
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface-2);
}
.shoya-stat-label { color: var(--shoya-muted); font-size: var(--shoya-font-small); line-height: 16px; }
.shoya-stat-value { color: var(--shoya-text); font-size: 20px; font-weight: 600; line-height: 28px; }
.shoya-stat-tile[data-tone="ok"] .shoya-stat-value { color: var(--shoya-ok); }
.shoya-stat-tile[data-tone="warn"] .shoya-stat-value { color: var(--shoya-warn); }
.shoya-stat-tile[data-tone="bad"] .shoya-stat-value { color: var(--shoya-bad); }
.shoya-stat-tile[data-tone="info"] .shoya-stat-value { color: var(--shoya-info); }
.shoya-stat-tile[data-tone="neutral"] .shoya-stat-value { color: var(--shoya-neutral); }

/* ---- QA & Reader helpers ----------------------------------------- */
.shoya-md {
  max-width: 72ch;
  padding: var(--shoya-space-4) var(--shoya-space-6);
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
  color: var(--shoya-text);
  font-size: var(--shoya-font-body);
  line-height: 1.65;
  overflow-wrap: anywhere;
  overflow-x: auto;
}
.shoya-md > :first-child { margin-top: 0; }
.shoya-md > :last-child { margin-bottom: 0; }
.shoya-md h1, .shoya-md h2, .shoya-md h3, .shoya-md h4 {
  margin: 1.25em 0 0.5em;
  padding: 0;
  color: var(--shoya-text);
  font-weight: 600;
  line-height: 1.3;
  letter-spacing: -0.015em;
}
.shoya-md h1 { font-size: 1.375rem; }
.shoya-md h2 { font-size: 1.15rem; }
.shoya-md h3 { font-size: 1rem; }
.shoya-md h4 { font-size: 0.9375rem; }
.shoya-md p, .shoya-md ul, .shoya-md ol, .shoya-md blockquote { margin: 0.75em 0; }
.shoya-md ul, .shoya-md ol { padding-left: 1.5rem; }
.shoya-md a { color: var(--shoya-accent); text-decoration: none; transition: color 120ms ease; }
.shoya-md a:hover { text-decoration: underline; text-underline-offset: 3px; }
.shoya-md code {
  padding: 0.1em 0.35em;
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius-xs);
  background-color: var(--shoya-surface-2);
  color: var(--shoya-text);
  font-family: var(--shoya-font-mono);
  font-size: 0.875em;
}
.shoya-md pre {
  overflow-x: auto;
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface-2);
  color: var(--shoya-text);
}
.shoya-md pre code { padding: 0; border: none; background-color: transparent; }
.shoya-md blockquote { padding-left: var(--shoya-space-3); border-left: 3px solid var(--shoya-border-strong); color: var(--shoya-label); }
.shoya-md img { max-width: 100%; height: auto; border-radius: var(--shoya-radius); }
.shoya-md table { width: 100%; border-collapse: collapse; font-size: var(--shoya-font-control); }
.shoya-md th {
  padding: var(--shoya-space-2) var(--shoya-space-3);
  border: none;
  border-bottom: 1px solid var(--shoya-border);
  background-color: var(--shoya-surface-2);
  color: var(--shoya-label);
  font-size: var(--shoya-font-small);
  font-weight: 600;
  text-align: left;
}
.shoya-md td { padding: var(--shoya-space-2) var(--shoya-space-3); border: none; border-bottom: 1px solid var(--shoya-border); vertical-align: top; }
.shoya-md tbody tr:last-child td { border-bottom: none; }
.shoya-md tbody tr:hover td { background-color: var(--shoya-surface-2); }
.shoya-md.shoya-reader { min-height: 240px; max-height: 68vh; overflow: auto; }
.shoya-md .shoya-reader-table { width: 100%; border-collapse: collapse; font-family: var(--shoya-font-mono); font-size: var(--shoya-font-meta); line-height: 1.65; }
.shoya-md .shoya-reader-table td { padding: 0; border: none; vertical-align: top; }
.shoya-md .shoya-reader-gutter {
  min-width: 3em;
  padding: 0 var(--shoya-space-3);
  border-right: 1px solid var(--shoya-border);
  color: var(--shoya-muted);
  text-align: right;
  white-space: nowrap;
  user-select: none;
  -webkit-user-select: none;
}
.shoya-md .shoya-reader-cell { padding: 0 var(--shoya-space-4) 0 var(--shoya-space-3); white-space: pre-wrap; word-break: break-word; }
.shoya-highlight {
  padding: 0 var(--shoya-space-1);
  border-bottom: 1px solid var(--shoya-accent);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-accent-soft);
  color: var(--shoya-accent-text);
}
.shoya-case-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: var(--shoya-space-4);
  margin: var(--shoya-space-4) 0;
  padding: var(--shoya-space-3) var(--shoya-space-4);
  border: 1px solid var(--shoya-border);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
}
.shoya-case-header-text { min-width: 0; }
.shoya-case-title { color: var(--shoya-text); font-size: 22px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
.shoya-case-badge { flex: 0 0 auto; padding-top: var(--shoya-space-1); }
.shoya-diagnostics {
  margin: 0 0 var(--shoya-space-4);
  padding: var(--shoya-space-3) var(--shoya-space-4);
  border: 1px solid var(--shoya-border);
  border-left: 3px solid var(--shoya-warn);
  border-radius: var(--shoya-radius);
  background-color: var(--shoya-surface);
}
.shoya-diagnostics-title { color: var(--shoya-text); font-size: var(--shoya-font-control); font-weight: 600; }
.shoya-diagnostics-block { margin-top: var(--shoya-space-2); }
.shoya-diagnostics-points { margin: var(--shoya-space-2) 0 0; padding-left: var(--shoya-space-6); color: var(--shoya-text); line-height: 1.55; }
.shoya-timeline {
  display: flex;
  flex-direction: column;
  gap: var(--shoya-space-3);
  margin: var(--shoya-space-4) 0 0 var(--shoya-space-2);
  padding: var(--shoya-space-2) 0 var(--shoya-space-2) var(--shoya-space-6);
  border-left: 2px solid var(--shoya-border);
  list-style: none;
}
.shoya-timeline .shoya-timeline-item { position: relative; margin: 0; padding: 0; color: var(--shoya-text); font-size: var(--shoya-font-control); line-height: 1.55; }
.shoya-timeline .shoya-timeline-item::before {
  content: "";
  position: absolute;
  top: 0.35em;
  left: calc(-1 * var(--shoya-space-6) - var(--shoya-space-2));
  width: 10px;
  height: 10px;
  border: 2px solid var(--shoya-border-strong);
  border-radius: 999px;
  background-color: var(--shoya-surface);
}
.shoya-timeline .shoya-timeline-item[data-active="true"]::before { border-color: var(--shoya-accent); }

@media (prefers-reduced-motion: reduce) {
  .stApp *, .stApp *::before, .stApp *::after {
    transition: none !important;
    scroll-behavior: auto !important;
  }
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


def _semantic_tone(tone: str) -> str:
    key = str(tone or "").strip()
    if key in STATUS_TONES:
        return STATUS_TONES[key]
    low = key.lower()
    for name, semantic in STATUS_TONES.items():
        if name.lower() == low:
            return semantic
    return low if low in _SEMANTIC_TONES else "neutral"


def _badge_html(label: str, tone: str) -> str:
    return (f'<span class="shoya-badge" data-tone="{_semantic_tone(tone)}">'
            f"{_esc(label)}</span>")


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
    """Pure HTML metadata chip row (no Streamlit call; chips are 3px tags)."""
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


def render_empty_state(icon: str, title: str, description: str, *,
                       in_card: bool = False) -> None:
    icon_prefix = f"{icon} " if str(icon or "").strip() else ""
    variant = " shoya-empty--in-card" if in_card else ""
    with st.container(border=not in_card):
        st.markdown(f"{icon_prefix}**{_esc(title)}**")
        st.markdown(
            f'<div class="shoya-empty{variant}">'
            f'<div class="shoya-empty-desc">{_esc(description)}</div></div>',
            unsafe_allow_html=True,
        )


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
        f'<span class="shoya-status-meta"><span class="num">{_esc(healthy)}/{_esc(total)}</span> healthy</span>'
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
    targets = [f".{k} .stButton button", f".{k} button"]
    sel = ", ".join(targets)
    hover = ", ".join(
        f"{target}:hover:not(:disabled), {target}:active:not(:disabled)"
        for target in targets
    )
    if name == "danger":
        return (
            f"{sel} {{ background-color: var(--shoya-danger-bg) !important;"
            " border: 1px solid var(--shoya-danger-border) !important;"
            " color: var(--shoya-danger-text) !important; }\n"
            f"{hover} {{ background-color: var(--shoya-danger-hover) !important;"
            " border-color: var(--shoya-danger) !important;"
            " color: var(--shoya-danger-text) !important; }\n"
        )
    if name == "primary":
        return (
            f"{sel} {{ background-color: var(--shoya-accent) !important;"
            " border: 1px solid var(--shoya-accent) !important;"
            " color: var(--shoya-accent-fg) !important; }\n"
            f"{hover} {{ background-color: var(--shoya-accent-hover) !important;"
            " border-color: var(--shoya-accent-hover) !important;"
            " color: var(--shoya-accent-fg) !important; }\n"
        )
    if name == "tertiary":
        return (
            f"{sel} {{ background-color: transparent !important;"
            " border: 1px solid transparent !important;"
            " color: var(--shoya-accent-text) !important; }\n"
            f"{hover} {{ background-color: var(--shoya-accent-soft) !important;"
            " border-color: var(--shoya-border) !important;"
            " color: var(--shoya-accent-text) !important; }\n"
        )
    return (
        f"{sel} {{ background-color: var(--shoya-surface-2) !important;"
        " border: 1px solid var(--shoya-border-strong) !important;"
        " color: var(--shoya-text) !important; }\n"
        f"{hover} {{ background-color: var(--shoya-surface-3) !important;"
        " border-color: var(--shoya-accent) !important;"
        " color: var(--shoya-text) !important; }\n"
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
