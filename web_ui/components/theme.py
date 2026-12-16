"""Design tokens for the shoya ``web_ui`` design system (Dark active).

Single source of truth for colors, radii, spacing, type scale and status
mapping, extracted from ``components/ui.py`` to keep that module focused on
CSS rules and helpers. Values mirror
``ai-guide/styleguide/css-styleguide.md`` §3. ``ui._root_vars()`` emits the
Dark values into ``:root``; ``LIGHT_COLORS`` is the future Light spec only
and is never emitted while ``config.toml`` pins ``theme.base = "dark"``.
"""

from __future__ import annotations

COLORS = {
    "bg": "#111418",
    "surface": "#171C23",
    "surface-2": "#1D242D",
    "surface-3": "#242C37",
    "surface-header": "rgba(17, 20, 24, 0.86)",
    "border": "#2A323D",
    "border-strong": "#3A4554",
    "text": "#E6EDF3",
    "label": "#C9D2DC",
    "muted": "#9AA6B2",
    "subtle": "#818C99",
    "accent": "#60A5FA",
    "accent-hover": "#93C5FD",
    "accent-fg": "#090B0F",
    "accent-text": "#BFDBFE",
    "accent-soft": "rgba(96, 165, 250, 0.12)",
    "accent-border": "rgba(96, 165, 250, 0.32)",
    "focus": "#60A5FA",
    "danger": "#F87171",
    "danger-text": "#FCA5A5",
    "danger-bg": "rgba(248, 113, 113, 0.12)",
    "danger-border": "rgba(248, 113, 113, 0.45)",
    "danger-hover": "rgba(248, 113, 113, 0.22)",
    # Semantic status triads (base / subtle fill / border).
    "ok": "#4ADE80",
    "ok-subtle": "rgba(74, 222, 128, 0.12)",
    "ok-border": "rgba(74, 222, 128, 0.30)",
    "warn": "#FBBF24",
    "warn-subtle": "rgba(251, 191, 36, 0.12)",
    "warn-border": "rgba(251, 191, 36, 0.30)",
    "bad": "#F87171",
    "bad-subtle": "rgba(248, 113, 113, 0.12)",
    "bad-border": "rgba(248, 113, 113, 0.30)",
    "info": "#60A5FA",
    "info-subtle": "rgba(96, 165, 250, 0.12)",
    "info-border": "rgba(96, 165, 250, 0.32)",
    "neutral": "#94A3B8",
    "neutral-subtle": "rgba(148, 163, 184, 0.12)",
    "neutral-border": "rgba(148, 163, 184, 0.30)",
}

# Future Light spec (styleguide §3.1/§3.2, §6.2) — not emitted in :root.
LIGHT_COLORS = {
    "bg": "#F5F6F8",
    "surface": "#FFFFFF",
    "surface-2": "#EEF1F5",
    "surface-3": "#E4E9EF",
    "surface-header": "rgba(245, 246, 248, 0.86)",
    "border": "#D8DEE6",
    "border-strong": "#B6C0CC",
    "text": "#111418",
    "label": "#2B3440",
    "muted": "#52606E",
    "subtle": "#5F6D7B",
    "accent": "#1D4ED8",
    "accent-hover": "#1E40AF",
    "accent-fg": "#FFFFFF",
    "accent-text": "#1E3A8A",
    "accent-soft": "rgba(29, 78, 216, 0.08)",
    "accent-border": "rgba(29, 78, 216, 0.28)",
    "focus": "#1D4ED8",
    "danger": "#B91C1C",
    "danger-text": "#991B1B",
    "danger-bg": "rgba(185, 28, 28, 0.10)",
    "danger-border": "rgba(185, 28, 28, 0.40)",
    "danger-hover": "rgba(185, 28, 28, 0.16)",
    "ok": "#15803D",
    "ok-subtle": "rgba(21, 128, 61, 0.10)",
    "ok-border": "rgba(21, 128, 61, 0.28)",
    "warn": "#B45309",
    "warn-subtle": "rgba(180, 83, 9, 0.10)",
    "warn-border": "rgba(180, 83, 9, 0.28)",
    "bad": "#B91C1C",
    "bad-subtle": "rgba(185, 28, 28, 0.10)",
    "bad-border": "rgba(185, 28, 28, 0.28)",
    "info": "#1D4ED8",
    "info-subtle": "rgba(29, 78, 216, 0.08)",
    "info-border": "rgba(29, 78, 216, 0.28)",
    "neutral": "#64748B",
    "neutral-subtle": "rgba(100, 116, 139, 0.10)",
    "neutral-border": "rgba(100, 116, 139, 0.28)",
}

RADIUS = "4px"
RADIUS_SM = "3px"
RADIUS_XS = "2px"
SPACING = {
    "1": "4px",
    "2": "8px",
    "3": "12px",
    "4": "16px",
    "6": "24px",
    "8": "32px",
}
FONT_SANS = ('"Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", '
             'Roboto, sans-serif')
FONT_MONO = ('"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, '
             'Monaco, Consolas, monospace')
TYPE_SCALE = {
    "page": "28px",
    "section": "18px",
    "body": "15px",
    "meta": "13px",
    "control": "14px",
    "small": "12px",
}
SHADOW_SM = "0 1px 2px rgba(0, 0, 0, 0.40)"
SHADOW_POP = ("0 16px 40px -6px rgba(0, 0, 0, 0.60), "
              "0 4px 12px -2px rgba(0, 0, 0, 0.45)")
BACKDROP = "rgba(0, 0, 0, 0.65)"

# Status -> semantic role; STATUS_COLORS stays the single badge source.
STATUS_TONES = {
    "Done": "ok",
    "Healthy": "ok",
    "NeedsReview": "warn",
    "Running": "info",
    "Pending": "neutral",
    "Skipped": "neutral",
    "Idle": "neutral",
}
STATUS_COLORS = {status: COLORS[tone] for status, tone in STATUS_TONES.items()}
STATUS_ICONS = {
    "Done": ":material/check_circle:",
    "Healthy": ":material/check_circle:",
    "NeedsReview": ":material/warning:",
    "Running": ":material/sync:",
    "Pending": ":material/schedule:",
    "Skipped": ":material/schedule:",
    "Idle": ":material/schedule:",
}
