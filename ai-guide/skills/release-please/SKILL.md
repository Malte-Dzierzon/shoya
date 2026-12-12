---
name: release-please
description: Open a release PR for honya in the release-please style (Conventional Commits → version bump → changelog → merge lets CI tag and publish). Use when cutting a release, preparing a version bump, or checking what the next version should be.
---

# Release PR (release-please style)

One open PR carries the whole release: version bump + changelog entries.
Merging it is the release — CI tags (`publish.yml`), builds binaries
(`release.yml`), and publishes to crates.io. Never tag by hand.

## When to use / not use

- Use: `release X.Y.Z`, `version bump`, `prepare the release`, `what goes into the next release`.
- Don't use: for a normal feature/fix PR, or for hotfixing the release
  automation itself (`.github/workflows/`) — that's a regular PR.

## 1. Conventional Commits (the input the bump is computed from)

Format: `<type>[!]: <subject>` with optional `BREAKING CHANGE:` / `Release-As:` footers.
Keep the subject imperative, ≤72 chars, no trailing period.

| Prefix | Meaning | SemVer bump |
|---|---|---|
| `feat:` | new user-visible feature | minor |
| `fix:` | bug fix | patch |
| `feat!:`, `fix!:`, `refactor!:` … (`!` or `BREAKING CHANGE:` footer) | breaking change | major |
| `docs:`, `chore:`, `refactor:`, `test:`, `ci:`, `perf:` | no user-facing change | none (listed only if notable) |

Rules:

- One logical change per commit; squash-merge PRs so `main` stays linear
  and each release note maps to exactly one commit (this is also what makes
  `git bisect` usable here).
- A commit without a `type:` prefix is invisible to the version computation.
- Override the computed version with a footer in any commit on the branch:
  `Release-As: 1.2.3` (e.g. `chore: release 1.2.3` + footer `Release-As: 1.2.3`).
- Bump rule: highest applicable wins — any `!` → major, else any `feat` →
  minor, else any `fix` → patch, else no release.
- Full type table and footer details: `references/conventional-commits.md`.

## 2. Release-PR flow

1. **Collect changes** since the last tag: `git log v<last>..HEAD --oneline`.
   Every entry must be a Conventional Commit (fix up subjects now, not later).
2. **Compute the bump** from the table above (or honor `Release-As:`).
   Sanity check: `cargo` version in `Cargo.toml` is the single source of truth.
3. **Bump `version`** in `Cargo.toml` (`[package]`, e.g. `0.7.0` → `0.8.0`).
   Then run `cargo check --locked` so `Cargo.lock` follows the bump; commit
   both files. Nothing else in `src/` changes in a release PR.
4. **Changelog**: this repo has no `CHANGELOG.md` — the changelog lives in the
   private `honya-relay` repo. Prepend a release object to
   `web/src/data/changelog.ts`, move `badge: 'latest'`, bump `VERSION` in
   `web/src/data/site.ts` (Thai entries, `add`/`chg`/`fix` tags; see that
   repo's `CLAUDE.md`). Do this only on an explicit release request, and link
   the relay commit in the release PR body.
5. **Install scripts**: `install.sh`/`install.ps1` live in `honya-relay`
   (`web/public/`). They need no version edit, but the `honya-<target>`
   asset names in `.github/workflows/release.yml` must stay in sync with them —
   verify the archive names match before releasing.
6. **Run the gate** (zero exceptions, per `CLAUDE.md` Commands):
   `cargo test --all-targets --locked && cargo clippy --all-targets --locked -- -D warnings && cargo build --release --locked`.
   Pre-commit must stay green: `cargo fmt --all --check`.
7. **Open the PR** from the template (`templates/release-pr.md`): title
   `chore: release <X.Y.Z>`, body = version + grouped entries + relay link.
   Keep the PR open and update it (recompute bump + entries) while more
   commits land — exactly one pending release PR at a time.
8. **Merge via squash-merge**, then delete the branch. Do not push tags:
   `publish.yml` creates `vX.Y.Z` on the version-bump commit, calls
   `release.yml` (binaries), and publishes to crates.io (idempotent — skips
   versions already published; needs the `CRATES_IO_TOKEN` secret).

## 3. Tag / publish notes (read before touching anything)

- `publish.yml` triggers only on `main` pushes that change `Cargo.toml`.
  A release PR merged anywhere else, or a bump without a version change
  (e.g. tag already exists remotely), produces no tag and no release.
- GitHub Releases are created from the tag by `release.yml`; crates.io
  publish is immutable — a wrong version number cannot be overwritten,
  only superseded by a new one. Double-check the number before merge.
- If CI fails after merge, fix forward with a regular PR (or a new
  patch release), never by moving the tag.

## 4. Verify (after merge)

- Tag exists: `git ls-remote --tags origin v<X.Y.Z>`.
- Release workflow green on the tag (binaries `honya-<target>.tar.gz`/`.zip` + `.sha256` attached).
- New version installable: `cargo install honya --version <X.Y.Z>` (once published).
- Relay changelog shows the release with `badge: 'latest'` moved.
