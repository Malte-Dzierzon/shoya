# Release-PR template

Title:

```text
chore: release <X.Y.Z>
```

Body:

```markdown
## <X.Y.Z> — <YYYY-MM-DD>

Bump `version` in `Cargo.toml` (`<OLD>` → `<X.Y.Z>`) + `Cargo.lock`.
Merging this PR releases: CI tags `v<X.Y.Z>`, builds binaries, publishes to crates.io.

### ✨ Features

- <feat subject> (#<PR>)
- …

### 🐛 Fixes

- <fix subject> (#<PR>)
- …

### ⚠️ Breaking changes

- <subject + migration note> (#<PR>)
- (omit this section when empty)

### Notes

- Relay changelog: <link to honya-relay commit updating `web/src/data/changelog.ts`>
- `Release-As:` override used: <yes/no — which commit>
- Gate: `cargo test --all-targets --locked`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo build --release --locked` green; `cargo fmt --all --check` green.
```

Checklist before requesting review:

- [ ] Bump computed from commits since `v<OLD>` (`!` → major, `feat` → minor, `fix` → patch; `Release-As:` honored)
- [ ] `Cargo.toml` + `Cargo.lock` updated, nothing else in `src/` touched
- [ ] Only one pending release PR exists (this one)
- [ ] Gate green (test + clippy + release build), fmt check green
- [ ] Relay changelog commit linked (or explicitly deferred by the requester)
- [ ] `honya-<target>` asset names in `release.yml` still match `install.sh`/`install.ps1`
