# Conventional Commits cheat sheet (honya mapping)

Source model: [googleapis/release-please](https://github.com/googleapis/release-please) —
Conventional Commits on `main` → computed SemVer bump → release PR → merge tags and publishes.
Below is the mapping as it applies to this repo.

## Format

```text
<type>[optional scope][!]: <subject>

[optional body]

[optional footer(s)]
```

Example:

```text
feat(epub): skip image-only pages before the agent loop

Image-only spine pages now render straight to translated/,
so no Translator/Reviewer call is spent on them.

Refs: #123
```

## Types used here

| Type | Release note section | Bumps |
|---|---|---|
| `feat` | Features | minor |
| `fix` | Bug Fixes | patch |
| `perf` | Performance Improvements | patch |
| `refactor`, `docs`, `test`, `ci`, `build`, `chore`, `style` | other / omitted | — |

Any type with `!` (`feat!:`, `fix!:`, …) or a `BREAKING CHANGE:` footer
lands in *Breaking Changes* and bumps major.

## Scopes (optional, subsystem only)

Use the area touched: `epub`, `pipeline`, `llm`, `tui`, `gui`, `workspace`,
`remote`, `config`, `ci`, `deps`. Omit when the change spans areas.

## Footers

- `BREAKING CHANGE: <what breaks + migration>` — forces a major bump.
- `Release-As: <X.Y.Z>` — pins the release version, skipping computation.
  Convention: `git commit --allow-empty -m "chore: release <X.Y.Z>" -m "Release-As: <X.Y.Z>"`.
- `Refs: #<n>` / `Fixes #<n>` — link issues (Linear holds issues here; link the GitHub PR).

## What release-please deliberately does NOT do here

- No `CHANGELOG.md` is written in this repo — the changelog lives in the
  private `honya-relay` repo (`web/src/data/changelog.ts`).
- No tag, GitHub Release, or crates.io publish is created by the PR itself —
  merging the release PR triggers `publish.yml`, which does all three.
- No lockfile or manifest edits beyond `Cargo.toml`/`Cargo.lock` belong in
  the release PR.
