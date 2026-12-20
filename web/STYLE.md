# shoya Web UI — Style & Architecture Guide

How to extend the Solid frontend (`web/`) without breaking the design
system. This describes the state after Scheibe 5 (Lexicon grids
replaced by entry lists — `EntryRow` blocks for Glossary/Characters;
QA glossary highlights one tick up via `--accent-subtle` in
styles.css; Scheibe-4 basis below: sticky QA reader titles docking
under the shell header, SelectInput caller-width wins over the
default `w-full`, title-first QA picker labels, Progress track on
`--surface-hover`). Functional mapping stays in
`../docs/webui-parity-checklist.md`.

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
    projectContextModel.ts global project-context derivations (§3)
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
| Accent | `--accent`, `--accent-hover`, `--accent-fg`, `--accent-subtle`, `--accent-border` | primary actions, focus rings, active nav/tab, links, highlights. `--accent-subtle` also backs the QA glossary-term highlights (Scheibe 5: +1 tick — light 0.08→0.13, dark 0.12→0.18; tune highlight strength here, never in the view) |
| Status triads | `--ok/--warn/--bad` + `-subtle` + `-border` each | success/warning/danger: text, tinted bg, tinted border — always as a triad |
| Radius | `--radius-xs` 3px, `--radius-sm` 5px, `--radius-md` 8px, `--radius-lg` 12px | lightly rounded, never pill-like (Scheibe 2): badges/meta pills/progress tracks use `--radius-sm`; the only true circle is the status dot |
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
  `#/monitor?id=…`, `#/lexicon?id=…`, `#/qa?project=&vol=&ch=`,
  `#/settings`). `parseHash` in `App.tsx` is the single parser;
  query params become view props (global `projectId`, QA `initial`).
  Unknown hashes fall back to Overview.
- **Project context (global, Scheibe 2; slim one line since Scheibe 3):**
  `App.tsx` renders ONE `ProjectContextBar` above every
  project-scoped view (all but Settings): small cover
  (`ProjectAvatar`), title + quiet meta (`id · Auto→de · 1 volume`)
  inline on ONE line, and one switcher select at the right whose
  options carry the title only — the name appears exactly once.
  The context id is remembered in `localStorage["shoya-project"]`,
  re-keyed by any route `?id=`/`?project=` param, and passed down as
  the controlled `projectId` prop — views no longer own project
  selects (QA previously had none at all). Switching re-keys the
  current route via `hashForContext` in `projectContextModel.ts`
  (`?id=` for Project/Monitor/Lexicon, `?project=` for QA with the
  chapter deep-link dropped). QA scopes its chapter pool with
  `qaProjectChapters`. On Overview the bar only sets the context; the
  card list stays shelf-wide.
- Nav order mirrors the Streamlit sidebar: Overview, Project,
  Monitor, Lexicon, QA & Reader, Settings. Active link = accent
  underline bar + `--fg` text (`aria-current="page"`).
- Shelf control (header): shows the active shelf path
  (`GET /api/shelf`), popover to change it (`PUT /api/shelf` →
  full reload so every view rescans), live-run count from the DTO.
- Views mount/unmount on route change (Solid `<Show>`); state is
  view-local signals plus the one global project context above.

## 4. Components (`src/components/`)

Import from the barrel: `import { Button, Badge } from "../components"`.
Never import deep paths from views.

| Component | File | When |
|---|---|---|
| `Button`, `LinkButton`, `buttonClasses` | `Button.tsx` | all clickable actions; variants `primary/secondary/ghost/danger`, sizes `sm/md`. Anchors that look like buttons use `LinkButton` |
| `Badge`, `StatusBadge` | `Badge.tsx` | pills/labels. `StatusBadge` maps status slugs to variant+dot (+labels like `needs_review`→"Needs review", pulse for running-active states) |
| `TextInput`, `TextArea`, `SelectInput`, `CellInput`, `CellTextArea`, `CheckLine`, `Field` | `FormControls.tsx` | token-styled controls; `Field` = label+hint wrapper; `CellInput` = dense h-8 variant (entry meta rows); `CellTextArea` = multi-line entry Notes field (rows from content, resizable); `SelectInput` has the CSS chevron (`.select-input` in styles.css) and a caller width utility (`w-[170px]` etc.) replaces its default `w-full` (both classes resolved by stylesheet order — Scheibe 4) |
| `EntryBlock`, `EntryPairHead`, `EntryHeadInput`, `EntryMetaField` | `EntryRow.tsx` | editable reference-list entries (Lexicon Glossary/Characters, Scheibe 5): hairline-separated block with a prominent Source → Target head pair (`EntryHeadInput`, h-10/15px medium, muted arrow between), a quiet label→control meta row (`EntryMetaField`), full-width Notes below, and a dezent delete button at the block edge. No table cells, no expand/collapse — the block itself is the editor; the head pair wraps instead of overflowing at narrow widths |
| `Tabs`, `SegmentedControl` | `Tabs.tsx` | underline tab bar (arrow-key roving) / compact radio pills (filters, modes) |
| `Modal` | `Dialog.tsx` | native `<dialog>`: focus trap/Esc/backdrop from the platform; `wide` for editors |
| `PopoverPanel` | `Dialog.tsx` | `st.popover` equivalent: button trigger + panel, Esc/outside-close, `onOpen` for fresh data |
| `PageHeader`, `StatTile`, `EmptyState`, `Notice`, `ProgressBar`, `MetaPills` | `Layout.tsx` | view header; KPI tiles (**neutral by default** — a tone accents only value+dot, never fills the tile; pass a tone only when attention is due, e.g. count > 0, never for a plain zero); centered empty states; inline success/warn/error banners; progress tracks (delegates to `Progress`); label/value rows |
| `Progress` | `Progress.tsx` | `@subf/ui/progress` wrapper: lib owns role/aria + indicator width; `fraction=null` = indeterminate; optional triad `tone`; track sits on `--surface-hover` so the unfilled remainder stays visible on `--surface` cards (Scheibe 4) |
| `ProjectAvatar` | `ProjectAvatar.tsx` | `@subf/ui/avatar` wrapper for project covers (image + quiet fallback tile); portrait thumbs via caller size classes |
| `FlowSteps` | `FlowSteps.tsx` | `@subf/ui/stepper` wrapper, read-only (disabled, navigation off): horizontal station chain with explicit per-step state incl. honest `unknown` |
| `Disclosure` | `Collapsible.tsx` | `@subf/ui/collapsible` wrapper (reference-app pattern): animated panel via `.shoya-collapsible-panel`, rotating chevron; replaces native `<details>` where a designed expander is wanted |
| Icons (`PlayIcon`, `PlusIcon`, …) | `Icons.tsx` | inline SVG set, stroke-based, sized via `size` prop. Add new glyphs here, never inline ad-hoc SVGs in views |
| `MaterialIcon` | `MaterialIcons.tsx` | Google Material Symbols as inline SVG (filled, `currentColor`). **Sparingly, for section headers/status emphasis only** (Monitor flow stations, Settings pipeline groups, QA diagnoses) — never in top bar/nav, never emojis. Everyday controls keep the stroke set above |

@subf/ui provides preset primitives used under the hood of the MVP
base (themed via tokens); our components above are the public surface.
Do not use @subf/ui components directly in views — wrap/generalize in
`src/components/` first. Library inventory (checked against the
reference app's usage + the 0.5.1 export map): **used via wrappers** —
button (Button), dialog (native `<dialog>` + PopoverPanel instead),
tabs/segmented (own Tabs/SegmentedControl on plain buttons — the
reference wraps `@subf/ui/tabs`/`segmented-control`; ours predates it
and works), progress, stepper, avatar, collapsible. **Checked, not
used:** `meter` (Progress covers the cases; a second bar primitive
adds nothing), `select`/`combobox` (native `SelectInput` + chevron is
sufficient and keeps form semantics; combobox search is a feature,
not a redesign), `tooltip` (native `title` on QA highlights suffices
today), `scroll-area` (native overflow), `separator` (token borders
in markup), accordion/tree/calendar/carousel/etc. (no matching
existing Streamlit/Scheibe-1 function — out of scope for a design
slice). Badge has no `@subf/ui` counterpart (custom in the reference
app too).

## 5. View patterns

Every view follows the same skeleton:

1. `PageHeader` (title, subtitle, right-side actions: Refresh etc.).
   The global project context bar (§3) sits above it in `App.tsx` —
   views never render their own project select.
2. Selection row (volume/scope selects) when the view is scoped.
3. `Notice` area for action results (ok/bad), and a `Notice tone="bad"`
   with Retry for load errors.
4. Content cards: `rounded-(--radius-lg) border border-(--border) bg-(--surface) shadow-(--shadow-sm) px-6 py-5`
   (smaller nested panels keep `--radius-md`/`px-5 py-4`).
5. States in order: loading text → error notice → empty state
   (`EmptyState`) → content. Never blank-screen a pending fetch.
6. Tables: hairline rows, `bg-(--surface-subtle)` header row, mono
   `num` cells for numbers, right-aligned numeric/action columns.

Per-view specifics:

- **Overview**: compact cards in a grid — one column, **two columns
  from ~1200px viewport** (`min-[1200px]:grid-cols-2`); small 2:3
  cover (104px; missing cover = neutral dashed
  `surface-subtle` tile with icon + "no cover", never a filled
  placeholder), title + status, one quiet meta line, synopsis
  clamped to 2 lines, progress bar, a 3-up neutral `StatTile`
  strip (tone only as value/dot accent when the count is > 0), and
  ONE horizontal action dock under a hairline — no right-hand
  button column. Import `PopoverPanel`, bio `Modal`, export
  `PopoverPanel` with download probe, live expander polling 6s
  while running.
- **Project**: header card (status precedence Running > NeedsReview >
  Done > Idle; the shell context bar already names id/direction, so
  the card's meta row stays short), volume select + StatTile strip,
  chapter table with 50/page pagination + search/filter.
- **Monitor**: status hero (poll 2s only while running), then the
  **pipeline flow card**: `FlowSteps` is a **single nowrap row**
  (equal `flex-1 basis-0 min-w-[152px]` stations, visible
  connectors, horizontal scroll only below that width; the active
  station is filled/accented). Station states come from producer
  stage evidence only (`stages[]` PhaseStarted/Finished pairs in
  the SSE snapshot + the snapshot's own `presync_active` flag;
  `pipelineFlow` in `monitorModel.ts`): prepass←`prepass` (per-volume,
  orchestrator lane, before the volume's chapters),
  presync←`presync`, translation←`chunk`, review←`review`,
  commit←`chapter` (the chapter phase closes on completion — there
  is no commit kind).
  Absent kinds and "no producer snapshot yet" render neutral
  `unknown` — an idle shelf never shows DONE; done/active details
  carry `last_duration_ms`/`last_chapter`/`last_vol` when recorded.
  Per-step details are **distinct per station**. The
  configured-stages line is a small muted footer under a hairline
  (truncated, full text in `title`). The current-state card is
  badged **On disk** (latest translated chapter/file state from the
  monitor DTO — never the live run). Current-state bars are
  **labelled** (`Chunks 1/2 · 50%`, `Chapters 1/3 · 33%`) at equal
  heights. Logs render as **one continuous stream** in a single
  box: level chip inline left, muted stamp/source, message
  wrapped, hairline separators only — never a bordered box per
  line. With a live producer the stream is the snapshot's
  structured `recent_logs` (producer level drives chip + problems
  filter; stamp from `ts_ms`); the monitor-DTO text tail
  (debug.log + `[runner]` lines from `project_monitor.rs`) is the
  no-producer fallback lane and keeps the substring level guess. The
  active lane is captioned under the Logs heading (`logSourceLabel`)
  so the fallback never masquerades as producer-typed levels.
  Diagnostics as a `Disclosure` (paths + typed checkpoint view only —
  run state already lives in the hero, no pill row; a
  `whole_project` checkpoint is labelled as the in-flight segment
  it is), then the SSE telemetry **card** (status chips grouped in
  one subdued chip row — `presync active` is its own badge when
  the flag is set, idle reads the real flags; live = call cards
  with an indeterminate `Progress` — no invented totals — plus
  active-tool chips, a recent-finished-calls table with exact
  ok/error/duration/TTFT/tok-s/cost, per-agent+model call-stats
  aggregates, prompt cache as neutral `StatTile`s plus a hit-rate
  bar); the card form is the same in idle and live states.
- **Settings**: `Tabs` (Agents / Providers & Keys / Pipeline / General).
  Draft signals copied from the DTO on load; saves are explicit
  buttons; keys show status only (never values). Pipeline tab groups
  its fields under three visually led cards, each with ONE Material
  icon (`layers` Concurrency & chunking, `fact-check` Quality &
  orchestration, `timer` Timeouts & resilience) plus the unchanged
  range hints.
- **Lexicon**: segmented section (Glossary/Characters/Style) × mode
  (List/Raw). Glossary and Characters are **entry lists**, not grids
  (Scheibe 5; `EntryBlock`/`EntryPairHead`/`EntryMetaField` in
  `components/EntryRow.tsx`): one entry = one hairline-separated
  block — prominent Source → Target head pair, quiet meta row
  (Category/Policy/Protected for Glossary, Aliases/Register for
  Characters), full-width Notes textarea underneath (`CellTextArea`,
  rows from `entryNotesRows` — content-height **1–6** at ~72
  chars/line, resizable) and a dezent delete at the block edge. No
  expand/collapse, no virtualization (462 blocks render as-is, like
  the grid did). Glossary "Advanced fields" (Romaji/
  DoNotTranslate/Forbidden/FirstCh) joins the meta row when toggled
  on. Filters only narrow the display; save sends the full list +
  `deleted_keys` (server merge) — hidden entries are written back
  unchanged. Save bar is **static directly under the entries**
  (solid surface, status text + synced/unsaved badge + Save only —
  no scope/section chips): a sticky bottom bar in document flow
  always covers the viewport strip behind it, so it must never
  overlay entries. Style rules keep their own cards (textareas ≥4
  rows via `styleRuleRows`, Add-rule 5).
- **QA**: filter segmented + markers toggle, Prev/Picker/Next over
  the CONTEXT project's chapters only — the picker row always
  renders: with no visible chapter it shows the data-congruent
  empty text (`No flagged chapter` / `No chapters`) with Prev,
  Next and the select **disabled** (native `disabled` + dimmed),
  counter `0 / N`; with chapters the select value is the selected
  chapter's key (never blank) and its label is title-first
  (`Vol NN · ch NNN — Title…`, project id only as the no-title
  fallback — `chapterLabel` in qaModel; the picker is scoped to
  the context project, so a leading slug hid the title). Numbered
  Raw/Translated columns with `title`-tooltip highlights on
  `--accent-subtle` (Scheibe 5: one tick up in both modes — tune the
  token, not the view; no inner scroll cap — the page scrolls; sticky
  header clears via `scroll-padding-top`, and the RAW/TRANSLATED titles themselves
  dock under the shell header via `.qa-reader-title` in styles.css,
  Scheibe 4). Diagnoses: neutral card, warn only as accent
  (3px left edge + header icon/title), sized to content — no
  full-surface amber fill. StatTiles neutral (tone = accent only).
  **No editing in the reader** (Scheibe 2, owner decision): the edit
  textarea + Save are gone and the view never calls the translation
  PUT (the backend endpoint stays, unused by this UI); the only
  action is Approve & Clear Flag in the chapter header card.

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
  (`projectContextModel` for the global context: resolve/hash/pool
  rules; `monitorModel` additionally owns `pipelineFlow` +
  `logLineLevel`; `lexiconModel` owns `notesRows`/`styleRuleRows`).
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
