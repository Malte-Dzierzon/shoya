# Doc-PR template (shoya doc-skill)

Copy, fill in, attach to the change report. Short and checkable.

```markdown
## Docs update: <what changed in code>

Scope: <config | guard | screen | import/export | cli | event | structure>
Code refs: <files + symbols, e.g. model.rs AppConfig.request_timeout_secs>

Doc files:
- [ ] docs/<page>.md — <section>: <one-line delta>
- [ ] docs/README.md + docs/SUMMARY.md — <only for new pages>

Cross-links fixed: <headings/anchors touched, or "none">
Mermaid touched: <yes — diagram + text updated together | no flow changed>

Verify:
- [ ] mdbook build green (<mdbook version>)
- [ ] git diff --check clean, no secrets/lore in diff
- [ ] cargo fmt --all --check green

Example: "config-Feld geändert (`retry_cooldown_secs` 5→10) →
docs/configuration.md Tuning-knobs-Zeile + troubleshooting.md
Stalls-Abschnitt (Backoff-Deckel) + mdbook build grün."
```
