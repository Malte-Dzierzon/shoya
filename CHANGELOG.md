# Changelog

## v0.13.0 (2026-12-13)

- Product branding `honya` → `shoya`: binary already `shoya`; now `--help`,
  `--version`, `doctor`/`update`/export output, error messages, update notes,
  the Settings/doctor surfaces, the dashboard, and the docs all say `shoya`.
- Env vars: `SHOYA_*` is the new standard, `HONYA_*` stays as a deprecated
  fallback (keys, `SHOYA_CONFIG_DIR`, `SHOYA_SESSION_DIR/_FILE`,
  `SHOYA_SHELF`, `SHOYA_DEBUG`, `*_GLYPHS*`, `SHOYA_REMOTE`,
  `SHOYA_NO_UPDATE_CHECK`, `SHOYA_REFINE_PARALLELISM`, `SHOYA_COLOR_DEPTH`,
  `SHOYA_GITHUB_CLIENT_ID`, `SHOYA_RELAY_BASE`, `SHOYA_BUILD_COMMIT`).
  This also fixes release builds ignoring `SHOYA_GITHUB_CLIENT_ID` from CI.
- Rest queue on top of v0.12.0: Windows CI config/env test repair, TUI slice
  (live counters from `ChunkStateChanged`, narrow shedding, compact pipeline,
  Streamlit volume key + export parity), hygiene, test tranche 1
  (15 highest-risk modules), 7 documentation gaps closed.
- Data-compatible: `~/.config/honya/` (+ `~/.cache/honya/`), `honya:` file
  markers, `honya:data` blocks, `.honya.lock`, and `honya_version`
  checkpoint fields are unchanged. Rename of `systemd/` unit files and the
  `api.honya.altqx.com` relay default are follow-up options, not this release.

## v0.12.0 (2026-12-12)

- Consolidated codebase release: EPUB spine pipeline, three-agent LLM
  pipeline over OpenRouter-compatible providers, TUI + dashboard,
  self-update from GitHub Releases.
