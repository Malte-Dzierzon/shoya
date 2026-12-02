# AGENT.md — shoya developer handbook

Sole entry point and binding full reference for every future agent and
sub-agent run in this repo. No other skill files exist. Follow this file.

Repo: `Malte-Dzierzon/shoya` (working copy: `~/honya-de`, branch `main`).
Fork of `altqx/honya`, Apache-2.0. Pure Rust, no Python, no SQLite.

```text
EPUB → chunk → [ChapterPreSync] → translate → guard → (repair) → commit → export
        1 chunk   once/chapter    JoinSet+Semaphore  <1 ms      ordered 0..N
        short     ≤2 rounds/45s   AIMD-limited       audit.rs   atomic flush
```

---

## 1. Repo identity & end-to-end architecture

`shoya` translates English web-novel chapters into German (Thai/English
targets supported) via a three-agent LLM pipeline (Orchestrator ·
Translator · Rev
[slim: 18.0 KB of this argument elided]