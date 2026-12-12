# shoya Rust styleguide

Trimmed, checkable Rust rules for the `shoya` repo. Single source of truth
remains [`AGENT.md`](../../AGENT.md) — on conflict, `AGENT.md` §2 wins.

- [`rust-styleguide.md`](rust-styleguide.md) — the rules (naming, modules,
  format, errors, async, tests, clippy, comments, prompts).
- Source: [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html)
  (repo: <https://github.com/google/styleguide>).

## What was taken over from google/styleguide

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

## What was dropped or overridden (AGENT.md wins)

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
