# shoya CSS styleguide (`web_ui/` Streamlit)

> **Superseded (Item 86, 2026-12-20):** `web_ui/` wurde entfernt; das
> Solid-Frontend in `web/` folgt [`web/STYLE.md`](../../web/STYLE.md).
> Dieses Dokument bleibt als historische Design-Referenz.

Authoritative CSS and design-system reference for the shoya Streamlit
dashboard. Single source of truth remains [`AGENT.md`](../../AGENT.md) —
on conflict, `AGENT.md` §2 wins. A future implementation pass must turn
this specification into production CSS **only** in:

- `web_ui/.streamlit/config.toml` (Streamlit theme + widget defaults), and
- `web_ui/components/ui.py` (token tables, `_root_vars()`,
  `_GLOBAL_RULES`, `GLOBAL_CSS`, `inject_global_css()`, scoped button
  variants and pure HTML helpers).

No other file owns global design tokens or injects global CSS. This file
is a specification only: this phase changed no production code, no
`config.toml`, no Python, no Rust, and created no commit.

## 1. Status, scope and sources

### 1.1 Non-negotiables

- **Streamlit only.** No separate frontend, no SolidJS/React, no custom
  JavaScript, no font CDN/`@font-face` download, no extra CSS files, no
  new Python or JS dependencies. `web_ui/requirements.txt` stays
  `streamlit>=1.33`; views may only use stdlib + Streamlit + `web_ui`
  components.
- **Brace UI is a pattern reference, not a dependency.** `brace-ui` is
  an unstyled SolidJS 2.0 primitive library (Base UI semantics); its
  components/CSS are never imported or copied. Only accessibility,
  naming/state and interaction patterns are borrowed (see §6).
- **No benchmark identity.** `/tmp/shoya-ref-styles.css` is the
  "Harness Benchmarks" design layer of another project. Its mechanics
  (role tokens, light+dark tables, hairlines, radii hierarchy, focus,
  elevation, Markdown/reader surface, timeline, tabular numerals) are
  reused or adapted; its branding, copy, component demos, pale/warm
  surface identity and benchmark-specific styles are rejected.
- **Dark-first, theme-complete.** `config.toml` sets `base = "dark"` and
  that stays active. Both Dark and Light token values are specified
  below so a later theme phase is token-only; Light is not enabled here
  and must not be half-activated with `prefers-color-scheme` while
  Streamlit's `base` is pinned to `"dark"`.

### 1.2 Sources reviewed (2026-12-16)

| Source | What was read | What it contributed |
| --- | --- | --- |
| Reference CSS | `/tmp/shoya-ref-styles.css`, all 312 lines | Role tokens (Light/Dark), semantic status triads, type stack, radii 2/4/5, shadow/backdrop, focus ring, links, `.num`, `pre.dump`, `.md` reader surface, `.timeline`, 120ms transitions, reduced-motion rule, form inheritance |
| Brace UI docs (`llms.txt` index + Markdown endpoints) | `https://brace-ui.subf.dev/overview/quick-start.md`, `/overview/accessibility.md`, `/handbook/styling.md`, `/handbook/animation.md`, `/handbook/forms.md`, `/components/button.md`, `/components/input.md`, `/components/select.md`, `/components/textarea.md`, `/components/field.md`, `/components/tabs.md`, `/components/segmented-control.md`, `/components/progress.md`, `/components/meter.md`, `/components/checkbox.md`, `/components/switch.md`, `/components/dialog.md`, `/components/popover.md`, `/components/tooltip.md`, `/components/toast.md` | Accessible naming (label → control → description → error), state attributes (`data-*`/ARIA), `:focus-visible`, loading/disabled semantics, Progress vs. Meter, Tooltip vs. Popover, toast behavior, overlay/focus rules; Solid-only mechanics explicitly rejected |
| Current Shoya foundation | `web_ui/components/ui.py` (685 lines: `COLORS`, `RADIUS`, `RADIUS_SM`, `SPACING`, `TYPE_SCALE`, `STATUS_COLORS`, `STATUS_ICONS`, `_root_vars`, `_GLOBAL_RULES`, `GLOBAL_CSS`, `button_variant_css`, helpers), `web_ui/.streamlit/config.toml`, `web_ui/app.py` (sidebar nav/status), `web_ui/components/widgets.py`, views (`overview`, `project`, `monitor`, `lexicon`, `qa`, `settings`) | Baseline tokens, 4px radii/config, sidebar nav/status, page header, buttons, inputs, tabs, code, tables, popovers, empty states, badges |

GitHub `subframe7536/brace-ui` was not needed; the published docs were
sufficient and authoritative.

### 1.3 Verdict vocabulary

Throughout this document each reference/current rule is marked:

- **1:1 übernehmen** — adopt unchanged into the Shoya token/rule set.
- **anpassen** — adopt the mechanism, adjust values/spacing/contrast/scope
  to Shoya and Streamlit.
- **verwerfen** — reject for Shoya/Streamlit (wrong stack, wrong
  identity, or harms usability).

## 2. Design principles

1. **Precision developer-tool aesthetic.** Flat surfaces, 1px hairlines,
   quiet neutral hierarchy, one restrained blue accent, tabular numerals
   for dense data, no decorative gradients or glows.
2. **Border-first elevation.** Cards, inputs and buttons are defined by
   surfaces and borders, not shadows. `shadow-pop` is reserved for
   floating overlays; `shadow-sm` for sticky headers at most.
3. **Crisp, architectural radii.** 2 / 3 / 4 px only. No bubbly/pill
   shapes; the only `999px` circles are status dots and timeline nodes.
4. **4px rhythm.** Every spacing, padding and gap derives from the 4px
   scale (4, 8, 12, 16, 24, 32 px).
5. **Accessible by construction.** WCAG AA contrast for text/icons,
   visible `:focus-visible`, labels bound to controls, icon+label status
   (never color alone), 36px minimum control target.
6. **Streamlit-native first.** Use Streamlit widgets and HTML helper
   primitives (`st.markdown` HTML, keyed button variants); never emulate
   JS behavior in CSS.

## 3. Tokens

All CSS custom properties are named `--shoya-<role>` and emitted from
Python token tables in `web_ui/components/ui.py` via `_root_vars()`.
No raw hex/rgba values outside those tables. Existing keys preserve their
names so current `GLOBAL_CSS` selectors keep working.

### 3.1 Color tokens (Dark active / Light future spec)

Dark is Shoya's canonical dark slate identity (1:1 current values except
the documented contrast/accent changes); Light adapts the reference's
high-contrast palette to Shoya's cool-slate neutrals.

| Token (existing `COLORS` key) | Role | Dark (active) | Light (future) | Verdict |
| --- | --- | --- | --- | --- |
| `--shoya-bg` (`bg`) | App background | `#111418` | `#F5F6F8` | Dark 1:1; Light adapted from ref `--bg` |
| `--shoya-surface` (`surface`) | Sidebar, cards, reader card | `#171C23` | `#FFFFFF` | Dark 1:1; maps ref `--surface` |
| `--shoya-surface-2` (`surface-2`) | Inputs, inset panels, chips, code | `#1D242D` | `#EEF1F5` | Dark 1:1; maps ref `--surface-subtle` |
| `--shoya-surface-3` (`surface-3`) | Hover/raised, popovers | `#242C37` | `#E4E9EF` | Dark 1:1; maps ref `--surface-hover` |
| `--shoya-border` (`border`) | Hairlines, card/input borders | `#2A323D` | `#D8DEE6` | 1:1 / Light adapted |
| `--shoya-border-strong` (`border-strong`) | Emphasis, hover/popover border | `#3A4554` | `#B6C0CC` | 1:1 / Light adapted |
| `--shoya-text` (`text`) | Primary ink | `#E6EDF3` | `#111418` | Dark 1:1 (maps ref `--fg`) |
| `--shoya-label` (`label`) | Labels, secondary ink, blockquote | `#C9D2DC` | `#2B3440` | Dark 1:1 (maps ref `--fg-secondary`) |
| `--shoya-muted` (`muted`) | Subtitles, meta, captions | `#9AA6B2` | `#52606E` | Dark 1:1; Light adapted |
| `--shoya-subtle` (`subtle`) | Tertiary/de-emphasized meta | `#818C99` (was `#78838F`) | `#5F6D7B` | **anpassen** for AA ≥4.5:1 on bg/surface/surface-2 |
| `--shoya-accent` (`accent`) | Primary fill, links, active border | `#60A5FA` (was `#3B82F6`) | `#1D4ED8` | **anpassen** (AA contrast with `accent-fg`; matches ref Dark) |
| `--shoya-accent-hover` (`accent-hover`) | Hover fill | `#93C5FD` (was `#2563EB`) | `#1E40AF` | 1:1 ref |
| `--shoya-accent-fg` (`accent-fg`, new) | Ink on solid accent | `#090B0F` | `#FFFFFF` | 1:1 ref; 7.75:1 dark, 6.70:1 light |
| `--shoya-accent-text` (`accent-text`) | Ink on `accent-soft` (selected, ghost) | `#BFDBFE` | `#1E3A8A` | Dark 1:1; Light adapted |
| `--shoya-accent-soft` (`accent-soft`) | Selected fill, ghost hover | `rgba(96, 165, 250, 0.12)` | `rgba(29, 78, 216, 0.08)` | **anpassen** to new Dark accent; ref Light 1:1 |
| `--shoya-accent-border` (`accent-border`, new) | Selected/tag outline | `rgba(96, 165, 250, 0.32)` | `rgba(29, 78, 216, 0.28)` | 1:1 ref |
| `--shoya-focus` (`focus`) | Focus ring | `#60A5FA` | `#1D4ED8` | 1:1 Dark; equals accent in both themes |
| `--shoya-surface-header` (`surface-header`, optional new) | Sticky header backdrop | `rgba(17, 20, 24, 0.86)` | `rgba(245, 246, 248, 0.86)` | Adopted from ref, tinted to Shoya bg; only if a sticky header exists |

Contrast spot checks (computed): text/bg 15.6:1 dark, 17.1:1 light;
muted/surface 6.9:1 dark, 6.5:1 light; subtle/surface 5.4:1 dark,
5.3:1 light; `accent-fg`/accent 7.75:1 dark, 6.70:1 light. Do not place
`subtle` text on `surface-3` (below 4.5:1); use `muted` there.

### 3.2 Semantic status tokens and status mapping

Reference triads (`base` / `subtle` fill / `border`) are adopted 1:1 for
`ok`, `warn`, `bad`; `info` aliases accent, `neutral` is adapted from
current Shoya slate. Status color is only used in badges, dots, icons
and small accents — never as large surface fills or body text.

| Token | Dark base | Light base | Dark subtle / border | Light subtle / border | Verdict |
| --- | --- | --- | --- | --- | --- |
| `--shoya-ok`, `-subtle`, `-border` | `#4ADE80` | `#15803D` | `rgba(74, 222, 128, 0.12)` / `rgba(74, 222, 128, 0.30)` | `rgba(21, 128, 61, 0.10)` / `rgba(21, 128, 61, 0.28)` | 1:1 ref |
| `--shoya-warn`, `-subtle`, `-border` | `#FBBF24` | `#B45309` | `rgba(251, 191, 36, 0.12)` / `rgba(251, 191, 36, 0.30)` | `rgba(180, 83, 9, 0.10)` / `rgba(180, 83, 9, 0.28)` | 1:1 ref |
| `--shoya-bad`, `-subtle`, `-border` | `#F87171` | `#B91C1C` | `rgba(248, 113, 113, 0.12)` / `rgba(248, 113, 113, 0.30)` | `rgba(185, 28, 28, 0.10)` / `rgba(185, 28, 28, 0.28)` | 1:1 ref |
| `--shoya-info`, `-subtle`, `-border` | `#60A5FA` | `#1D4ED8` | `= accent-soft` / `= accent-border` | `= accent-soft` / `= accent-border` | adapted from accent |
| `--shoya-neutral`, `-subtle`, `-border` | `#94A3B8` | `#64748B` | `rgba(148, 163, 184, 0.12)` / `rgba(148, 163, 184, 0.30)` | `rgba(100, 116, 139, 0.10)` / `rgba(100, 116, 139, 0.28)` | adapted from current slate |

Mapping of existing `STATUS_COLORS` (single source for badges):

| Status | Semantic role | Dark text/icon | Light text/icon | Current → target |
| --- | --- | --- | --- | --- |
| `Done`, `Healthy` | `ok` | `#4ADE80` | `#15803D` | `#22C55E` → `ok` (**anpassen**, AA) |
| `NeedsReview` | `warn` | `#FBBF24` | `#B45309` | `#F59E0B` → `warn` (**anpassen**) |
| `Running` | `info` | `#60A5FA` | `#1D4ED8` | `#60A5FA` 1:1 Dark, Light added |
| `Pending` | `neutral` | `#94A3B8` | `#64748B` | `#93C5FD` → `neutral` (**anpassen**, 4 tones instead of near-duplicate blues) |
| `Skipped`, `Idle` | `neutral` | `#94A3B8` | `#64748B` | `#94A3B8` 1:1 Dark, Light added |

Danger action tokens (current API keys preserved; Dark 1:1 except base
aligned with `bad`; Light added):

| Token (`COLORS` key) | Dark | Light | Verdict |
| --- | --- | --- | --- |
| `--shoya-danger` (`danger`) | `#F87171` | `#B91C1C` | Alias of `bad` base |
| `--shoya-danger-text` (`danger-text`) | `#FCA5A5` | `#991B1B` | Dark 1:1; Light added |
| `--shoya-danger-bg` (`danger-bg`) | `rgba(248, 113, 113, 0.12)` | `rgba(185, 28, 28, 0.10)` | Dark 1:1; Light ref-adapted |
| `--shoya-danger-border` (`danger-border`) | `rgba(248, 113, 113, 0.45)` | `rgba(185, 28, 28, 0.40)` | Dark 1:1; **anpassen** (stronger than status border `.30` for buttons) |
| `--shoya-danger-hover` (`danger-hover`) | `rgba(248, 113, 113, 0.22)` | `rgba(185, 28, 28, 0.16)` | Dark 1:1; Light added |

### 3.3 Typography

Reference font stacks are adopted as **fallback-only** declarations (no
font download, no CDN; Inter/JetBrains Mono are used only if installed
locally). Shoya's 15px dense app scale is kept; the reference's 16px body
and 650 heading weight are rejected/adapted.

| Token / role | Value | Verdict |
| --- | --- | --- |
| `--shoya-font-sans` (new) | `"Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif` | 1:1 ref, fallback-only |
| `--shoya-font-mono` (new) | `"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace` | 1:1 ref, fallback-only |
| `--shoya-font-page` (`TYPE_SCALE["page"]`) | `28px`, weight `600`, line-height `1.25`, tracking `-0.015em` | Size 1:1; weight **anpassen** (650 → 600) |
| `--shoya-font-section` (`TYPE_SCALE["section"]`) | `18px`, weight `600`, line-height `1.35`, tracking `-0.005em` | 1:1; weight 600 consistent |
| Subheading / h4 | `15px`, weight `600`, line-height `1.4` | 1:1 current |
| `--shoya-font-body` (`TYPE_SCALE["body"]`) | `15px`, weight `400`, line-height `1.55` (reader `1.65`) | 1:1 current; ref 16px **verwerfen** |
| `--shoya-font-control` (new) | `14px`, weight `500` (labels/inputs) or `600` (buttons/selected) | 1:1 current component CSS |
| `--shoya-font-meta` (`TYPE_SCALE["meta"]`) | `13px`, weight `400`, line-height `1.45`; labels `550`/`600` → use `600` | 1:1 current |
| `--shoya-font-small` (new) | `12px`, weight `600`, line-height `1.5`, tracking `0.01em` (badges/chips) | 1:1 current badges |
| Reader headings (`.shoya-md`) | h1 `22px` (`1.375rem`), h2 `18px` (`1.15rem`), h3 `16px` (`1rem`), h4 `15px`, weight `600`, line-height `1.3`, tracking `-0.015em` | Adapted from ref relative scale to 15px base |

Rules: body line-height `1.55` for app UI, `1.65` inside Markdown/reader;
antialiasing `-webkit-font-smoothing: antialiased`; no italic body text;
tabular numerals (`.num` / numeric cells) use
`font-variant-numeric: tabular-nums` with `--shoya-font-mono`.

### 3.4 Spacing (4px system)

Keep existing `SPACING` keys (no renaming):

| Token | Value | Typical use |
| --- | --- | --- |
| `--shoya-space-1` | `4px` | Micro gap, label margin, icon gap |
| `--shoya-space-2` | `8px` | Chip/button inner gap, compact padding |
| `--shoya-space-3` | `12px` | Button/input padding, table cell |
| `--shoya-space-4` | `16px` | Card padding, section gap |
| `--shoya-space-6` | `24px` | Page header padding-x, block gap |
| `--shoya-space-8` | `32px` | Page top/bottom padding |

Reference arbitrary values snap to this scale: `14px → 12px` or `16px`
(blockquote padding `14px → 12px`, pre padding `12px 14px → 12px 16px`),
`18px 22px → 16px 24px` (Markdown card padding), `4px` stays `4px`.
Interior micro-adjustments of `2px` are allowed only for hairline offsets
(e.g. nav link margin, segmented container padding), never as a spacing
system. Use 0 only for flush edges.

### 3.5 Radii

Reference 2/4/5 px is mapped to Shoya's 2/3/4 px standard:

| Token | Value | Use | Verdict |
| --- | --- | --- | --- |
| `--shoya-radius-xs` (new) | `2px` | Inline code, nested micro tags | 1:1 ref `--radius-xs` |
| `--shoya-radius-sm` (`RADIUS_SM`) | `3px` | Badges, meta chips, select options, multiselect tags | **anpassen** (Shoya 3px retained; ref `--radius-sm` 4px) |
| `--shoya-radius` (`RADIUS`) | `4px` | Buttons, inputs, textareas, selects, cards, containers, tabs (top corners), expanders, alerts, code blocks, Markdown/reader, popovers, progress track, tables, images | 1:1 current/config 4px |
| `999px` | circle | **Only** status dots and timeline nodes | Allowed exception; ref timeline dot |
| `5px` | — | Not adopted as default; no `--radius-md: 5px` token | **verwerfen** (Shoya standard is 3–4px) |

Never apply `border-radius: 999px` / `border-radius: 50%` to badges,
chips, tags, meta rows, buttons, inputs, tabs or cards. `span[data-baseweb="tag"]`
uses `radius-sm` (3px), matching current CSS.

### 3.6 Borders, elevation, focus

**Borders:** `1px solid var(--shoya-border)` default; `border-strong` for
input/popover boundaries and hover/selected emphasis. Widths: `1px`
borders, `2px` focus outline, `2px` active nav/tab indicator, `3px`
blockquote left rule. `config.toml` keeps `showWidgetBorder = true`,
`showSidebarBorder = true`, `borderColor = #2A323D` (1:1 current).
Never use heavy 2px card borders.

**Elevation** (adopted from reference, tinted to Shoya ink; Dark and
Light swapped where appropriate):

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `--shoya-shadow-sm` | `0 1px 2px rgba(17, 20, 24, 0.05)` | `0 1px 2px rgba(0, 0, 0, 0.40)` | Sticky header only; optional |
| `--shoya-shadow-pop` | `0 12px 32px -4px rgba(17, 20, 24, 0.12), 0 2px 6px -1px rgba(17, 20, 24, 0.06)` | `0 16px 40px -6px rgba(0, 0, 0, 0.60), 0 4px 12px -2px rgba(0, 0, 0, 0.45)` | Popovers, dropdowns, dialogs, toasts (with `border-strong`) |
| `--shoya-backdrop` | `rgba(17, 20, 24, 0.42)` | `rgba(0, 0, 0, 0.65)` | Modal backdrop where Shoya styles one |

Buttons, inputs, cards and tables stay flat (`box-shadow: none`) — 1:1
current. Popovers combine `surface-3` + `1px border-strong` + `radius
4px` + `shadow-pop`; border remains the primary boundary.

**Focus** (reference `:focus-visible` rule 1:1, coverage **anpassen**):

```css
:focus-visible {
  outline: 2px solid var(--shoya-focus);
  outline-offset: 2px;
}
```

Apply to every interactive selector: buttons, links, inputs, textareas,
selects, checkboxes, radios, toggles, tabs, segmented items, expander
summaries, nav links and popover/menu items. Use `:focus-visible` (not
`:focus`) so pointer clicks do not show rings; never `outline: none`
without an equivalent visible ring. For tabs/segmented items inside tight
borders, `outline-offset: -2px` is the only allowed exception to avoid
clipping; focus is token-identical to accent (`#60A5FA` dark, `#1D4ED8`
light).

### 3.7 Naming conventions (variables and classes)

- **CSS variables:** `--shoya-<role>` in kebab-case, role-based (never
  value-based): `--shoya-accent`, not `--shoya-blue`; state/ink suffixes
  stay consistent: `-hover`, `-text`, `-fg`, `-soft`, `-border`,
  `-subtle`, `-bg`. Status triads use `--shoya-<tone>`,
  `--shoya-<tone>-subtle`, `--shoya-<tone>-border`; existing `COLORS`
  keys map 1:1 (`surface-2` → `--shoya-surface-2`). Add new tokens only
  when a distinct semantic role exists; never component-prefixed tokens
  (`--btn-bg`, `--card-radius`) or duplicate aliases.
- **Helper classes:** global HTML helpers use the `.shoya-*` prefix in
  kebab-case, flat compound names matching current DOM:
  `.shoya-page-header`, `.shoya-page-header-text`, `.shoya-page-title`,
  `.shoya-page-subtitle`, `.shoya-page-header-badge`, `.shoya-badge`,
  `.shoya-meta-row`, `.shoya-meta`, `.shoya-meta-label`,
  `.shoya-meta-value`, `.shoya-empty-desc`, `.shoya-sidebar-status`,
  `.shoya-status-row`, `.shoya-status-label`, `.shoya-status-value`,
  `.shoya-status-meta`, `.shoya-md` (reader container). No generic
  `.btn`, `.card`, `.badge`, `.primary`, `.active` or BEM-only variants
  that could collide with Streamlit/Emotion classes.
- **States and scoping:** style state via semantic attributes
  (`[aria-selected="true"]`, `[aria-pressed="true"]`, `[data-selected]`,
  `[data-baseweb]`, `:has(input:checked)`) rather than ad-hoc state class
  names. Per-widget variants are scoped with `_key_class(key)` →
  `.st-key-<sanitized-key>`; injected style blocks carry
  `data-shoya="global"` or `data-shoya="button-variant"` and are the only
  style tags emitted by `ui.py`.
- **Legacy names:** keep `tertiary` (API key for ghost) and `pill()` /
  `meta_pills_html()` (API names for rectangular meta chips) documented
  as legacy; do not introduce new `pill`/`tertiary` names elsewhere.

## 4. Component conventions

Base rules for every control: `box-sizing: border-box`, font inherits
`--shoya-font-sans`, color inherits; interactive transition is
`background-color 120ms ease, border-color 120ms ease, color 120ms ease`
(1:1 reference/current). No transform/scale effects on buttons.

### 4.1 Buttons

Canonical variants: **primary**, **secondary**, **danger**, **ghost**.
The existing `tertiary` name in `_BUTTON_VARIANTS` /
`button_variant_css()` is the legacy API name for **ghost**; keep the API
until a later code phase, treat `tertiary` visually and in docs as ghost.
No fifth variant, no pill buttons.

Shared geometry (1:1 current): `min-height: 36px`, padding `6px 12px`,
border `1px solid`, `border-radius: 4px`, font `14px`/`600`/`1.4`,
`display: inline-flex`, `align-items: center`, `justify-content: center`,
gap `8px`, `box-shadow: none`, `cursor: pointer`. Disabled:
`opacity: 0.45`, `cursor: not-allowed`, no shadow. Active state:
`filter: none`; reuse hover background/border (no scale).

| Variant | Default (bg / border / text) | Hover (bg / border / text) | Use |
| --- | --- | --- | --- |
| Primary | `accent` / `accent` / `accent-fg` | `accent-hover` / `accent-hover` / `accent-fg` | One primary action per view/region (Save, Apply, Start) |
| Secondary (Streamlit default) | `surface-2` / `border-strong` / `text` | `surface-3` / `accent` / `text` | Standard actions (Rescan, Open, Cancel, Download) |
| Ghost (`tertiary`) | `transparent` / `transparent` / `accent-text` | `accent-soft` / `border` / `accent-text` | Low-emphasis toolbar/row actions |
| Danger | `danger-bg` / `danger-border` / `danger-text` | `danger-hover` / `danger` / `danger-text` | Destructive actions only; confirm irreversible ones |

Fixes for the implementation phase: replace hardcoded `#FFFFFF` in
secondary hover with `var(--shoya-text)`; replace hardcoded `#FEE2E2` in
danger hover with `var(--shoya-danger-text)`; primary text uses
`var(--shoya-accent-fg)` instead of `#FFFFFF`. Icon-only buttons keep the
36×36px box, `radius 4px` and require an accessible name (`aria-label` or
visible text); Streamlit `st.button(..., icon=...)` keeps its label.
Loading: change label text while disabled (Brace UI `focusableWhenDisabled`
pattern approximated with state label; no custom spinner JS).

### 4.2 Inputs, selects, textareas

Shoya's field pattern follows Brace UI `Field` semantics (visible label →
control → description/help → error):

- **Label**: `13px`, weight `600` (current `550` → standardize `600`),
  color `label`, `margin-bottom: 4px`. Every control has a visible label
  or, if space-constrained, `aria-label`; placeholder is never the label.
- **Control**: `min-height: 36px`, padding `8px 12px`, background
  `surface-2`, border `1px solid var(--shoya-border)`, radius `4px`,
  font `14px`/`1.5`, color `text`; placeholder `subtle`; transition
  border/background 120ms.
- **States**: hover border `border-strong`; focus `:focus-visible` ring
  plus border `accent` (or `:focus-within` border accent); disabled
  `opacity: 0.45` + `not-allowed`; invalid border `danger` plus error
  text `13px` `danger-text`; read-only keeps `surface-2` with `muted`
  text and no focus ring change.
- **Textarea**: same as input, `min-height: 80px`, padding `8px 12px`,
  `resize: vertical`; references `autoResize` behavior is native
  Streamlit/textarea only, no JS growth script.
- **Select**: trigger matches Input; popup uses `surface-3`, border
  `border-strong`, radius `4px`, `shadow-pop`; options `min-height: 32px`,
  padding `6px 8px`, radius `3px` (`radius-sm`), hover/highlighted bg
  `accent-soft` + text `accent-text`; selected option may show check icon;
  multiselect tags: `radius-sm` 3px, bg `accent-soft`, border
  `accent-border`, text `accent-text` (replace hardcoded
  `rgba(59, 130, 246, 0.35)`).
- **Checkbox / radio / toggle**: label text `14px` `text`; checked label
  `accent-text` (current 1:1); 16px box; rely on Streamlit theme for
  native shapes, no pill wrappers. `div[role="radiogroup"]` and
  `checkbox`/`toggle` checked selectors stay centralized.
- **Help/description**: `13px` `muted`, line-height `1.45`, margin-top
  `4px`. Error uses `danger-text`.

### 4.3 Tabs and segmented controls

- **Tabs** (local page sections; primary navigation stays in the sidebar):
  list has `1px` bottom border `border`; tab `min-height: 36px`, padding
  `8px 12px`, radius `4px 4px 0 0`, color `muted`, `14px`/`500`; hover
  color `text`; selected color `text`, `600`, with a `2px` accent bottom
  indicator (border/box-shadow or Streamlit native indicator) — no pill
  tabs. Panel padding-top `16px`. Reference animated sliding indicator
  (measured by JS CSS vars) is **verworfen** for Streamlit.
- **Segmented control** (2–5 exclusive options; replaces `st.pills`):
  container `inline-flex`, background `surface-2`, border `1px` `border`,
  radius `4px`, padding `2px`, gap `2px`; item `min-height: 32px`,
  padding `4px 12px`, radius `3px`, `14px`/`500`, color `muted`; hover
  color `text`; selected (`aria-pressed="true"` / `data-selected="true"`)
  background `accent-soft`, border `1px accent`, text `accent-text`,
  weight `600`; disabled `opacity: 0.45`. No sliding indicator
  (Brace UI indicator CSS vars require JS); static selected styling only.
  Use `st.segmented_control` for exclusive filters; never `st.pills`.

### 4.4 Cards, containers, page header, sidebar

- **Card / bordered container** (`st.container(border=True)`, current
  nested `stVerticalBlock > stLayoutWrapper > stVerticalBlock` rule):
  background `surface`, border `1px solid var(--shoya-border)`, radius
  `4px`, padding `16px`, no shadow. Do not nest bordered cards inside
  bordered cards; use `surface-2` inset panels or a divider instead.
- **Expander**: same surface/border/radius `4px`; summary padding
  `8px 12px`, radius `4px`, font `15px`/`600`; summary hover
  `surface-2`; details radius `4px`; open content spacing `12px 16px`.
- **Page header** (`.shoya-page-header`, 1:1 current): flex wrap,
  space-between, gap `16px`, padding `16px 24px`, margin-bottom `16px`,
  background `surface`, border `1px` `border`, radius `4px`; title
  `28px`/`600`/`1.2`/`-0.015em` `text`; subtitle `14px`/`1.45` `muted`;
  right badge `flex: 0 0 auto`. Page container padding top/bottom `32px`.
- **Sidebar** (1:1 current): background `surface`, border-right `1px`
  `border`; user content padding-top `16px`; heading `20px`/`600`/
  `-0.01em`, margin-bottom `16px`; nav link radius `4px`, margin
  `2px 0`, padding `8px 12px`, color `muted`, `14px`/`500`, transition
  120ms; hover bg `surface-2`, text `text`; active `aria-current="page"`
  bg `accent-soft`, text `accent-text`, weight `600`, inset `2px` left
  accent indicator. Sidebar status panel: margin-top `16px`, padding-top
  `12px`, border-top `1px` `border`, row gap `8px`; labels `12px`/`500`
  `muted`, meta `12px` `subtle` (do not place on `surface-3`).
- **Sticky headers** (only if added): `surface-header` backdrop with
  `backdrop-filter` optional; never on standard cards.

### 4.5 Badges, status, meta chips

- **Status badge** (`.shoya-badge`): inline-flex, padding `2px 8px`,
  border `1px solid`, radius `3px` (`radius-sm`), font `12px`/`600`/`1.5`,
  tracking `0.01em`, white-space nowrap, vertical-align middle. Color =
  semantic base text; background = semantic subtle fill (`~0.10–0.12`);
  border = semantic border (`0.28–0.32`). Reference badge border alpha
  `.42` is **anpassen** to semantic `.30`/token. Badge is always paired
  with an icon and label text (current `STATUS_ICONS`); never color only.
- **Status dot** (8px circle, `999px` radius, semantic base color) is the
  only circular badge-like element. It must have an adjacent text/tooltip
  label; never encode state by color alone.
- **Meta chips** (`.shoya-meta`, rendered by `meta_pills_html()`): 12px
  font, padding `2px 8px`, radius `3px`, bg `surface-2`, border `1px`
  `border`, label `muted`, value `text` weight `600`, gap `4px`. The
  legacy API names `pill()` / `meta_pills_html()` are retained for
  compatibility, but visually these are rectangular chips, **not pills**.
- No pill badges, no counters with `999px` radius, no filled solid
  status backgrounds.

### 4.6 Progress (and Meter)

- **Progress** (task completion; `st.progress`): track height `4–6px`
  (use `4px` where controllable), radius `4px`, background `surface-3`,
  overflow hidden; fill `accent`, transition `width 200ms ease-out`
  (reference 500ms is **anpassen** for Streamlit rerender responsiveness).
  Always pair the bar with a text label/value (e.g. `Done 3 / 10`,
  `shoya-meta-row`) for accessibility — mirrors Brace UI
  `Progress.Label` / `Progress.Value`. Use accent fill for generic task
  progress; encode success/warning in the adjacent status badge, not by
  recoloring the fill without a label. No custom indeterminate animation
  JS; rely on Streamlit native indeterminate state. Reduced motion:
  disable width transition.
- **Meter** (optional; scalar measurement such as storage or health
  ratio, distinct from task progress): track height `8px` (reference
  12px → **anpassen**), radius `4px`, background `surface-3`;
  indicator may use `ok` / `warn` / `bad` thresholds, always with numeric
  value text and accessible label. Only introduce when a view truly
  shows a measurement, not as a decorative progress variant.

### 4.7 Tables, lists, timeline

- **Tables / `st.dataframe` / `st.table`**: wrapper border `1px`
  `border`, radius `4px`, overflow hidden, background `surface`; header
  row background `surface-2`, color `label`, font `12px`/`600`, text
  align matching column; body `14px`/`1.5`; cell padding `8px 12px`;
  row separator `1px` `border` (hairlines only, no zebra stripes);
  row hover `surface-2`; no vertical gridlines; numeric columns
  right-aligned with tabular numerals (`--shoya-font-mono` or
  `font-variant-numeric: tabular-nums`). Wide tables scroll horizontally
  inside the wrapper; the page never scrolls sideways. Keep current
  `stDataFrame`/`stTable` radius/border rules, add the row/typography
  rules.
- **Lists / row items** (project/chapter lists, setting rows): row
  min-height `36px`, padding `8px 12px`, radius `4px`, gap `8px`;
  background transparent/surface; hover `surface-2`; selected
  `accent-soft` with inset `2px` left accent or `1px accent` border and
  `accent-text`; separators `1px` `border`; leading status dot/icon;
  title `14–15px` `text`, meta `13px` `muted`. Avoid cards-in-cards and
  avoid wrapping every row in a bordered container.
- **Timeline** (adopted from reference `.timeline`, adapted to 4px
  scale; for Monitor/Debug event feeds only): list-style none;
  border-left `2px solid var(--shoya-border)`; margin `16px 0 0 8px`;
  padding `8px 0 8px 24px`; flex column gap `12px`; item relative
  `14px`/`1.55`; node `10px` circle (`999px` allowed as timeline node)
  background `surface`, border `2px solid var(--shoya-border-strong)`;
  current/active node border `accent`. No animation required; honor
  reduced motion for any fade.

### 4.8 Empty states

Current `render_empty_state()` keeps `st.container(border=True)` and a
title + description, **anpassen** to explicit spacing: container
background `surface`, border `1px` `border`, radius `4px`, padding
`24px 16px`, text centered, max-width `52ch`; icon mark `24px`
`muted`; title `15px`/`600` `text`; description `.shoya-empty-desc`
margin-top `4px`, `13px`/`1.5` `muted`; at most one secondary or primary
action below with `12px` top margin. No illustrations, images, or new
dependencies. Empty state inside a table/list card uses the same
surface without a second nested border.

### 4.9 Markdown and reader surfaces

Adopt the reference `.md` card layout, adapt sizes/padding to Shoya's
15px body and 4px scale:

- Container `.shoya-md` / reader surface: color `text`; font `15px`
  (reference 16px **verwerfen**), line-height `1.65`; background
  `surface`; border `1px solid var(--shoya-border)`; radius `4px`;
  padding `16px 24px`; `overflow-wrap: anywhere`; reading measure
  `max-width: 72ch` when a standalone reader card; first child
  margin-top `0`, last child margin-bottom `0`.
- Headings (h1–h4): color `text`, weight `600`, letter-spacing
  `-0.015em`, line-height `1.3`, margin `1.25em 0 0.5em`; sizes h1
  `1.375rem` (22px), h2 `1.15rem` (18px), h3 `1rem` (16px), h4
  `0.9375rem` (15px). Do not reuse the 28px app page-title size inside
  reader Markdown.
- Paragraphs, `ul`, `ol`, `blockquote`: margin `0.75em 0`; lists
  padding-left `1.5rem`.
- Links: color `accent`, no underline by default, transition color
  `120ms ease`; hover underline with `text-underline-offset: 3px`
  (1:1 reference). Ensure contrast on `surface`/`surface-2`.
- Inline code: `font-family: var(--shoya-font-mono)`, font-size
  `0.875em`, background `surface-2`, border `1px` `border`, radius
  `2px` (`radius-xs`), padding `0.1em 0.35em`.
- Code blocks (`pre`, `st.code`): background `surface-2`, border `1px`
  `border`, radius `4px`, padding `12px 16px`, overflow-x auto;
  `pre code` border none, background transparent, padding 0. Keep
  current `stCode` rules and white-space safety.
- Blockquote: border-left `3px solid var(--shoya-border-strong)`,
  padding-left `12px` (snapped from reference 14px), color `label`
  (maps ref `--fg-secondary`).
- Log/dump surface (`pre.dump` equivalent): background `surface-2`,
  border `1px` `border`, radius `4px`, padding `16px`, mono `13px`/`1.6`,
  max-height `520px`, overflow auto, color `text`.
- Images: max-width 100%, height auto, radius `4px` (current `stImage`
  1:1). Tables inside Markdown follow §4.7 and scroll in their wrapper.
- Markdown rendered via `st.markdown(..., unsafe_allow_html=True)` only
  through `ui.py` helpers or views; every dynamic value is escaped with
  `_esc` / `html.escape` before embedding.

## 5. Brace UI-inspired patterns and interaction states

Brace UI supplies unstyled, accessible SolidJS primitives (Base UI
semantics). The following transfer as **patterns**, not code:

| Brace UI pattern | Shoya/Streamlit application | Verdict |
| --- | --- | --- |
| Accessible names: `Field.Label` / `Description` / `Error` bound to control | Streamlit labels + `help` + inline error text; label above control; helper text `13px muted`, error `danger-text`; never placeholder-only labels | 1:1 pattern |
| State exposed via `data-*` / ARIA, not style classes | Selectors use `[aria-selected]`, `[aria-pressed]`, `[data-selected]`, `[data-baseweb]`, `:has(input:checked)`, Streamlit `data-testid` | anpassen to Streamlit DOM |
| Focus management: `:focus-visible`, focus trapping/restore in dialogs/popovers | Ring on all controls per §3.6; modal/popover focus containment, Escape and focus restore stay Streamlit-native (`st.dialog`, `st.popover`); no custom JS trap | pattern 1:1, implementation native |
| Loading/disabled: `focusableWhenDisabled`, changing accessible label | Disabled buttons keep geometry and `opacity: 0.45`; label reflects action state (e.g. `Saving…`), no layout shift, no fake custom spinner | anpassen |
| Data-state overlay animation (`data-starting-style`, `data-ending-style`, `--transform-origin`) | Streamlit owns popup mounts and transitions; no custom mount-unmount JS. Only 120ms color transitions on controls; reduced-motion rule | **verwerfen** for custom CSS/JS; tokens only |
| Tabs/Segmented sliding indicator using `--active-tab-*` / `--segmented-control-indicator-*` | Requires JS measurement; use static selected styles (§4.3) | **verworfen** for Streamlit |
| Progress vs. Meter semantic split (task vs. measurement) | Keep `st.progress` for tasks; define meter tokens only for genuine measurements, with labels/values | anpassen |
| Tooltip supplemental only; Popover for rich/infotip content | Use Streamlit `help=` for supplementary hints; critical info inline or in `st.popover`; icon-only triggers need accessible names | pattern 1:1 |
| Toast manager for transient confirmations, pause/dismiss/queue | Use native `st.toast` (already used in `widgets.py`/views); no custom toast layer; errors needing action use inline alerts | pattern 1:1, native |
| Portal/root isolation (`isolation: isolate`, `body position: relative`) | Streamlit manages stacking/portals; not applicable | **verwerfen** |

### 5.1 Interaction state matrix

| Component | Default | Hover | Active/pressed | Focus-visible | Selected/checked | Disabled |
| --- | --- | --- | --- | --- | --- | --- |
| Primary button | `accent` fill / `accent-fg` | `accent-hover` | `accent-hover` | 2px `focus` ring, offset 2px | n/a | opacity .45, `not-allowed` |
| Secondary button | `surface-2` / `border-strong` / `text` | `surface-3` / `accent` / `text` | same as hover | ring | n/a | opacity .45 |
| Ghost button | transparent / `accent-text` | `accent-soft` / `border` | `accent-soft` / `accent-border` | ring | n/a | opacity .45 |
| Danger button | `danger-bg` / `danger-border` / `danger-text` | `danger-hover` / `danger` / `danger-text` | same as hover | ring | n/a | opacity .45 |
| Input/select/textarea | `surface-2` / `border` / `text` | border `border-strong` | focus border `accent` | ring + border `accent` | selected option `accent-soft` | opacity .45 |
| Tabs | `muted` text | `text` | `text` | ring (inset -2px if clipped) | `text` 600 + 2px accent indicator | opacity .45 |
| Segmented item | `muted` text | `text` | `text` | ring | `accent-soft` / `accent` border / `accent-text` 600 | opacity .45 |
| Checkbox/radio/toggle | `text` label | `accent` accent border | — | ring | `accent` control + `accent-text` label | opacity .45 |
| Card/list row | `surface` / `border` | row `surface-2` | row as hover | ring on interactive element | `accent-soft` + accent inset/border | opacity .45 |
| Status badge | base text / subtle fill / border | n/a (non-interactive) | n/a | n/a | n/a | n/a (use `neutral`) |

Motion: only color/background/border/opacity transitions at `120ms ease`
on interactive controls; progress width `200ms ease-out`. Respect
`@media (prefers-reduced-motion: reduce)` by disabling non-essential
transitions (reference rule adopted in principle). Reference `page-in`
keyframes (`main > div` 260ms translateY) are **verworfen** for Streamlit
because reruns remount fragments and would cause distracting flicker.

## 6. Streamlit implementation rules

### 6.1 File ownership and change boundary

- **`web_ui/.streamlit/config.toml`** owns Streamlit-native theme chrome
  only (sidebar colors, widget border/radius, base font size, primary
  color, toolbar mode). No custom CSS/JS in config.
- **`web_ui/components/theme.py`** owns the raw token tables (`COLORS`,
  `LIGHT_COLORS` future spec, `STATUS_TONES`/`STATUS_COLORS`, radii,
  spacing, type scale, shadows); it is listed in `sha` `WEB_FILES`.
- **`web_ui/components/ui.py`** owns `_root_vars()` (emits Dark tokens),
  `_GLOBAL_RULES`, `GLOBAL_CSS`, `inject_global_css()`, scoped button
  variant CSS and pure HTML helpers, and re-exports the `theme.py`
  tables so existing imports keep working. Views must not define
  tokens, hex colors, `<style>` blocks or duplicate component CSS;
  they call helpers (`render_page_header`, `render_empty_state`,
  `render_status_badge`, `render_meta_pills`, `apply_button_variant`,
  `sidebar_status_html`).
- Views may be touched only to remove hard-coded inline styling or to
  connect the shared primitives/classes; no layout or IA changes.

### 6.2 `config.toml` target specification (not applied in this phase)

Active Dark profile (keeps current structure; only `primaryColor` changes
to the accessible Dark accent):

| Key | Current | Target spec | Verdict |
| --- | --- | --- | --- |
| `[client] toolbarMode` | `"minimal"` | `"minimal"` | 1:1 |
| `[theme] base` | `"dark"` | `"dark"` | 1:1 (Dark active) |
| `[theme] primaryColor` | `"#3B82F6"` | `"#60A5FA"` | **anpassen** (matches `--shoya-accent`) |
| `[theme] backgroundColor` | `"#111418"` | `"#111418"` | 1:1 (`bg`) |
| `[theme] secondaryBackgroundColor` | `"#1D242D"` | `"#1D242D"` | 1:1 (`surface-2`) |
| `[theme] textColor` | `"#E6EDF3"` | `"#E6EDF3"` | 1:1 (`text`) |
| `[theme] borderColor` | `"#2A323D"` | `"#2A323D"` | 1:1 (`border`) |
| `[theme] baseRadius` | `"4px"` | `"4px"` | 1:1 (`RADIUS`) |
| `[theme] buttonRadius` | `"4px"` | `"4px"` | 1:1 (`RADIUS`) |
| `[theme] baseFontSize` | `15` | `15` | 1:1 (`body`) |
| `[theme] showWidgetBorder` | `true` | `true` | 1:1 (hairline inputs) |
| `[theme] showSidebarBorder` | `true` | `true` | 1:1 |
| `[theme.sidebar] backgroundColor` | `"#171C23"` | `"#171C23"` | 1:1 (`surface`) |
| `[theme.sidebar] secondaryBackgroundColor` | `"#1D242D"` | `"#1D242D"` | 1:1 (`surface-2`) |
| `[theme.sidebar] borderColor` | `"#2A323D"` | `"#2A323D"` | 1:1 (`border`) |

Future Light profile (declared for token parity; not active, requires a
Streamlit-supported theme switch or separate config profile):

| Key | Light spec |
| --- | --- |
| `[theme] base` | `"light"` |
| `[theme] primaryColor` | `"#1D4ED8"` |
| `[theme] backgroundColor` | `"#F5F6F8"` |
| `[theme] secondaryBackgroundColor` | `"#EEF1F5"` |
| `[theme] textColor` | `"#111418"` |
| `[theme] borderColor` | `"#D8DEE6"` |
| `[theme] baseRadius` / `buttonRadius` | `"4px"` |
| `[theme] baseFontSize` | `15` |
| `[theme.sidebar] backgroundColor` | `"#FFFFFF"` |
| `[theme.sidebar] secondaryBackgroundColor` | `"#EEF1F5"` |
| `[theme.sidebar] borderColor` | `"#D8DEE6"` |

### 6.3 Central CSS injection contract

- `ui.py` token tables (`COLORS`, `RADIUS`, `RADIUS_SM`, `SPACING`,
  `TYPE_SCALE`, semantic status maps, shadows) feed `_root_vars()`;
  `_root_vars()` emits every `--shoya-*` variable in `:root`.
- `GLOBAL_CSS = :root { vars } + _GLOBAL_RULES`; `inject_global_css()`
  is called once in `web_ui/app.py` after `st.set_page_config`, wrapped
  in `<style data-shoya="global">`. The CSS containing the style tag is
  hidden via `[data-testid="stElementContainer"]:has(style[data-shoya])`.
- Scoped variants (`button_variant_css` / `apply_button_variant`) emit
  `<style data-shoya="button-variant">` scoped by `_key_class(key)`
  (`st-key-<sanitized-key>`); never generate per-view global style blocks.
- Pure `*_html` helpers stay free of Streamlit side effects so they can
  be unit-imported and tested; escape dynamic HTML with `_esc`.
- No token values duplicated in CSS literals: replace remaining raw
  values in current `GLOBAL_CSS` during the implementation phase:
  `#FFFFFF` secondary-hover color, `#FEE2E2` danger-hover color,
  `rgba(59, 130, 246, 0.35)` multiselect tag border, hardcoded `15px`/`14px`
  sizes where tokens exist, and weight `650` → `600`.

### 6.4 Streamlit selector policy

- Prefer stable hooks: `data-testid` (`stAppViewContainer`,
  `stMainBlockContainer`, `stSidebar`, `stSidebarNavLink`, `stButton`,
  `stDownloadButton`, `stFormSubmitButton`, `stBaseButton-primary|secondary|tertiary`,
  `stExpander`, `stTextInputRootElement`, `stButtonGroup`,
  `stSegmentedControl`, `stTab`, `stTabPanel`, `stProgressBarTrack`,
  `stAlert`, `stPopoverBody`, `stCode`, `stDataFrame`, `stTable`,
  `stImage`), `data-baseweb` (`input`, `textarea`, `select`, `popover`,
  `tag`), ARIA states and `.st-key-*` scopes.
- Never target Emotion/hash classes (`.st-emotion-cache-*`, `.css-*`),
  global tag selectors except inside scoped reader Markdown, or brittle
  `:nth-child` structures that break on Streamlit updates.
- `!important` is allowed only where Streamlit's specificity requires it,
  and only inside `ui.py` `_GLOBAL_RULES` / `button_variant_css`; keep
  existing declarations minimal. All Streamlit DOM overrides must be
  re-verified after a Streamlit upgrade.
- Existing selectors in `_GLOBAL_RULES` (sidebar nav, buttons, cards,
  expanders, inputs/selects/textareas, segmented control, tabs, progress,
  radios/checkbox/toggle, alerts, popovers, code, dataframe/table, image,
  shared HTML classes) are the baseline; extend rather than rewrite them
  in the implementation phase.

### 6.5 Streamlit widget mapping

| Need | Use | Avoid |
| --- | --- | --- |
| Page/section layout | `st.columns` gaps on 4px scale, `st.container(border=True)` for cards, `st.expander` for secondary detail | Nested bordered cards, custom JS grid |
| Local section switching | `st.tabs` (underline/indicator, §4.3) | Pill tabs, vertical custom nav |
| Exclusive 2–5 option filter | `st.segmented_control` styled via `stButtonGroup` | `st.pills` (pill shape violates radius rule) |
| Destructive/primary/secondary/ghost buttons | `st.button` + `type` + `apply_button_variant(key, variant)`; ghost uses legacy `tertiary` | Inline styles in views, new button CSS per view |
| Transient confirmations | `st.toast` with icon | Custom toast/banner layer |
| Rich help/overlay content | `st.popover`; critical alerts inline (`stAlert`/banner) | Hover-only tooltips, custom focus traps |
| Task progress | `st.progress` + label/value text | Recolored semantic progress without label |
| Tables | `st.dataframe` / `st.table` with wrapper rules | Zebra stripes, vertical gridlines |
| Status | `status_badge_html` / `render_status_badge` + `STATUS_ICONS` | Raw colored text, color-only dots |
| Empty regions | `render_empty_state()` | Blank panels, decorative illustrations |
| Reader/Markdown | `st.markdown` in reader regions + `.shoya-md` container classes | Custom editor/Markdown JS |

### 6.6 Layout and accessibility rules

- Use only the 4px spacing scale; page horizontal padding from Streamlit
  layout; reader cards max `72ch`; tables/pre overflow contained.
- Minimum interactive target `36px` (buttons/inputs/rows); icon-only
  buttons 36×36px with `aria-label`; no text below `12px`.
- Labels bound to controls; `help` text `13px muted`; errors inline with
  `danger-text`; loading/disabled state keeps layout stable.
- Status uses icon + text; never rely on color alone. Verify contrast on
  `bg`, `surface`, `surface-2` when adding/changing colors.
- `prefers-reduced-motion` disables non-essential transitions; no page
  entry animations on Streamlit reruns.

## 7. Comparison with current Shoya foundation (verdicts)

| Area / current foundation | Reference / Brace proposal | Verdict | Concrete resolution |
| --- | --- | --- | --- |
| Dark surfaces `bg #111418`, `surface #171C23`, `surface-2 #1D242D`, `surface-3 #242C37`, borders `#2A323D/#3A4554` | Reference dark near-black `#0B0C0E`… and neutral borders | **1:1 übernehmen** (Shoya values) | Keep Shoya dark slate identity; map reference layer semantics to `surface-2/3`; reference dark hexes **verwerfen** |
| Light surfaces | Reference `#F6F6F3/#FFFFFF/#EFEFE9/#E7E7E0`, borders `#E1E1DA/#C6C6BC` | **anpassen** | Declare Light `#F5F6F8/#FFFFFF/#EEF1F5/#E4E9EF`, borders `#D8DEE6/#B6C0CC` for cool-slate consistency with Shoya; future spec only |
| Ink `text #E6EDF3`, `label #C9D2DC`, `muted #9AA6B2`, `subtle #78838F` | Reference `fg/fg-secondary/muted` | **anpassen** | Keep 3 dark values 1:1; raise dark `subtle` to `#818C99` for AA on `surface-2`; add Light ink |
| Accent dark `#3B82F6`, hover `#2563EB`, `accent-text #BFDBFE`, `accent-soft rgba(59,130,246,.14)`, `focus #60A5FA` | Reference dark `#60A5FA/#93C5FD/#090B0F`, soft `.12` | **anpassen** | `accent`/`accent-hover`/`accent-soft` move to reference-compatible blues with `accent-fg #090B0F` (7.75:1); `accent-text` and `focus #60A5FA` stay 1:1; add `accent-border`; `#3B82F6` and `#2563EB` **verwerfen** as dark primary/hover fills |
| Light accent | Reference `#1D4ED8/#1E40AF/#FFF` | **1:1 übernehmen** | Emit `#1D4ED8`, `#1E40AF`, `accent-fg #FFFFFF`, `accent-text #1E3A8A` for Light |
| Semantic status (`STATUS_COLORS`: Done/Healthy `#22C55E`, NeedsReview `#F59E0B`, Running `#60A5FA`, Pending `#93C5FD`, Skipped/Idle `#94A3B8`) | Reference ok/warn/bad triads | **anpassen** | Adopt triads 1:1; map Done/Healthy→ok (`#4ADE80`/`#15803D`), NeedsReview→warn (`#FBBF24`/`#B45309`), Running→info, Pending/Skipped/Idle→neutral (`#94A3B8`/`#64748B`) |
| Danger tokens `#F87171/#FCA5A5`, bg `.12`, border `.45`, hover `.22` | Reference bad base + `.10/.28` | **anpassen** (Dark 1:1) | Keep existing Dark values (border `.45` stays stronger for buttons); add Light `#B91C1C/#991B1B`, bg `.10`, border `.40`, hover `.16`; semantic `bad-border` remains `.30`/`.28` |
| Typography: no explicit stacks; `TYPE_SCALE` 28/18/15/13; h1/h2 weight 650; h3 600; body 15/1.55; meta 13/1.45 | Reference Inter/JetBrains, body 16/1.65, headings 600, `.md` h1 22/h2 18.4/h3 16 | **anpassen** | Keep Shoya 15px app body and 28/18/15/13 scale 1:1; normalize heading weight 650→600; adopt reference stacks fallback-only; add `control 14px`/`small 12px`; reader uses 15/1.65 and 22/18/16/15 headings; reference 16px body **verworfen** |
| Spacing `SPACING` 4/8/12/16/24/32 | Reference ad-hoc 4/8/12/14/16/18/22/24/32 | **1:1 übernehmen** scale | Keep existing keys; snap reference 14→12/16, 18→16, 22→24; micro 2px only for hairline offsets |
| Radii `RADIUS 4px`, `RADIUS_SM 3px`, config 4px | Reference 2/4/5px; `999px` timeline dot | **anpassen** | Keep 3/4px; add `radius-xs 2px`; `5px` **verwerfen**; `999px` allowed only status dots/timeline nodes |
| Borders/config `showWidgetBorder=true`, `showSidebarBorder=true`, `borderColor #2A323D` | Reference 1px hairlines, border-strong | **1:1 übernehmen** | Keep Shoya border values and config flags; strong border for hover/popover/inputs |
| Elevation: flat, no shadow tokens; popover `surface-3` + `border-strong` | Reference `shadow-sm`, `shadow-pop`, `backdrop` | **anpassen** | Adopt shadow tokens tinted to Shoya ink; buttons/cards stay flat 1:1; popovers/dialogs/toasts add `shadow-pop` |
| Focus: `2px solid var(--shoya-focus)`, offset 2px, buttons/links/input/textarea/tab only | Reference global `:focus-visible` 2px accent offset 2px | **anpassen** (cover all) | Adopt global focus rule; extend to selects, checkboxes, radios, toggles, segmented items, expander summaries, nav links, menu options; keep dedicated token = accent |
| Sidebar: `surface #171C23`, right border, radius 4 nav, padding 8/12, hover `surface-2`, active `accent-soft` + inset 2px accent, status panel border-top | Brace nav/focus semantics; reference surface/header | **1:1 übernehmen** | Keep current sidebar CSS; only token substitutions (new accent values) apply automatically; sidebar title 20px/600 1:1 |
| Buttons: primary/secondary/tertiary/danger via `button_variant_css`; 36px, 14px/600, radius 4; hardcoded `#FFFFFF`/`#FEE2E2` in hover | Brace Button loading/disabled; reference focus/hover | **anpassen** | Keep geometry and four visual recipes; map `tertiary` → ghost; replace hardcoded hover colors with tokens; primary text `accent-fg`; no scale/pill |
| Inputs/selects/textarea wrappers radius 4, tags radius 3, hardcoded tag border `rgba(59,130,246,.35)`; labels 13px/550; checkbox/radio 14px | Brace Field label/description/error; form control states | **anpassen** | Standardize labels 600, add hover/focus/invalid rules, tokenize tag border, popup `shadow-pop`; keep existing wrapper selectors |
| Tabs: radius 4 top, padding 8/12, 14px, muted→text, active 600 (no accent underline yet) | Brace/ref tabs with sliding indicator via JS vars | **anpassen** | Add 2px accent selected indicator and panel padding 16px; reject sliding JS indicator |
| Segmented control: `stButtonGroup` radius 4, selected `accent-soft`/`accent`/`accent-text` 600; 14px | Brace SegmentedControl (Solid) | **anpassen** | Keep current selected styling; container surface-2/border 4px, item radius 3px, 32px height; explicitly use `st.segmented_control`, reject `st.pills` |
| Cards/expanders: nested vertical block surface/border/radius 4; expander surface/border/radius 4, summary padding 8/12, hover `surface-2`; page header padding 16/24, title 28/650 | Reference flat bordered surfaces; Brace Collapsible pattern | **1:1 übernehmen** + weight adapt | Keep structure/spacing 1:1; title weight 650→600; add `shadow-pop` only to popovers |
| Badges/meta: `.shoya-badge` 12px/600, radius 3, border alpha `.42`, subtle bg `.12`; `.shoya-meta` 12px, radius 3, surface-2/border; legacy `pill()` API | Reference status tokens; no pill rule | **anpassen** | Use semantic triads and border `.30`/`.28`; keep geometry; no 999px; keep legacy API names but document/render as chips |
| Progress: track radius 4, bg `surface-3`, fill `accent` | Reference 4px progress + Brace Progress label/value | **anpassen** | Keep existing track/fill rules; set 4–6px height, 200ms width transition, require numeric label/value; Meter optional distinct 8px |
| Tables/code/images: stDataFrame/stTable wrapper border+border-radius 4, 14px; stCode/pre surface-2 border radius 4; image radius 4 | Reference `.md` pre/code, hairlines; `.num` | **anpassen** | Keep current wrappers; add header surface-2, row hover surface-2, hairline row separators, no zebra/vertical grid, tabular numerals, horizontal scroll |
| Markdown/reader: implicit Streamlit markdown styling; no `.md` card rules; `pre.dump` absent | Reference `.md` 16px/1.7, surface card border radius 5, padding 18/22; headings 600/-0.015em; inline code xs 2, pre sm 4; blockquote 3px strong | **anpassen** | Adopt card/typography structure; body 15px/1.65, padding 16/24, radius 4, headings 22/18/16/15, inline code 2px, pre radius 4, blockquote padding 12px; add `pre.dump` equivalent via existing code styles |
| Empty states: `st.container(border=True)` + bold title + `.shoya-empty-desc` muted 13px | No reference equivalent; Brace empty-state pattern | **anpassen** | Keep container/title/desc; set padding 24/16, centered, max 52ch, icon 24px muted, optional single action |
| Timeline: absent | Reference `.timeline` 2px left rule, 10px circle node, surface/border-strong, gap 14px | **anpassen** | Adopt for Monitor/Debug event lists; snap margins/padding/gap to 4px scale; 999px only for nodes |
| Links: default Streamlit/theme link | Reference accent, no underline, hover underline offset 3px, 120ms | **1:1 übernehmen** | Apply in `_GLOBAL_RULES`, verify contrast on both themes |
| `.num` tabular numerals | Reference tabular-nums + mono | **1:1 übernehmen** | Define `.num`-equivalent helper/mono stack for counts/IDs in tables/meta |
| Page entrance `@keyframes page-in` on `main > div` | Reference 260ms translateY fade, reduced-motion override | **verwerfen** | No page-enter animation in Streamlit (rerun fragment remounts); keep reduced-motion rule for remaining transitions |
| Brace UI root isolation, portal stacking, `body { position: relative }` | Brace/Solid quick-start CSS | **verwerfen** | Streamlit owns stacking/portals; do not add global body positioning hacks |
| `iframe.sandboxed` preview | Reference artifact renderer | **verwerfen** | No iframe/sandbox surfaces in Shoya web_ui; no iframe CSS added |
| Current config.toml 4px radii, 15px base font, toolbar minimal, sidebar colors | Reference no Streamlit config | **1:1 übernehmen** except primaryColor | Keep all settings; `primaryColor` target `#60A5FA` to match Dark accent; future Light profile declared in §6.2 |
| Brace UI SolidJS components/CSS/package | Brace docs quick-start/installation | **verwerfen** | No `brace-ui` dependency, no JSX/Solid, no npm packages, no copied component code; patterns only |

## 8. Anti-patterns

- **No pills.** No `border-radius: 999px`/`50%` on buttons, badges, meta
  chips, tags, tabs, inputs, selects or cards. Circles are allowed only
  for status dots and timeline nodes. Do not use `st.pills`; use
  `st.segmented_control` or radio/select widgets. The legacy `pill()`
  helper name renders a 3px rectangular chip and is not a visual pill.
- **No project-foreign benchmark styles.** No "Harness Benchmarks"
  naming, copy, component demos, warm-paper palette, arbitrary 14/18/22px
  spacing, 5px radius, or benchmark layout patterns; no pasted reference
  CSS wholesale. No third-party design-system CSS (including Brace UI);
  no gradients, glows, colored shadows, hero illustrations or emoji
  decoration.
- **No separate frontend or dependencies.** No JS/React/Solid/Vue, no
  custom static asset pipeline, no webfont CDN/download, no extra CSS
  files outside `ui.py`, no new packages in `requirements.txt` or Rust
  changes.
- **No token drift.** No raw hex/rgba outside token tables in `ui.py`;
  no inline color styles in views (badges are generated from token
  tables in `ui.py`); no token renames inconsistent with the existing
  `--shoya-*` contract; no duplicated config values outside
  `config.toml` + `ui.py` source of truth.
- **No brittle Streamlit CSS.** No Emotion/hash class selectors, no
  global `body`/`html` resets that break Streamlit layout, no
  `!important` outside `_GLOBAL_RULES`/scoped variants, no `:nth-child`
  structural hacks, no `outline: none` without a visible
  `:focus-visible` replacement.
- **No theme-breaking literals.** No hardcoded `#FFFFFF` text on light
  surfaces, no hardcoded light-only/dark-only hover colors. Always use
  `--shoya-*` tokens so Light works when activated later.
- **No dark-pattern status styling.** No color-only status, no recolored
  progress bars without labels, no nested bordered cards, no zebra tables
  or vertical gridlines, no heavy borders/shadows, no body text below
  13px (12px only for badges/meta).
- **No behavior emulation.** No fake JS focus traps, sliding tab
  indicators, portal isolation, page-in animations or custom toast
  systems; use native Streamlit widgets and CSS states only.
- **No partial theme activation.** Do not ship Light token overrides
  while `config.toml` `base = "dark"` unless a complete theme toggle is
  supported; do not force `prefers-color-scheme` mismatch with
  Streamlit's native widgets.

## 9. Verification checklist

For this documentation phase:

- [x] `ai-guide/styleguide/css-styleguide.md` exists and covers all
  required sections: reference tokens (Light/Dark), semantic status,
  typography, 4px spacing, radii 2/4/5→2/3/4, borders, elevation, focus,
  component conventions (buttons, inputs/selects/textareas,
  tabs/segmented, cards/containers, badges/status, progress,
  tables/lists, empty states, Markdown/reader), Brace UI patterns and
  interaction states, Streamlit rules, naming, anti-patterns, explicit
  current-foundation comparison with verdicts.
- [x] `ai-guide/styleguide/README.md` links both styleguides and keeps
  the Rust styleguide content/source attribution intact.
- [x] No production file changed (`web_ui/`, Rust, tests untouched); no
  commit/push/PR.

For the future implementation phase (before any CSS/config PR):

- [ ] Every token value in `config.toml` matches §3/§6.2; no
  `#3B82F6` primary fill remains after Dark accent migration.
- [ ] `ui.py` emits all existing plus new tokens (`accent-fg`,
  `accent-border`, `radius-xs`, font stacks, status triads, shadows,
  backdrop, `surface-header`) from Python tables.
- [ ] All interactive selectors have `:focus-visible` rings; no
  hardcoded hover hex values remain.
- [ ] Buttons (primary/secondary/ghost/danger), inputs/selects/textareas,
  tabs/segmented, cards, badges/chips, progress, tables/lists, empty
  states, Markdown/reader match §4.
- [ ] Contrast checked for text/status/accent tokens on `bg`, `surface`,
  `surface-2` in both themes.
- [ ] No `999px` except dots/nodes; no pills; no benchmark/Solid styles;
  no new deps/frontend; only allowed files changed.
- [ ] Streamlit DOM selectors re-checked against installed Streamlit
  version; read back changed files and verify docs/links.

## 10. Rollout decisions for the orchestrator

The specification is normative; these rollout points should be confirmed
before the code phase applies it:

1. **Dark accent migration** (`#3B82F6` → `#60A5FA`, primary button ink
   `#FFFFFF` → `#090B0F`, `config.toml` `primaryColor`): recommended for
   AA contrast and reference parity; affects all primary buttons/focus.
2. **Light theme activation**: Light tokens + config profile are ready
   as spec, but `config.toml` remains `base = "dark"`; enabling Light
   requires a separate product decision/theme switch.
3. **Status simplification**: `Pending` maps to `neutral` (instead of
   `#93C5FD` blue) to keep four semantic tones; confirm if queue vs idle
   needs a distinct blue tone instead.
