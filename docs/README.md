# shoya documentation

Compact manual for `shoya`, the Rust TUI app for consistent book and
web-novel translation. Start here, then follow one page per topic.

Scope: one manual for the whole app (TUI, pipeline, config, ops tooling) —
a Tier-2 structured surface. Markdown on GitHub is the whole manual: no
mdBook, because this page count earns no extra build step. Commands and
defaults below were checked against the current `main` tree; anything
still unverified is marked as a gap on its page.

## Contents

1. [Getting started](getting-started.md) — install, first launch, sample project
2. [Usage](usage.md) — shelf, import, translate, export, screens, remote control
3. [Architecture](architecture.md) — pipeline stages, agents, guards, timings
4. [Pipeline](pipeline.md) — stage-by-stage map of the core pipeline
5. [Configuration](configuration.md) — config file, providers, model slots, tuning
6. [Troubleshooting](troubleshooting.md) — failures, review flags, recovery
7. [Development](development.md) — build, tests, repo layout, agent guardrails

## Quick links

[Install](getting-started.md#install) · [First translation](usage.md#translate-a-project) · [Launcher](usage.md#launcher-sha) · [Model slots](configuration.md#model-slots) · [Pipeline](architecture.md#pipeline-stages) · [`doctor`](troubleshooting.md#doctor)
