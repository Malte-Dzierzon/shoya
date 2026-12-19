# shoya Web UI — Style & Architecture Guide

How to extend the Solid frontend (`web/`) without breaking the design
system. This describes the IST state after Scheibe 1 (Streamlit parity);
the mapping lives in `../docs/webui-parity-checklist.md`.

## 1. Where things live

```
web/
  uno.config.ts          UnoCSS preset + fonts (no colors here)
  index.html             entry page (root div, theme init)
  src/
    main.tsx             bootstrap (renders <App/>)
    App.tsx              shell: header/nav, hash router, shelf control, theme toggle
    api.ts               typed REST client (DTO interfaces + `api` object) + SSE
    query.ts             createQuery/createStaticQuery helpers
    styles.css           design tokens (:root/.dark vars) + base layer
    components/          shared UI (see §4) — barrel export in index.ts
    views/               one file per route (see §3)
    *Model.ts            pure view-model logic, unit-tested (see §6)
  test/*.test.ts         node --test unit tests for the *Model modules
```

Backend serves the built `dist/` (embedded into the binary, `--dist`
overrides). API base is same-origin `/api/...`; there is no dev proxy.

## 2. Design tokens

### 2.1 Token source of truth: `src/styles.css`

All color/radius/elevation values are CSS custom properties defined
twice: `:root` (light) and `.dark` (dark). `uno.config.ts` only adds
`presetWind4`, the variant-group transformer, and font stacks
(Inter sans, JetBrains Mono mono).

Token groups (consumed as arbitrary values, e.g. `bg-(--accent)`,
`border-(--border)`, `rounded-(--radius-md)`, `shadow-(--shadow-sm)`):

| Group | Tokens | Use |
|---|---|---|
| Surfaces | `--bg`, `--surface`, `--surface-subtle`, `--surface-hover`, `--surface-header` | page, cards, nested panels, sticky header (translucent) |
| Ink | `--fg`, `--fg-secondary`, `--muted` | primary / secondary / tertiary text |
| Borders | `--border`, `--border-strong` | hairlines, control borders, dashed empty states |
| Accent | `--accent`, `--accent-hover`, `--accent-fg`, `--accent-subtle`, `--accent-border` | primary actions, focus rings, active nav/tab, links, highlights |
| Status triads | `--ok/--warn/--bad` + `-subtle` + `-border` each | success/warning/danger: text, tinted bg, tinted border — always as a triad |
| Radius | `--radius-xs` 2px, `--radius-sm` 4px, `--radius-md` 5px | crisp/architectural; never pill-round except badges/pills (`rounded-full`) |
| Elevation | `--shadow-sm`, `--shadow-pop`, `--backdrop` | cards, popovers/modals, dialog backdrop |

Dark mode: `.dark` class on `<html>` (toggled in `App.tsx`, persisted
to `localStorage["shoya-theme"]`). No `prefers-color-scheme` logic;
the stored choice wins, default light.

### 2.2 Rules

- **No hex/rgb literals in views or components.** Color only via
  `(--token)`. The sole exceptions live in `styles.css` itself
  (token definitions, the select chevron data-URI, scrollbar styling).
- Font sizes/spacing are Uno utilities from the preset scale plus
  arbitrary values where the design needs them (`text-[13.5px]`,
  `h-[68px]`, `max-w-[1560px]`). Arbitrary *layout* values are fine;
  arbitrary *color* values are not.
- Numbers that align in columns get class `num` (tabular-nums +
  mono tracking in `styles.css`).
- Focus-visible rings: `focus-visible:outline-2 focus-visible:outline-(--accent)`
  (buttons/controls own this; don't reinvent per view).
- Motion: 120ms color transitions on interactive elements; the page
  enter animation (`page-in`, respects `prefers-reduced-motion`) is
  global in `styles.css`. No other keyframe animations.

## 3. Shell & routing

- `App.tsx` owns: sticky header (brand, primary nav, shelf control,
  theme toggle), hash router, and the `<main>` content column
  (`max-w-[1560px]`, `px-5 sm:px-8`, `py-10`).
- Routes are hash-based (`#/overview`, `#/project?id=…`,
  `#/monitor?id=…`, `#/lexicon`, `#/qa?project=&vol=&ch=`,
  `#/settings`). `parseHash` in `App.tsx` is the single parser;
  query params become view props (`initialId`, QA `initial`).
  Unknown hashes fall back to Overview.
- Nav order mirrors the Streamlit sidebar: Overview, Project,
  Monitor, Lexicon, QA & Reader, Settings. Active link = accent
  underline bar + `--fg` text (`aria-current="page"`).
- Shelf control (header): shows the active shelf path
  (`GET /api/shelf`), popover to change it (`PUT /api/shelf` →
  full reload so every view rescans), live-run count from the DTO.
- Views mount/unmount on route change (Solid `<Show>`); state is
  view-local signals — nothing global except the `api` client.

## 4. Components (`src/components/`)

Import from the barrel: `import { Button, Badge } from "../components"`.
Never import deep paths from views.

| Component | File | When |
|---|---|---|
| `Button`, `LinkButton`, `buttonClasses` | `Button.tsx` | all clickable actions; variants `primary/secondary/ghost/danger`, sizes `sm/md`. Anchors that look like buttons use `LinkButton` |
| `Badge`, `StatusBadge` | `Badge.tsx` | pills/labels. `StatusBadge` maps status slugs to variant+dot (+labels like `needs_review`→"Needs review", pulse for running-active states) |
| `TextInput`, `TextArea`, `SelectInput`, `CellInput`, `CheckLine`, `Field` | `FormControls.tsx` | token-styled controls; `Field` = label+hint wrapper; `CellInput` = dense h-8 variant for grids; `SelectInput` has the CSS chevron (`.select-input` in styles.css) |
| `Tabs`, `SegmentedControl` | `Tabs.tsx` | underline tab bar (arrow-key roving) / compact radio pills (filters, modes) |
| `Modal` | `Dialog.tsx` | native `<dialog>`: focus trap/Esc/backdrop from the platform; `wide` for editors |
| `PopoverPanel` | `Dialog.tsx` | `st.popover` equivalent: button trigger + panel, Esc/outside-close, `onOpen` for fresh data |
| `PageHeader`, `StatTile`, `EmptyState`, `Notice`, `ProgressBar`, `MetaPills` | `Layout.tsx` | view header; KPI tiles (tone via status triads); centered empty states; inline success/warn/error banners; progress tracks; label/value pill rows |
| Icons (`PlayIcon`, `PlusIcon`, …) | `Icons.tsx` | inline SVG set, stroke-based, sized via `size` prop. Add new glyphs here, never inline ad-hoc SVGs in views |

@subf/ui provides preset primitives used under the hood of the MVP
base (themed via tokens); our components above are the public surface.
Do not use @subf/ui components directly in views — wrap/generalize in
`src/components/` first.

## 5. View patterns

Every view follows the same skeleton:

1. `PageHeader` (title, subtitle, right-side actions: Refresh etc.).
2. Selection row (project/volume selects) when the view is scoped.
3. `Notice` area for action results (ok/bad), and a `Notice tone="bad"`
   with Retry for load errors.
4. Content cards: `rounded-(--radius-md) border border-(--border) bg-(--surface) shadow-(--shadow-sm) px-5 py-4`.
5. States in order: loading text → error notice → empty state
   (`EmptyState`) → content. Never blank-screen a pending fetch.
6. Tables: hairline rows, `bg-(--surface-subtle)` header row, mono
   `num` cells for numbers, right-aligned numeric/action columns.

Per-view specifics:

- **Overview**: card per project (cover 2:3, meta pills, progress,
  action dock), Import `PopoverPanel`, bio `Modal`, export
  `PopoverPanel` with download probe, live expander polling 6s while running.
- **Project**: header card (status precedence Running > NeedsReview >
  Done > Idle), volume select + StatTile strip, chapter table with
  50/page pagination + search/filter.
- **Monitor**: status hero (poll 2s only while running), current/
  pipeline/preview cards, log panel with filter + blob download,
  diagnostics `<details>`, then the SSE telemetry section.
- **Settings**: `Tabs` (Agents / Providers & Keys / Pipeline / General).
  Draft signals copied from the DTO on load; saves are explicit
  buttons; keys show status only (never values).
- **Lexicon**: segmented section (Glossary/Characters/Style) × mode
  (Grid/Raw). Grids keep the full row list in state; filters only
  narrow the display. Save sends the full list + `deleted_keys`
  (server merge). Sticky save bar with synced/stale badge.
- **QA**: filter segmented + markers toggle, Prev/Picker/Next,
  numbered Raw/Translated columns with `title`-tooltip highlights,
  diagnoses card, edit textarea + Save/Approve.

## 6. Data layer

- `api.ts` exports DTO interfaces (mirror of `src/web/` serde DTOs)
  and the `api` object: one method per endpoint, `req<T>` helper
  throws `ApiError(status, message)` (message from the JSON `error`
  field). Binary downloads (covers/exports) are plain URLs, not fetches.
- `query.ts`: `createQuery(source, fetcher)` for keyed data
  (project/volume-dependent), `createStaticQuery(fetcher)` for
  load-once data. Both return `[accessor, {refetch, loading, error}]`;
  stale responses are ignored by run counter. Refetch after mutations.
- Pure logic goes in `*Model.ts` next to the views
  (`overviewModel`, `projectModel`, `monitorModel`, `settingsModel`,
  `lexiconModel`, `qaModel`): no Solid, no DOM — testable with
  `node --test` (see `web/test/`). If a derivation is view-only
  one-off rendering glue, keep it in the view; if it encodes rules
  mirrored from Streamlit/Rust behavior, it belongs in a model + test.
- SSE: `subscribeMonitor` in `api.ts` (EventSource on `/api/monitor`),
  consumed only by Monitor's telemetry section. Polling is manual
  `setInterval` in effects, gated on `run.running`.
- Writes: always expect 409 (run-lock guard) — surface `ApiError`
  message verbatim in a `Notice`. Never optimistic-update; refetch.

## 7. Library & CSS rules

- No inline `style=` attributes except dynamic widths that cannot be
  expressed as classes (progress bar width). Element sizing via
  utilities/constants.
- No view-local `<style>`; shared CSS goes to `styles.css` (tokens,
  `.num`, `.select-input`, dialog backdrop, resets).
- Uno variant groups (`hover:…` etc.) via `transformerVariantGroup`
  are available; arbitrary values `bg-(--x)` are the token syntax.
- Solid 2 notes: no `createResource`/`onMount`; use `createQuery`
  and two-arg `createEffect(source, fn)` (see `query.ts`, views).
  `aria-invalid` must be the string `"true"` or `undefined`.

## 8. Adding a view (checklist)

1. Add the route to `parseHash` + `Route` union in `App.tsx`.
2. Add a `NavLink` (order: Streamlit sidebar order) — no disabled placeholders.
3. Create `src/views/<View>.tsx` following §5; export it.
4. Put derivations in `src/<view>Model.ts` + tests in `web/test/`.
5. Add DTOs/methods to `api.ts` if the endpoint is new (mirror `src/web/`).
6. Reuse `src/components/`; generalize before duplicating.
7. Gates: `npm run build && npm run typecheck && npm test` in `web/`.
8. Update `../docs/webui-parity-checklist.md` status in the same commit.

## 9. Changing a token

1. Edit the value in `styles.css` under both `:root` and `.dark`
   (radii/shadows that are theme-independent only under `:root`).
2. Never rename a token without updating every `(--token)` usage
   (search `web/src` for the name).
3. Visual-check light + dark (header toggle) — status triads must
   stay readable on `-subtle` backgrounds in both modes.
