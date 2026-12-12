"""Shared Streamlit UI primitives (Worker 1 foundation).

stdlib + streamlit only. Importing this module has no Streamlit runtime
side effect: every ``st.*`` call happens inside a ``render_*`` function,
and the ``*_html`` helpers are pure (unit-importable and testable).
"""

from __future__ import annotations

import html

import streamlit as st

# Semantic badge colors (single source of truth for web_ui).
STATUS_COLORS = {
    "Done": "#22C55E",
    "Healthy": "#22C55E",
    "NeedsReview": "#F59E0B",
    "Running": "#38BDF8",
    "Pending": "#93C5FD",
    "Skipped": "#A1A1AA",
    "Idle": "#A1A1AA",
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

_SURFACE = "#262626"
_SURFACE_BORDER = "#1E293B"
_MUTED = "#A1A1AA"


def _esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def _tone(status: str) -> str:
    key = str(status or "").strip()
    if key in STATUS_COLORS:
        return key
    low = key.lower()
    for name in STATUS_COLORS:
        if name.lower() == low:
            return name
    return "Idle"


def status_badge_html(status: str) -> str:
    """Pure HTML badge (no Streamlit call)."""
    tone = _tone(status)
    color = STATUS_COLORS[tone]
    return (
        '<span style="display:inline-block;padding:2px 10px;border-radius:999px;'
        f"font-size:13px;font-weight:600;color:{color};"
        f'border:1px solid {color};white-space:nowrap;">{_esc(tone)}</span>'
    )


def render_status_badge(status: str) -> None:
    tone = _tone(status)
    st.markdown(f"{STATUS_ICONS[tone]} {status_badge_html(tone)}",
                unsafe_allow_html=True)


def meta_pills_html(items: list[tuple[str, str]]) -> str:
    """Pure HTML pill row (no Streamlit call)."""
    chips = []
    for label, value in items or []:
        chips.append(
            '<span style="display:inline-block;padding:2px 10px;border-radius:999px;'
            f'font-size:13px;background:{_SURFACE};border:1px solid {_SURFACE_BORDER};'
            f'white-space:nowrap;">{_esc(label)} <b>{_esc(value)}</b></span>'
        )
    return (f'<div style="display:flex;flex-wrap:wrap;gap:6px;">'
            f"{''.join(chips)}</div>")


def render_meta_pills(items: list[tuple[str, str]]) -> None:
    if not items:
        return
    st.markdown(meta_pills_html(items), unsafe_allow_html=True)


def render_page_header(title: str, subtitle: str | None = None,
                       right_badge: str | None = None) -> None:
    sub = (f'<div style="font-size:15px;color:{_MUTED};">{_esc(subtitle)}</div>'
           if subtitle else "")
    right = f"<div>{status_badge_html(right_badge)}</div>" if right_badge else ""
    st.markdown(
        '<div style="display:flex;justify-content:space-between;align-items:center;'
        f"background:{_SURFACE};border:1px solid {_SURFACE_BORDER};"
        'border-radius:10px;padding:12px 16px;margin-bottom:12px;">'
        f'<div><div style="font-size:28px;font-weight:600;">{_esc(title)}</div>'
        f"{sub}</div>{right}</div>",
        unsafe_allow_html=True,
    )


def render_empty_state(icon: str, title: str, description: str) -> None:
    st.markdown(f"{icon} **{_esc(title)}**")
    st.markdown(
        f'<div style="background:{_SURFACE};border:1px solid {_SURFACE_BORDER};'
        'border-radius:10px;padding:12px 16px;">'
        f'<div style="font-size:13px;color:{_MUTED};">{_esc(description)}</div></div>',
        unsafe_allow_html=True,
    )


def render_sidebar_status(live: int, healthy: int, total: int) -> None:
    """Two clean status rows for the sidebar (no dev-tech caption)."""
    worker = "Running" if live > 0 else "Idle"
    st.sidebar.markdown(f"Worker {status_badge_html(worker)}",
                        unsafe_allow_html=True)
    pool_tone = "Healthy" if healthy >= total else ("NeedsReview" if healthy > 0 else "Idle")
    st.sidebar.markdown(
        f"Model Pool {status_badge_html(pool_tone)} "
        f'<span style="font-size:13px;">{_esc(healthy)}/{_esc(total)} healthy</span>',
        unsafe_allow_html=True,
    )


# Plan-compatible aliases (UI_OVERHAUL_PLAN.md Worker 1 names).
def pill(label: str, tone: str = "Idle") -> str:
    color = STATUS_COLORS.get(_tone(tone), STATUS_COLORS["Idle"])
    return (
        '<span style="display:inline-block;padding:2px 10px;border-radius:999px;'
        f"font-size:13px;font-weight:600;color:{color};"
        f'border:1px solid {color};white-space:nowrap;">{_esc(label)}</span>'
    )


def pills(items: list[tuple[str, str]]) -> None:
    render_meta_pills(items)


def status_line(live: int, healthy: int, total: int) -> None:
    render_sidebar_status(live, healthy, total)


def empty_state(icon: str, title: str, description: str) -> None:
    render_empty_state(icon, title, description)
