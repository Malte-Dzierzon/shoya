# honya-de v2 — Plan (orchestrator artifact, per AGENTS.md Planning-First)

Zielbaum (nur geänderte/neue Pfade):

- `src/agents/chunk.rs` — Anti-Frag-Regel (Done, Teil 0, c78ff79)
- `src/llm/client.rs` — TTFT, max_tokens-Helper, Effort::Off, 400-Fallback (Done, c78ff79)
- `src/agents/translator.rs` — max_tokens-Verdrahtung, `TranslatorInput.bible_md`
- `src/agents/pipeline.rs` — Tool-Cap, Bible-Hook, Span-Repair, AIMD (Hotspot, nur Lane 3)
- `src/workspace/volume_bible.rs` — NEU, Map/Reduce-Prescan, digests.json-Cache
- `src/workspace/glossary.rs` + `characters.rs` — Compound-Key, Konflikt-Sidecar, Register
- `src/agents/audit.rs` — `SpanViolation.p_idx`, Sie/Du-Guard
- `src/agents/aimd.rs` — NEU, AIMD-Limiter
- `src/export/epub.rs` — `EpubOptions.bilingual`, Path-A-Injektion
- `src/app/settings_defs.rs` — `BilingualEpub`-Toggle (+ Runtime-Verdrahtung state/model/export)

Datenflüsse: raw → chunk → presync(≤2)/metadata(≤2) → translate(max_tokens, bible) →
review → GuardFallback(span p_idx) → commit; Volumeblock: ensure_bible → bible_text → System-Prefix.

Details/Interfaces: `.slim/deepwork/honya-de-v2/progress.md`.
