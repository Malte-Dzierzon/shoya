"""Settings: Agents & Models, Providers & Keys, Pipeline & Retries,
Free Rotation, Export & General.

Every save is read -> merge -> atomic write, so unknown/existing fields in
`config.json` survive. Empty password fields never overwrite stored keys.
`config.json` is always written with mode 0600.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

import streamlit as st

from components.model_catalog import (
    CUSTOM_SENTINEL,
    age_label,
    build_options,
    format_option,
    read_all,
    resolve_pick,
)

from components import ui
from components.config_store import (
    KEY_FIELDS,
    TEXT_FIELDS,
    clear_config_key,
    env_override,
    load_config,
    load_failover_state,
    load_pool_raw,
    opencode_key_file,
    pool_entries,
    redacted_view,
    save_config,
    save_pool,
)

# Wire values exactly as the Rust core (de)serializes them.
PROVIDERS = ["opencode-go", "open-router", "tokenrouter", "google", "cloudflare"]
PROVIDER_LABELS = {"opencode-go": "opencode-go (Zen Go)", "open-router": "OpenRouter",
                   "tokenrouter": "Tokenrouter", "google": "Google Gemini",
                   "cloudflare": "Cloudflare Workers AI"}
MODEL_PLACEHOLDERS = {"opencode-go": "deepseek-v3.2",
                      "open-router": "google/gemini-3.5-flash",
                      "tokenrouter": "google/gemini-3.5-flash",
                      "google": "gemini-3.5-flash",
                      "cloudflare": "@cf/meta/llama-3.1-8b-instruct"}
EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh"]
ROLES = ("orchestrator", "translator", "reviewer", "refine", "repair")
REVIEW_MODES = ("guard-fallback", "always", "selective")
ORCH_MODES = ("chapter-pre-sync", "per-chunk")
SERVICE_TIERS = ("off", "flex", "priority")
REVIEW_GATES = ("off", "gate", "standalone")
LANGUAGES = ("thai", "english", "german")


def _pool_state() -> tuple[list, int, dict]:
    """`(entries, default_cooldown_secs, raw)` from `free_models.json`."""
    raw = load_pool_raw()
    entries, meta = pool_entries(raw)
    default_cd = meta.get("default_cooldown_secs", 0) or 0
    return entries, int(default_cd), raw if isinstance(raw, dict) else {}


def _idx(options, value: str) -> int:
    try:
        return list(options).index(value)
    except ValueError:
        return 0


def _options_with_current(options, value: str) -> list:
    """`options` with an unknown stored `value` preserved first.

    Provider pattern (agents tab): without this, `_idx` maps an
    unknown/legacy value to index 0 and the next save silently
    rewrites it to the default instead of keeping it selectable.
    """
    opts = list(options)
    return opts if value in opts else [value, *opts]


def _rotator() -> Path:
    return Path(__file__).resolve().parents[2] / "ops" / "model_rotator.py"


def _run_rotator(args: list[str]) -> tuple[bool, str]:
    try:
        out = subprocess.run([sys.executable, str(_rotator()), *args],
                             capture_output=True, text=True, timeout=300)
    except OSError as exc:
        return False, f"rotator failed: {exc}"
    tail = ((out.stderr or out.stdout) or "").strip().splitlines()[-8:]
    if out.returncode != 0:
        return False, "rotator failed: " + (" / ".join(tail) if tail else f"exit {out.returncode}")
    return True, (" / ".join(tail) if tail else "ok")


def render(_shelf: Path) -> None:
    st.header(":material/tune: Settings")
    cfg = load_config()
    tabs = st.tabs([
        ":material/smart_toy: Agents & Models",
        ":material/key: Providers & Keys",
        ":material/settings_suggest: Pipeline & Retries",
        ":material/autorenew: Free Rotation",
        ":material/tune: Export & General",
    ])
    with tabs[0]:
        _agents_tab(cfg)
    with tabs[1]:
        _providers_tab(cfg)
    with tabs[2]:
        _pipeline_tab(cfg)
    with tabs[3]:
        _rotation_tab()
    with tabs[4]:
        _general_tab(cfg)


# ------------------------------------------------------- 1: agents/models ---


@st.cache_data(ttl=600, show_spinner=False)
def _catalog_snapshot() -> dict:
    """Backend model catalog per provider slug.

    Parsed from the Rust backend cache files (`models-<slug>.json`);
    re-read from disk at most every 10 min, sooner via the refresh
    button below. Never touches a provider API from the UI.
    """
    return read_all()


def _catalog_status_row(snapshot: dict) -> None:
    """One-line backend-catalog freshness + live-refresh (disk re-read)."""
    parts = []
    for slug in PROVIDERS:
        cat = snapshot.get(slug)
        if cat is None:
            parts.append(f"{slug}: missing")
        else:
            state = "fresh" if cat.fresh else "stale"
            parts.append(f"{slug}: {len(cat.ids)} models, {state} ({age_label(cat.age_secs)})")
    left, right = st.columns([5, 1], vertical_alignment="bottom")
    with left:
        st.caption("**Backend catalog:** " + " · ".join(parts) +
                   ". Missing/stale falls back to the chain; the UI never calls provider APIs.")
    with right:
        if st.button("Refresh", icon=":material/refresh:", key="agents-catalog-refresh",
                     help="Re-read the backend cache files (no provider API call).",
                     width="stretch"):
            _catalog_snapshot.clear()
            st.rerun()


def _agents_picks_from_state(models: dict) -> dict:
    """Agent picks from widget state (falling back to stored config).

    Model widgets are keyed per provider (`ag-model-{role}-{prov}`) so a
    provider switch yields a fresh cascade; a `CUSTOM_SENTINEL` pick
    resolves through the free-text input. Provider wire values are
    already canonical here; `save_config` applies the shared
    `config_store` normalization on write (single normalization point).
    """
    picks: dict = {}
    for role in ROLES:
        entry = models.get(role)
        if isinstance(entry, str):
            entry = {"model": entry}
        if not isinstance(entry, dict):
            entry = {}
        stored_prov = str(entry.get("provider") or "opencode-go")
        if stored_prov == "openrouter":
            stored_prov = "open-router"
        prov = str(st.session_state.get(f"ag-prov-{role}", stored_prov)).strip() or stored_prov
        stored_model = str(entry.get("model") or "").strip()
        raw = st.session_state.get(f"ag-model-{role}-{prov}", stored_model)
        if raw == CUSTOM_SENTINEL:
            raw = st.session_state.get(f"ag-custom-{role}-{prov}", "")
        picks[role] = (
            prov,
            resolve_pick(str(raw or "")),
            str(st.session_state.get(f"ag-eff-{role}", entry.get("effort") or "off")),
        )
    return picks


def _save_agents(cfg: dict, models: dict, picks: dict) -> None:
    new_models = dict(models)
    for role, (prov, model, eff) in picks.items():
        if role == "repair" and not model:
            new_models.pop(role, None)
            continue
        if not model and role not in new_models:
            continue
        entry = dict(new_models.get(role) or {})
        entry["provider"] = prov
        if model:
            entry["model"] = model
        if eff == "off":
            entry.pop("effort", None)
        else:
            entry["effort"] = eff
        new_models[role] = entry
    try:
        save_config({"models": new_models})
    except OSError as exc:
        st.error(f"save failed: {exc}")
    else:
        st.toast("agents saved", icon=":material/save:")
        st.rerun()


def _agents_tab(cfg: dict) -> None:
    st.caption("Provider, model id and reasoning effort per agent role. "
               "`repair` falls back to `reviewer` when its model id is empty.")
    models = cfg.get("models")
    if not isinstance(models, dict):
        models = {}
    _catalog_status_row(_catalog_snapshot())
    pool, _, _ = _pool_state()
    st.subheader("Agent roles")
    with st.container(border=True):
        for i, role in enumerate(ROLES):
            if i:
                st.divider()
            entry = models.get(role)
            if isinstance(entry, str):
                entry = {"model": entry}
            if not isinstance(entry, dict):
                entry = {}
            stored_model = str(entry.get("model") or "").strip()
            st.markdown(f"**{role}**")
            c1, c2, c3 = st.columns([2, 3, 1.5])
            cur_prov = str(entry.get("provider") or "opencode-go")
            if cur_prov == "openrouter":  # legacy wire value, canonical is open-router
                cur_prov = "open-router"
            opts = PROVIDERS if cur_prov in PROVIDERS else [cur_prov, *PROVIDERS]
            prov = c1.selectbox("Provider", opts,
                                format_func=lambda w: PROVIDER_LABELS.get(w, w),
                                index=_idx(opts, cur_prov), key=f"ag-prov-{role}")
            cat = _catalog_snapshot().get(prov)
            options = build_options(role=role, provider=prov, models_cfg=models,
                                    pool=pool, catalog_ids=cat.ids if cat else [])
            contexts = cat.contexts if cat else {}
            mkey = f"ag-model-{role}-{prov}"
            state_val = st.session_state.get(mkey)
            default = stored_model if stored_model in options else options[0]
            model = c2.selectbox("Model", options,
                                 format_func=lambda o, _c=contexts, _r=role: format_option(o, _c, role=_r),
                                 index=_idx(options, state_val if state_val in options else default),
                                 key=mkey,
                                 help="Type to filter. Fallback chain first, then backend catalog.")
            if model == CUSTOM_SENTINEL:
                ckey = f"ag-custom-{role}-{prov}"
                prefill = stored_model if stored_model and stored_model not in options[:-1] else ""
                c2.text_input("Custom model id", value=st.session_state.get(ckey, prefill),
                              placeholder=MODEL_PLACEHOLDERS.get(prov, ""),
                              key=ckey)
            cur_eff = str(entry.get("effort") or "off")
            c3.selectbox("Effort", EFFORTS, index=_idx(EFFORTS, cur_eff),
                         key=f"ag-eff-{role}")
            if role == "repair":
                st.caption("Auto (follows reviewer) saves `repair` as None (falls back to reviewer).")
    if st.button("Save agents", icon=":material/save:", key="agents-save", type="primary"):
        _save_agents(cfg, models, _agents_picks_from_state(models))


# ------------------------------------------------------ 2: providers/keys ---


def _providers_tab(cfg: dict) -> None:
    st.caption("Only status is shown — secret values never appear on screen. "
               "An empty password field keeps the stored key untouched; "
               "tick the clear checkbox to delete one.")
    for key, label, envs in list(KEY_FIELDS) + list(TEXT_FIELDS):
        stored = bool(cfg.get(key))
        override = env_override(envs)
        if override:
            tone = "Healthy"
            state = f"env override active — `{override}` is set and wins over config.json"
        elif stored:
            tone = "Done"
            state = "stored in config.json — value hidden, saving empty keeps it"
        else:
            tone = "Idle"
            state = "not configured — no env var, nothing in config.json, no opencode.key"
        with st.container(border=True):
            st.markdown(f"**{label}** {ui.status_badge_html(tone)}",
                        unsafe_allow_html=True)
            st.caption(state)
            c_key, c_save = st.columns([5, 1.2], vertical_alignment="bottom")
            pw = c_key.text_input(f"Set {label}", type="password", value="",
                                  key=f"key-set-{key}")
            if c_save.button("Save key", icon=":material/save:", key=f"key-save-{key}",
                             width="stretch"):
                if not pw:
                    st.info("empty — stored key untouched")
                else:
                    try:
                        save_config({key: pw})
                    except OSError as exc:
                        st.error(f"save failed: {exc}")
                    else:
                        st.toast(f"{label} saved", icon=":material/save:")
                        st.rerun()
            c_confirm, c_delete = st.columns([5, 1.2], vertical_alignment="bottom")
            confirm = c_confirm.checkbox(f"Clear {label}", key=f"key-clear-{key}")
            if c_delete.button("Delete key", icon=":material/delete:",
                               key=f"key-del-{key}", width="stretch"):
                if not confirm:
                    st.warning("tick the checkbox first to confirm deletion")
                else:
                    try:
                        clear_config_key(key)
                    except OSError as exc:
                        st.error(f"delete failed: {exc}")
                    else:
                        st.toast(f"{label} cleared", icon=":material/delete:")
                        st.rerun()
    with st.container(border=True):
        st.markdown("**OpenRouter service tier**")
        c_tier, c_save = st.columns([5, 1.2], vertical_alignment="bottom")
        cur = cfg.get("service_tier") or "off"
        tier = c_tier.selectbox("Service tier", SERVICE_TIERS,
                                index=_idx(SERVICE_TIERS, cur),
                                help="flex = cheaper/slower, priority = faster/costlier, "
                                     "off = provider default", key="service-tier")
        if c_save.button("Save tier", icon=":material/save:", key="tier-save",
                         width="stretch"):
            try:
                save_config({"service_tier": None if tier == "off" else tier})
            except OSError as exc:
                st.error(f"save failed: {exc}")
            else:
                st.toast("tier saved", icon=":material/save:")
                st.rerun()


# ------------------------------------------------------ 3: pipeline -------


def _pipeline_tab(cfg: dict) -> None:
    with st.form("pipeline-form"):
        st.subheader("Concurrency & chunking")
        c1, c2 = st.columns(2)
        workers = c1.number_input("Parallel workers", 1, 16,
                                  int(cfg.get("parallel_workers", 4) or 4),
                                  help="`parallel_workers`")
        chunk = c2.number_input("Chunk target tokens", 100, 20000,
                                int(cfg.get("chunk_target_tokens", 1200) or 1200),
                                step=100, help="`chunk_target_tokens`")
        c1, c2 = st.columns(2)
        hard_cap = c1.number_input("Chunk hard-cap tokens", 500, 20000,
                                   int(cfg.get("chunk_hard_cap_tokens", 3400) or 3400),
                                   step=100, help="`chunk_hard_cap_tokens`")
        continuity = c2.number_input("Continuity sentences", 0, 20,
                                     int(cfg.get("continuity_sentences", 3) or 0),
                                     help="`continuity_sentences`")
        st.divider()
        st.subheader("Quality & orchestration")
        c1, c2 = st.columns(2)
        cur_review = str(cfg.get("review_mode") or "guard-fallback")
        review_opts = _options_with_current(REVIEW_MODES, cur_review)
        review = c1.selectbox("Review mode", review_opts,
                              index=_idx(review_opts, cur_review),
                              help="`review_mode`")
        orch = c2.selectbox("Orchestrator mode", ORCH_MODES,
                            index=_idx(ORCH_MODES, str(cfg.get("orchestrator_mode",
                                                              "chapter-pre-sync"))),
                            help="`orchestrator_mode`")
        c1, c2 = st.columns(2)
        prepass = c1.toggle("Prepass extract", value=bool(cfg.get("prepass_extract", False)),
                            help="`prepass_extract`")
        coherence = c2.toggle("Coherence check", value=bool(cfg.get("coherence_check", False)),
                              help="`coherence_check`")
        sys_one = cfg.get("system_one")
        if not isinstance(sys_one, dict):
            sys_one = {}
        c1, c2 = st.columns(2)
        sys_enabled = c1.toggle("System One enabled", value=bool(sys_one.get("enabled", False)),
                                help="Master switch for the System One review gate "
                                     "(`system_one.enabled`).")
        cur_gate = str(sys_one.get("review_gate", "off"))
        gate = c2.selectbox("System One review gate", REVIEW_GATES,
                            index=_idx(REVIEW_GATES, cur_gate),
                            help="`system_one.review_gate` — off = no gate calls, "
                                 "gate = block on fail, standalone = report only")
        st.divider()
        st.subheader("Timeouts & resilience")
        c1, c2 = st.columns(2)
        retry_n = c1.number_input("Retry attempts", 0, 50,
                                  int(cfg.get("retry_attempts", 5) or 0),
                                  help="`retry_attempts`")
        cooldown = c2.number_input("Retry cooldown (s)", 0, 3600,
                                   int(cfg.get("retry_cooldown_secs", 30) or 0),
                                   help="`retry_cooldown_secs`")
        c1, c2 = st.columns(2)
        req_timeout = c1.number_input("Request timeout (s)", 10, 3600,
                                      int(cfg.get("request_timeout_secs", 120) or 0),
                                      help="`request_timeout_secs`")
        first_tok = c2.number_input("First-token timeout (s)", 5, 3600,
                                    int(cfg.get("first_token_timeout_secs", 60) or 0),
                                    help="`first_token_timeout_secs`")
        c1, c2 = st.columns(2)
        stall = c1.number_input("Loop stall threshold (s)", 0, 7200,
                                int(cfg.get("loop_stall_secs", 600) or 0),
                                help="`loop_stall_secs`")
        max_att = c2.number_input("Max attempts", 1, 20,
                                  int(cfg.get("max_attempts", 2) or 0),
                                  help="`max_attempts`")
        c1, _ = st.columns(2)
        max_retrans = c1.number_input("Max chapter retranslates", 0, 20,
                                      int(cfg.get("max_chapter_retranslates", 1) or 0),
                                      help="`max_chapter_retranslates`")
        if st.form_submit_button("Save pipeline", icon=":material/save:", type="primary"):
            patch = {"parallel_workers": int(workers), "chunk_target_tokens": int(chunk),
                     "chunk_hard_cap_tokens": int(hard_cap),
                     "continuity_sentences": int(continuity), "review_mode": review,
                     "orchestrator_mode": orch, "prepass_extract": bool(prepass),
                     "coherence_check": bool(coherence),
                     "retry_attempts": int(retry_n), "retry_cooldown_secs": int(cooldown),
                     "request_timeout_secs": int(req_timeout),
                     "first_token_timeout_secs": int(first_tok),
                     "loop_stall_secs": int(stall), "max_attempts": int(max_att),
                     "max_chapter_retranslates": int(max_retrans),
                     "system_one": {**sys_one, "enabled": bool(sys_enabled),
                                    "review_gate": gate}}
            try:
                save_config(patch)
            except OSError as exc:
                st.error(f"save failed: {exc}")
            else:
                st.toast("pipeline saved", icon=":material/save:")
                st.rerun()


# ------------------------------------------------------ 4: rotation --------


def _rotation_tab() -> None:
    st.caption("Priority list for free-model rotation (top = tried first). "
               "A model whose cooldown is in the future is skipped until it expires.")
    try:
        failover = load_failover_state()
        active = failover.get("active") or {}
        serving = (f"`{active['provider']}:{active.get('model', '?')}`"
                   if isinstance(active, dict) and active.get("provider")
                   else "no failover yet")
        st.caption(f"Serving: {serving} — {failover.get('reason', '—')}")
    except Exception:
        pass
    entries, default_cd, raw = _pool_state()
    budgets = raw.get("daily_budget") if isinstance(raw, dict) else None
    if isinstance(budgets, dict) and budgets:
        st.caption("Daily failover budgets: " + ", ".join(
            f"`{p}`: {b}/day" for p, b in budgets.items()))
    st.subheader("Priority list")
    with st.container(border=True):
        if not entries:
            st.info("pool is empty — add models below")
        for i, e in enumerate(entries):
            cd = e.get("cooldown_until", 0)
            healthy = cd <= time.time()
            state = "Healthy" if healthy else \
                f"Cooldown until {datetime.fromtimestamp(cd).strftime('%Y-%m-%d %H:%M:%S')}"
            icon = ":material/check_circle:" if healthy else ":material/schedule:"
            c_info, c_up, c_dn, c_rm, c_rs = st.columns(
                [6, 1, 1, 1, 1], vertical_alignment="center", gap="small")
            with c_info:
                st.markdown(f"{icon} `{e.get('provider', '?')}:{e.get('model', '?')}` — {state}")
                if e.get("last_error"):
                    err_line = (str(e["last_error"]).splitlines() or [""])[0][:100]
                    st.caption(err_line, help=str(e["last_error"])[:500])
            if c_up.button("", icon=":material/arrow_upward:", key=f"pool-up-{i}",
                           disabled=i == 0, help="Move up", width="stretch"):
                entries[i - 1], entries[i] = entries[i], entries[i - 1]
                _persist_pool(entries, default_cd, raw)
            if c_dn.button("", icon=":material/arrow_downward:", key=f"pool-dn-{i}",
                           disabled=i == len(entries) - 1, help="Move down",
                           width="stretch"):
                entries[i + 1], entries[i] = entries[i], entries[i + 1]
                _persist_pool(entries, default_cd, raw)
            if c_rm.button("", icon=":material/delete:", key=f"pool-rm-{i}",
                           help="Remove from pool", width="stretch"):
                entries.pop(i)
                _persist_pool(entries, default_cd, raw)
            if c_rs.button("", icon=":material/restart_alt:", key=f"pool-rs-{i}",
                           help="Clear cooldown for this model", width="stretch"):
                entries[i]["cooldown_until"] = 0
                entries[i]["last_error"] = ""
                _persist_pool(entries, default_cd, raw)
    st.subheader("Add model")
    with st.container(border=True):
        c1, c2, c3, c4 = st.columns([2, 3, 2, 1.2], vertical_alignment="bottom")
        prov = c1.selectbox("Provider", PROVIDERS,
                            format_func=lambda w: PROVIDER_LABELS.get(w, w),
                            key="pool-add-prov")
        model = c2.text_input("Model ID", placeholder=MODEL_PLACEHOLDERS.get(prov, ""),
                              key="pool-add-model")
        c3.number_input("Cooldown (min)", 0, 10080, 120, step=10, key="pool-add-min")
        if c4.button("Add to pool", icon=":material/add:", key="pool-add",
                     width="stretch"):
            if not model.strip():
                st.warning("model id is empty")
            else:
                entries.append({"provider": prov, "model": model.strip(),
                                "cooldown_until": 0, "last_error": ""})
                _persist_pool(entries, default_cd, raw)
    st.subheader("Cooldown & rotator")
    with st.container(border=True):
        c_cd, c_save = st.columns([5, 1.2], vertical_alignment="bottom")
        new_cd = c_cd.number_input("Default cooldown (s)", 0, 86400,
                                   int(default_cd or 0), step=60,
                                   key="pool-default-cd",
                                   help="`default_cooldown_secs`")
        if c_save.button("Save default", icon=":material/save:", key="pool-cd-save",
                         width="stretch"):
            _persist_pool(entries, int(new_cd), raw)
        a1, a2, a3 = st.columns(3, gap="small")
        if a1.button("Probe active model", icon=":material/network_check:", key="pool-probe",
                     width="stretch"):
            ok, msg = _run_rotator(["--probe", "status"])
            if ok:
                st.toast(msg, icon=":material/network_check:")
            else:
                st.warning(msg)
            st.rerun()
        if a2.button("Rotate next now", icon=":material/skip_next:", key="pool-rotate",
                     width="stretch"):
            ok, msg = _run_rotator(["rotate-next"])
            if ok:
                st.toast(msg, icon=":material/skip_next:")
            else:
                st.warning(msg)
            st.rerun()
        if a3.button("Reset cooldowns", icon=":material/restart_alt:", key="pool-reset",
                     width="stretch"):
            ok, msg = _run_rotator(["reset-cooldowns"])
            if ok:
                st.toast(msg, icon=":material/restart_alt:")
            else:
                st.warning(msg)
            st.rerun()


def _persist_pool(entries: list, default_cd: int, raw: dict) -> None:
    meta = {k: v for k, v in raw.items() if k not in ("pool", "models")} if raw else {}
    meta["default_cooldown_secs"] = int(default_cd)
    try:
        save_pool(entries, meta)
    except OSError as exc:
        st.error(f"save failed: {exc}")
    else:
        st.toast("pool saved", icon=":material/save:")
        st.rerun()


def _doctor_block() -> None:
    """Compact `shoya doctor` runner: click-to-run, output in an expander.

    Zero idle overhead — the binary runs only on button click, the result
    is cached in session state across reruns."""
    if st.button("Run diagnostics (shoya doctor)",
                 icon=":material/health_and_safety:", key="gen-doctor"):
        cands = [shutil.which("shoya"), shutil.which("honya"),
                 str(Path(__file__).resolve().parents[2]
                     / "target" / "release" / "shoya"),
                 str(Path(__file__).resolve().parents[2]
                     / "target" / "debug" / "shoya")]
        exe = next((c for c in cands
                    if c and (shutil.which(c) is not None or Path(c).is_file())),
                   None)
        if exe is None:
            st.session_state["_doctor_out"] = (False, "shoya binary not found")
        else:
            try:
                out = subprocess.run([exe, "doctor"], capture_output=True,
                                     text=True, timeout=60)
                body = (out.stdout or "") + (
                    f"\n{out.stderr}" if out.stderr else "")
                st.session_state["_doctor_out"] = (
                    out.returncode == 0, body.strip() or "(no output)")
            except OSError as exc:
                st.session_state["_doctor_out"] = (False, f"doctor failed: {exc}")
            except subprocess.TimeoutExpired:
                st.session_state["_doctor_out"] = (False, "doctor timed out")
        st.rerun()
    res = st.session_state.get("_doctor_out")
    if res is not None:
        ok, body = res
        (st.success if ok else st.warning)(
            "diagnostics passed" if ok else "diagnostics found issues")
        cfg = load_config()
        have = [k for k, _lbl, envs in KEY_FIELDS
                if cfg.get(k) or env_override(envs)]
        c_state, c_count = st.columns([1, 4], vertical_alignment="center")
        with c_state:
            ui.render_status_badge(
                "Healthy" if len(have) == len(KEY_FIELDS)
                else ("NeedsReview" if have else "Idle"))
        with c_count:
            st.caption(f"{len(have)}/{len(KEY_FIELDS)} keys configured")
        with st.expander("Diagnostics output (system / config / keys)",
                         icon=":material/visibility:", expanded=not ok):
            st.code(body, language="text")


# ------------------------------------------------------ 5: general --------


def _general_tab(cfg: dict) -> None:
    with st.form("general-form"):
        st.subheader("Export & language defaults")
        c1, c2 = st.columns(2)
        bilingual = c1.toggle("Bilingual EPUB",
                              value=bool(cfg.get("bilingual_epub", False)),
                              help="`bilingual_epub` — include the source text "
                                   "alongside the translation")
        lang = c2.selectbox("Preferred language", LANGUAGES,
                            index=_idx(LANGUAGES, str(cfg.get("preferred_language",
                                                             "english"))),
                            help="`preferred_language` — default target language "
                                 "for new projects")
        if st.form_submit_button("Save general", icon=":material/save:", type="primary"):
            try:
                save_config({"bilingual_epub": bool(bilingual),
                             "preferred_language": lang})
            except OSError as exc:
                st.error(f"save failed: {exc}")
            else:
                st.toast("general saved", icon=":material/save:")
                st.rerun()
    st.subheader("Diagnostics")
    _doctor_block()
    with st.expander("Read-only JSON inspector (keys masked)",
                     icon=":material/visibility:"):
        st.markdown("**config.json**")
        st.json(redacted_view(load_config()))
        st.markdown("**free_models.json**")
        st.json(load_pool_raw())
