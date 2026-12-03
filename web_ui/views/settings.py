"""Settings & Model Pool: config.json + free_models.json editor.

Secret material (keys, tokens) is never shown or written — those keys are
skipped on load and left untouched on save.
"""

from __future__ import annotations

import json
from pathlib import Path

import streamlit as st

from components.fs import atomic_write_text, config_paths, mtime, read_json_cached

REVIEW_MODES = ("guard-fallback", "always")
ORCH_MODES = ("chapter-pre-sync", "per-chunk")


def _load(path: Path) -> dict:
    data = read_json_cached(str(path), mtime(path))
    return data if isinstance(data, dict) else {}


def render(_shelf: Path) -> None:
    st.header("⚙️ Settings & Model Pool")
    cfg_path, free_path, _log = config_paths()
    st.caption(f"`{cfg_path}` · `{free_path}`")

    cfg = _load(cfg_path)
    with st.form("settings-form"):
        workers = st.number_input("parallel_workers", 1, 8,
                                  int(cfg.get("parallel_workers", 4) or 4))
        chunk_tokens = st.number_input("chunk_target_tokens", 100, 20000,
                                       int(cfg.get("chunk_target_tokens", 1200) or 1200),
                                       step=100)
        review = st.selectbox("review_mode", REVIEW_MODES,
                              index=_idx(REVIEW_MODES, str(cfg.get("review_mode", "guard-fallback"))))
        orch = st.selectbox("orchestrator_mode", ORCH_MODES,
                            index=_idx(ORCH_MODES, str(cfg.get("orchestrator_mode", "chapter-pre-sync"))))
        st.markdown("**ModelSet slots** (`provider` + `model` per agent)")
        models = cfg.get("models", {}) if isinstance(cfg.get("models"), dict) else {}
        slots: dict = {}
        for slot in ("orchestrator", "translator", "reviewer", "refine", "repair"):
            entry = models.get(slot, {}) if isinstance(models.get(slot), dict) else {}
            a, b = st.columns([1, 3])
            with a:
                provider = st.text_input(f"{slot} · provider",
                                         str(entry.get("provider", "openrouter") or "openrouter"),
                                         key=f"set-prov-{slot}")
            with b:
                model = st.text_input(f"{slot} · model", str(entry.get("model", "") or ""),
                                      key=f"set-model-{slot}")
            slots[slot] = (provider.strip(), model.strip())
        st.markdown("**Free-model priority** (one id per line, top = first tried)")
        free = _load(free_path)
        free_list = free if isinstance(free, list) else (free.get("models", []) if free else [])
        free_text = st.text_area("free_models.json", value="\n".join(str(m) for m in free_list),
                                 height=140, key="free-models")
        if st.form_submit_button("💾 Save settings"):
            new_cfg = dict(cfg)
            new_cfg["parallel_workers"] = int(workers)
            new_cfg["chunk_target_tokens"] = int(chunk_tokens)
            new_cfg["review_mode"] = review
            new_cfg["orchestrator_mode"] = orch
            new_models = dict(models)
            for slot, (provider, model) in slots.items():
                if model:
                    new_models[slot] = {**(models.get(slot, {}) if isinstance(models.get(slot), dict) else {}),
                                        "provider": provider, "model": model}
            new_cfg["models"] = new_models
            try:
                atomic_write_text(cfg_path, json.dumps(new_cfg, indent=2, ensure_ascii=False) + "\n")
                wanted = [ln.strip() for ln in free_text.splitlines() if ln.strip()]
                atomic_write_text(free_path, json.dumps(wanted, indent=2, ensure_ascii=False) + "\n")
            except OSError as exc:
                st.error(f"save failed: {exc}")
            else:
                st.success("settings saved (secrets untouched)")
                st.rerun()

    with st.expander("🔎 current config.json (secrets redacted)"):
        st.json(_redacted(cfg))


def _idx(options: tuple, value: str) -> int:
    try:
        return list(options).index(value)
    except ValueError:
        return 0


def _redacted(cfg: dict) -> dict:
    out = {}
    for key, val in cfg.items():
        low = key.lower()
        if any(s in low for s in ("key", "token", "secret", "auth")):
            out[key] = "••• (hidden)"
        else:
            out[key] = val
    return out
