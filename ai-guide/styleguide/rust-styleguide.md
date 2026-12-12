# Rust styleguide (shoya-trimmed, from google/styleguide)

Source: [Google Rust Style Guide](https://google.github.io/styleguide/rustguide.html)
(repo <https://github.com/google/styleguide>).
What was taken over vs. rejected lives in [README.md](README.md).
On any conflict, `AGENT.md` §2 wins over both this file and Google.

Conventions below follow `AGENT.md` §2: **when → do → avoid → verify**,
with a `shoya` example per rule. No lore names from books appear in examples.

## 1. Naming

- **When:** naming anything.
- **Do:** `snake_case` for functions/modules/crates, `UpperCamelCase` for
  types/traits, `SCREAMING_SNAKE_CASE` for constants. Conversions follow
  `as_` (`&self` → borrow), `to_` (`&self` → owned), `into_` (`self` →
  owned). Constructors are `new()` / `new_with_foo()`, fallible ones
  `try_new()`, value conversions `from_foo()` with a matching `From` impl.
  Lifetimes and generics get descriptive names (`'chunk`, `T: Auditable`);
  single letters only for truly generic code (`Vec<T>`-style).
- **Avoid:** abbreviations outsiders won't know (`cfg` is fine, `ch Entities`
  helpers like `chp` are not); `bool` params whose meaning is unclear at the
  call site (prefer an `enum`).

```rust
// Do: intent is visible at the call site.
pub fn try_new_with_cap(bytes: usize) -> Result<EgressPool> { /* ... */ }
pub enum RepairMode { Span, FullDraft }
```

- **Verify:** `cargo clippy --all-targets --locked -- -D warnings` passes;
  new public names read like standard-library calls.

## 2. Modules and files (≤700 pure LOC)

- **When:** new `.rs` files or touching a large module.
- **Do:** keep files ≤700 pure lines (no comments/blanks/tests). Split by
  extracting submodules (`agents/pipeline/{presync,worker,commit}.rs` shape).
  Leaf modules are named after their primary item (`retry.rs` holds
  `RetryPolicy`). Non-leaf `mod.rs` files are thin facades: module
  declarations plus re-exports, no business logic.
- **Avoid:** growing `app/mod.rs`-scale monoliths; implementing APIs in
  non-leaf modules; mistaking test-heavy files for prod monoliths.
- **Verify:** count pure non-test lines on touched files pre-commit.

## 3. Format (`cargo fmt` is law)

- **When:** writing or touching code.
- **Do:** run `cargo fmt --all`; one module per `use` statement
  (`use foo::bar::{Bar, Baz};`); types imported and used unqualified
  (`Regex`, not `regex::Regex`); trait imports scoped to the function body
  when the trait is used in one place only.
- **Avoid:** glob imports (`use foo::*`); `#[rustfmt::skip]` for personal
  taste (manual alignment of matrices/tables only); fully-qualified type
  names in bodies.
- **Verify:** `cargo fmt --all --check` (also the pre-commit hook).

## 4. Errors and `Result`

- **When:** reporting failure.
- **Do:** `Option` for simple, self-evident absence (lookup miss);
  `Result` with a context-carrying error for recoverable failure (I/O,
  network, parse). Per-domain error via `thiserror` (`LlmError` in
  `src/llm/client.rs`, `EpubError` in `src/epub/mod.rs`; there is no
  crate-wide umbrella error type — `anyhow` sits only at app/tool
  boundaries); propagate with `?`. Pure or error-signalling functions
  get `#[must_use]` where ignoring the return is a bug.
- **Avoid:** `.unwrap()` / `.expect()` in prod code — no exceptions
  (this overrides Google's "prefer `expect` over `unwrap`"; tests may
  assert/panic). Never `panic::catch_unwind`.
- **Verify:** clippy gate is clean; `grep -rn 'unwrap()\|expect(' src/`
  shows only test code.

```rust
// Do
pub fn ensure_parent_dir(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}
```

## 5. Async, locks, SSE

- **When:** `async` tasks, shared state, streams, file persistence.
- **Do:** tokio throughout; `tokio::sync` primitives when a guard crosses
  `.await`; per-chunk isolation with jittered backoff; idle watchdogs only;
  every persistent write atomically (`temp → flush → rename`).
- **Avoid:** `std::sync::Mutex` across `.await`; total SSE timeouts;
  aborting healthy sibling tasks; (Google's) "don't use async" — rejected,
  shoya is async-first.
- **Verify:** clippy gate; crash-resume test (kill mid-run → resume keeps
  `0..N` contiguity).

## 6. Ownership and function signatures

- **When:** choosing parameter and return types.
- **Do:** accept the most flexible borrow (`&str` not `&String`, `&[T]` not
  `&Vec<T>`, `&T` not `&Box<T>`); return iterators (`impl Iterator`) from
  reusable helpers where callers may not need a `Vec`; borrow instead of
  `.clone()` unless the borrow graph becomes unreasonable.
- **Avoid:** `Rc` / `Arc` without a review-agreed reason; `.clone()` as a
  borrow substitute; `impl Into<T>` params in application code (call-site
  ergonomics don't justify the generics cost here).
- **Verify:** clippy lints (`borrowed_box`, `ptr_arg`) stay silent.

## 7. Tests

- **When:** new branches, guards, parsers, migrations.
- **Do:** unit or integration test per new branch; deterministic guards get
  positive *and* false-positive tests; sandbox config paths in tests
  (never touch `~/.config/honya/`); keep fixtures free of secrets and lore
  names; use `cargo test`'s built-in `#[test]` plus `tests_e2e.rs` with the
  mock client (no key, no network).
- **Avoid:** committing keys, tokens, fixtures with real credentials;
  book-specific names in `src/` or test data; ignored live tests in the
  default gate.
- **Verify:** `cargo test --all-targets --locked` green.

## 8. Clippy and types

- **When:** all code, every push.
- **Do:** keep `cargo clippy --all-targets --locked -- -D warnings` clean;
  annotate `.parse()` / `.into()` results with explicit types instead of
  turbofish; prefer pattern matching (`if let Some(v)`) over
  check-then-unwrap; `format!` / `write!` for concatenating more than two
  strings; `#[derive()]` over hand-written impls where possible; implement
  expected API sets together (`len` + `is_empty`).
- **Avoid:** `unsafe` without a `SAFETY:` comment and a reusability
  justification; unstable features; code that runs before `main()`.
- **Verify:** the clippy gate from `AGENT.md` §5 plus
  `cargo build --release --locked`.

## 9. Comments and docs

- **When:** documenting modules and public APIs.
- **Do:** `//!` module docs at the top of each file; `///` on public items
  with Markdown, capitalization and punctuation; document panic cases and
  `unsafe` invariants (`# Safety`); keep it to one or two lines; default to
  no comment — self-explanatory names need none.
- **Avoid:** restating the name (`/// Removes an element.` on
  `remove_element`); explaining language basics; lore or secrets in comments.
- **Verify:** `cargo doc --no-deps` builds without warnings; review diff
  shows no secret or lore leakage (`git status` / `git diff` check).

## 10. Prompts and KV-cache order (shoya-only)

- **When:** prompts, templates, fixtures.
- **Do:** static `STYLE.md` + volume bible first in `system` (cache-stable);
  term map + continuity + chunk last in `user`; book assets only in
  `templates/`.
- **Avoid:** dynamic text in `system`; lore names in `src/`; committing keys,
  tokens, or anything under `~/.config/honya/`.
- **Verify:** `git status` shows no secrets; prompt-order tests (where
  present) stay green.

## 11. Compatibility names (never rename)

`shoya` (binary/crate), `~/.config/honya/` (runtime dir),
`<!-- honya:data … honya:data -->` (workspace tags). Renaming breaks
workspaces, keys, and crash checkpoints — verify via `config_dir` tests
and existing `PROJECT.md` / `GLOSSARY.md` fixtures still parsing.
