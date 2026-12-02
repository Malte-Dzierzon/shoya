# AGENT.md — shoya agent handbook

Single entry point for every future agent and sub-agent run in this repo.
`AGENTS.md` (symlink → `CLAUDE.md`) is the short skill pointer; **this file**
is the binding full reference. If they ever contradict each other, this file
wins.

Repo: `Malte-Dzierzon/shoya` (working copy: `~/honya-de`, branch `main`).
Fork of `altqx/honya`, Apache-2.0. Pure Rust, no Python, no SQLite.

```text
EPUB → chunk → [ChapterPreSync] → translate → guard → (repair) → commit → export
                (once/chapter)    JoinSet+Semaphore   <1 ms      ordered 0..N
```

---

## Block 1 — System overview & current end-to-end pipeline

`shoya` translates English web-novel chapters into German (Thai/English
targets supported) via a three-agent LLM pipeline
(Orchestrator · Translator · Reviewer, plus optional asymmetric repair)
over an OpenAI-compatible API. Verified component behavior only:

1. **Import & anti-fragmentation chunking** (`src/agents/chunk.rs`,
   `src/model.rs`): short chapters stay **one chunk**; longer chapters are
   cut with context overlap (`prev_source_tail`, `next_source_head`) so no
   sentence is translated without its neighbors.
2. **Two-stage memory** (`src/workspace/volume_bible.rs`): cached
   map/reduce volume prescan → `Vol_NN/digests.json` (resume cache) →
   `Vol_NN/VOLUME_BIBLE.md` (max 40 lines, atomic write). The bible is
   static `system`-prompt content, so it stays inside the KV-cache prefix.
3. **ChapterPreSync & lexicon discovery** (`src/agents/pipeline.rs`,
   `src/agents/tools.rs`): stopword prefilter, frequency exception for
   repeated sentence starts (`>= 2×`), speech-verb detection; one bundled
   orchestrator turn per chapter (presync: **≤ 2 tool rounds / 45 s cap**,
   then clean
[slim: 5.8 KB of this argument elided]