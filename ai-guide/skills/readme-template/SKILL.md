---
name: readme-template
description: Write or repair a project README from Malte's personal template, mapped to shoya conventions. Use when a repo needs a new README, an existing README drifts from the template, or review feedback asks for the shoya README shape (badges, quick start, stack table, details blocks, docs links, Apache-2.0 + fork note).
---

# readme-template

Source of truth for structure: `templates/README.template.md`.
Its HTML comments are binding agent instructions — follow them,
never copy them into output. Worked example: `references/beispiele.md`.

## When to use

- New repo or new binary needs a README from scratch.
- Existing README is missing Pflicht sections or breaks badge/`<details>` grammar.
- Not for docs pages (`docs/`), changelogs, or wikis — README only.

## Placeholders

Fill every `{{PLACEHOLDER}}`; delete the block if there is no content.
No empty sections, no TODOs, no lorem ipsum.

| Placeholder | Meaning | Example |
|---|---|---|
| `{{project-name}}` | Repo/binary name, lowercase | `shoya` |
| `{{tagline}}` | One line: stack · direction · guard | `Rust TUI · EN→DE novel translation · deterministic guards` |
| `{{owner}}` / `{{repo}}` | GitHub owner + repo for badges/install URLs | `Malte-Dzierzon` / `shoya` |
| `{{stack-rows}}` | 5–10 `\| Layer \| Software \|` rows | Language, Interface, LLM, Import, Export, Ops, Upstream |
| `{{area-1}}` / `{{area-2}}` | Feature areas, renamed per project (max 3 `<details>` each) | `Translation pipeline`, `Quality guards` |
| `{{license-note}}` | License + fork attribution, if any | `Apache-2.0 … Fork of [altqx/honya](…)` |

## Sections: Pflicht vs optional

Pflicht: title + tagline + 3 badges, Quick start
(`install.sh` / `install.ps1` + launcher block), stack table,
features (`<details>`), Configuration (`<details>` + full-reference
link), Documentation (`docs/` + mdBook), License (+ fork note if fork).
Optional: hero images (0–2, else delete), Special cases (else delete),
Gallery (only with 3+ visuals, else delete whole section).

## Do

- Keep the skeleton; rename `{{Area-N}}` per project type.
- Badge grammar: `flat-square`, `labelColor=070e15` everywhere,
  spaces as `%20` or `-`, hex colors without `#`.
- `<details>`: `<summary><b>Name</b></summary>`, blank line after
  `<summary>`, blank line before `</details>`, or GitHub won't render
  inner markdown.
- Bullets point at paths: `` `path/` `` — one line each.
- No emoji. No TOC under ~150 rendered lines.

## Avoid

- Copying `TEMPLATE.md` HTML comments into the README.
- A Configuration section that lists keys the docs don't define —
  link `docs/configuration.md` as the full reference instead.
- Claiming install paths or commands without checking
  `install.sh` / `install.ps1` / launcher in the repo.

## Verify

- Raw markdown read-back: all `{{…}}` filled, no empty blocks.
- Every link resolves (`docs/…`, upstream URLs, badge URLs);
  every image file exists.
- `cargo fmt --all --check` green (README-only change: nothing to format,
  but the gate still applies before push).
