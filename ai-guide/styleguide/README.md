# shoya styleguides

Trimmed, checkable rules for the `shoya` repo. Single source of truth
remains [`AGENT.md`](../../AGENT.md) — on conflict, `AGENT.md` §2 wins.

| Guide | Scope | File |
| --- | --- | --- |
| Rust styleguide | `src/`, tests, prompts, async/persistence conventions | [`rust-styleguide.md`](rust-styleguide.md) |
| CSS / UI styleguide | `web/` Solid dashboard (see `web/STYLE.md`); `css-styleguide.md` below is the historical `web_ui/` reference | [`css-styleguide.md`](css-styleguide.md) |

## Rust styleguide

Source: [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html)
(repo: <https://github.com/google/styleguide>).

- [`rust-styleguide.md`](rust-styleguide.md) — the rules (naming, modules,
  format, errors, async, tests, clippy, comments, prompts).

### What was taken over from google/styleguide

- `cargo fmt` as law, no personal-style `#[rustfmt::skip]`.
- Naming: `snake_case` / `UpperCamelCase` / `SCREAMING_SNAKE_CASE`,
  `as_`/`to_`/`into_` self-conventions, `new()` / `try_new()` / `from_foo()`,
  no abbreviations.
- Imports: one module per `use`, no glob imports, types unqualified,
  locally-scoped trait imports.
- Errors: `Option` for obvious absence, `Result` for recoverable failure,
  panic only for bugs; `thiserror` for the crate error type.
- Ownership: `&str` over `&String`, `&[T]` over `&Vec<T>`, no `Rc`/`Arc`
  without justification, no `.clone()` as a borrow substitute.
- Small units named after their primary item; re-export facades hold no logic.
- Explicit types on `.parse()` / `.into()`; pattern matching over
  check-then-unwrap; `format!` / `write!` for concatenation.
- `///` on public items, `//!` on modules; comments explain *why*, never *what*.
- `#[must_use]` on pure or error-signalling functions where it catches bugs.

### What was dropped or overridden (AGENT.md wins)

- Google "prefer `expect` over `unwrap`" → **rejected**: no
  `.unwrap()` / `.expect()` in shoya prod code at all (AGENT.md §2.3).
- Chromium rules (small crates, flat `rust_library` layout, Buck imports,
  `chromium::import!`) → **not applicable**: shoya is one Cargo crate/one binary.
- "Don't use `async` / `.await` [chrome]" → **rejected**: shoya is async-first
  (tokio); instead: no `std::sync::Mutex` across `.await`.
- Fuchsia mutex, `ctor` ban, `catch_unwind` ban → no equivalent situation in-tree.
- `#[non_exhaustive]` on public APIs → **not applicable**: shoya ships a
  binary, not a cross-team library; internal enums stay exhaustive.
- Google test-framework section (gtest/fuchsia) → shoya uses built-in
  `#[test]` plus `tests_e2e.rs`.
- Added shoya-only rules with no Google equivalent: ≤700 pure LOC/file,
  atomic writes (`temp → flush → rename`), KV-cache prompt order
  (static first in `system`), no lore names / no secrets in `src/`,
  `shoya` / `~/.config/honya/` / `honya:data` compatibility names.

## CSS / UI styleguide (`web_ui/`)

> **Superseded:** `web_ui/` wurde in Item 86 entfernt. Aktueller Styleguide
> ist [`web/STYLE.md`](../../web/STYLE.md); das Folgende ist historische Referenz.

- [`css-styleguide.md`](css-styleguide.md) — authoritative CSS reference
  for future `web_ui/` Streamlit work: Light/Dark color tokens, semantic
  status, typography, 4px spacing, 2/3/4px radii, borders, elevation,
  focus, component conventions (buttons, inputs/selects/textareas,
  tabs/segmented, cards/containers, badges/status, progress,
  tables/lists, empty states, Markdown/reader), Brace UI-inspired
  patterns/interaction states, Streamlit implementation rules, naming,
  anti-patterns and an explicit current-foundation comparison.

### Sources and status

- **Reference CSS:** `/tmp/shoya-ref-styles.css` (Harness Benchmarks
  tokens/base layer, 312 lines) — mechanics reused or adapted; benchmark
  identity/branding rejected.
- **Brace UI docs:** `https://brace-ui.subf.dev/overview/quick-start.md`
  and linked handbook/component Markdown pages — pattern reference only;
  Brace UI is SolidJS and is **not** imported or added as a dependency.
- **Current Shoya foundation:** `web_ui/components/ui.py`
  (`COLORS`, `RADIUS`, `SPACING`, `TYPE_SCALE`, `STATUS_COLORS`,
  `_GLOBAL_RULES`, helpers), `web_ui/.streamlit/config.toml` (4px radii,
  15px base, Dark theme, sidebar colors) and sidebar/views.
- **Phase status:** Dark design system implemented (Phase 2): token
  tables in `web_ui/components/theme.py`, CSS injection in
  `web_ui/components/ui.py`, theme chrome in
  `web_ui/.streamlit/config.toml`; views use the shared classes only.
  No separate frontend, JS framework or new dependencies.

### High-level rules (details in `css-styleguide.md`)

- Dark-first Streamlit theme (`base = "dark"`); Light tokens are ready
  as future spec, not activated.
- Keep Shoya's dark slate identity and 4px rhythm; adopt accessible
  accent/status triads, 2/3/4px radii, hairlines, global
  `:focus-visible`, and tabular numerals.
- Flip current Dark accent `#3B82F6` → `#60A5FA` with dark on-accent ink
  `#090B0F` for AA contrast; future `config.toml` target documented in
  the styleguide.
- No pills (except status dots/timeline nodes), no benchmark-specific
  styles, no extra frontends/deps, no raw hex/rgba outside the token
  tables in `theme.py`.
- `tertiary` remains the legacy API key for the ghost button variant;
  `meta_pills_html()`/`pill()` remain legacy names for rectangular meta
  chips.
