# Change checklist (shoya doc-skill)

One section per change type. Check every box that applies before
finishing; skip whole sections whose trigger did not change.

## Config / settings field

Trigger: `model.rs` (`AppConfig`), `config.rs`, `settings_defs.rs`,
overlay state, new provider or key.

- [ ] `docs/configuration.md`: knob row (key, default, meaning),
      provider row (env override + config field, key names only),
      slot row, or mode bullet updated — value copied from code, not memory.
- [ ] Changed default also updated in every example showing that key.
- [ ] Settings-group change (new/renamed row or group) mirrored in
      `docs/usage.md` TUI screens groups line.
- [ ] Heading renames propagated to Contents, Quick links, cross-page links.

## Prompts / guard / repair

Trigger: `agents/audit.rs`, guard thresholds, repair spans, prompts,
selective-review risk factors, telemetry fields.

- [ ] `docs/architecture.md`: guard list, selective-review rules, or
      telemetry field list matches the implementation (field names exact).
- [ ] New review-marker cause added to
      `docs/troubleshooting.md` (review markers) with fix.
- [ ] Quoted timings re-measured or labeled as estimates with context.

## TUI screens / keys

Trigger: `app/screens/*`, keybindings, overlay, Settings rows.

- [ ] `docs/usage.md` screens table (key → screen → does) updated.
- [ ] Screen-number references in `docs/getting-started.md` (sample
      project steps) still correct.

## EPUB / import / export paths

Trigger: `epub/*`, `ingest/*`, `export/*`, workspace layout, `images/`,
`Vol_NN/` files.

- [ ] `docs/usage.md` (Import, Export) paths and commands match code.
- [ ] Changed stage semantics also reflected in
      `docs/architecture.md` pipeline stages.
- [ ] `docs/troubleshooting.md` updated if a failure mode moved
      (e.g. lock file, stale-lock recovery).

## CLI / launcher

Trigger: `main.rs` flags, `sha`, `install.sh` / `install.ps1`.

- [ ] `docs/usage.md` (CLI commands, headless, launcher) shows the real
      flags; `--help` output cross-checked.
- [ ] Installer behavior change reflected in
      `docs/getting-started.md` (Install + options).

## AppEvent / remote protocol

Trigger: `model.rs` event variant, `pipeline.rs` send site,
`app/mod.rs` handler, `remote/protocol.rs`.

- [ ] User-visible behavior (Translate screen, remote dashboard)
      described in `docs/usage.md`; new event has no silent UI gap.

## Structure (any new page)

- [ ] Page has one H1, scope sentence, Contents section if substantial.
- [ ] `docs/README.md` index entry + `docs/SUMMARY.md` chapter entry
      added in the same change (parity).
- [ ] `mdbook build` passes; sidebar, prev/next, Mermaid rendering
      checked in `book/` output.

## Final sweep (every doc change)

- [ ] `git diff --check` clean; no secrets, tokens, lore names, or
      real user data in text, code, or screenshots.
- [ ] No invented flags, defaults, keys, endpoints, or timings.
- [ ] `book/` output, `CHANGELOG.md`, `mermaid*.js` not in the diff
      (all gitignored — local-only, never committed).
