"""Backend model catalog reader (shared with the Rust TUI).

Reads the per-provider cache files the Rust backend writes (`llm::models`):
``$XDG_CACHE_HOME/honya/models-<slug>.json`` (else ``~/.cache/honya``),
envelope ``{provider, fetched_at_unix_secs, models: [{id, label?, context?}]}``,
TTL 24 h. Whoever fetches first (TUI/backend) supplies both UIs; this module
never touches the network — a missing or stale cache simply yields fewer
options via the fallback chain, never an error.
"""

from __future__ import annotations

import json
import os
import time
from dataclasses import dataclass, field
from pathlib import Path

#: Mirror of `llm::models::CACHE_TTL_SECS` (24 h display freshness).
CACHE_TTL_SECS = 24 * 3600

#: Canonical wire values, mirror of Rust `provider_slug`.
PROVIDER_SLUGS = ("opencode-go", "open-router", "tokenrouter", "google", "cloudflare")

#: Mirror of Rust `Provider::default_model`.
DEFAULT_MODELS = {
    "opencode-go": "deepseek-v3.2",
    "open-router": "google/gemini-3.5-flash",
    "tokenrouter": "google/gemini-3.5-flash",
    "google": "gemini-3.5-flash",
    "cloudflare": "@cf/meta/llama-3.1-8b-instruct",
}

#: Last selectbox option; choosing it reveals a free-text input.
CUSTOM_SENTINEL = "\u270e Eigene ID \u2026"

#: `repair` value meaning "fall back to reviewer" (saved as missing/empty).
REPAIR_AUTO = ""
REPAIR_AUTO_LABEL = "Auto (folgt reviewer)"


@dataclass
class ProviderCatalog:
    """One parsed backend cache file (plain data, picklable for st.cache_data)."""

    slug: str
    ids: list = field(default_factory=list)
    labels: dict = field(default_factory=dict)
    contexts: dict = field(default_factory=dict)
    fetched_at_unix_secs: int = 0
    fresh: bool = False
    age_secs: int = 0


def cache_dir() -> Path:
    """Mirror of Rust `llm::models::cache_dir` (keep identical)."""
    xdg = os.environ.get("XDG_CACHE_HOME")
    if xdg and Path(xdg).is_absolute():
        return Path(xdg) / "honya"
    if os.name == "nt":
        local = os.environ.get("LOCALAPPDATA")
        if local:
            return Path(local) / "honya" / "cache"
    return Path.home() / ".cache" / "honya"


def read_provider(slug: str, *, dir: Path | None = None,
                  now: float | None = None) -> ProviderCatalog | None:
    """Parse `models-<slug>.json`; `None` when missing, corrupt or empty."""
    path = (dir or cache_dir()) / f"models-{slug}.json"
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(raw, dict):
        return None
    items = raw.get("models")
    if not isinstance(items, list):
        return None
    ids: list = []
    labels: dict = {}
    contexts: dict = {}
    for it in items:
        if isinstance(it, str):
            mid = it.strip()
            if mid:
                ids.append(mid)
        elif isinstance(it, dict):
            mid = str(it.get("id") or "").strip()
            if not mid:
                continue
            ids.append(mid)
            label = str(it.get("label") or "").strip()
            if label and label != mid:
                labels[mid] = label
            try:
                ctx = int(it.get("context")) if it.get("context") is not None else 0
            except (TypeError, ValueError):
                ctx = 0
            if ctx > 0:
                contexts[mid] = ctx
    if not ids:
        return None
    try:
        fetched = int(raw.get("fetched_at_unix_secs") or 0)
    except (TypeError, ValueError):
        fetched = 0
    now_s = int(now if now is not None else time.time())
    age = max(0, now_s - fetched) if fetched else -1
    fresh = 0 < age < CACHE_TTL_SECS if fetched else False
    return ProviderCatalog(slug=slug, ids=ids, labels=labels, contexts=contexts,
                           fetched_at_unix_secs=fetched, fresh=fresh, age_secs=age)


def read_all(*, dir: Path | None = None, now: float | None = None) -> dict:
    """`{slug: ProviderCatalog}` for every readable backend cache file."""
    out = {}
    for slug in PROVIDER_SLUGS:
        cat = read_provider(slug, dir=dir, now=now)
        if cat is not None:
            out[slug] = cat
    return out


def _role_model(models_cfg: dict, role: str) -> str:
    entry = models_cfg.get(role)
    if isinstance(entry, str):
        return entry.strip()
    if isinstance(entry, dict):
        return str(entry.get("model") or "").strip()
    return ""


def build_options(*, role: str, provider: str, models_cfg: dict,
                  pool: list | None = None,
                  catalog_ids: list | None = None,
                  custom_sentinel: str = CUSTOM_SENTINEL) -> list:
    """Fallback chain for one role, deduplicated, current value always first.

    1. stored config value of the role (never silently replaced),
    2. `provider_models[provider]` (last active id of this provider),
    3. provider default model,
    4. distinct ids of the other roles on the same provider,
    5. pool entries with a matching provider,
    6. backend catalog ids for the provider (when fetched).
    `repair` additionally offers `""` ("Auto") first.
    """
    chain: list = [_role_model(models_cfg, role)]
    pm = models_cfg.get("provider_models")
    if isinstance(pm, dict):
        chain.append(str(pm.get(provider) or "").strip())
    chain.append(DEFAULT_MODELS.get(provider, ""))
    for other, entry in models_cfg.items():
        if other in ("provider_models", role):
            continue
        if isinstance(entry, dict) and str(entry.get("provider") or "") == provider:
            chain.append(str(entry.get("model") or "").strip())
    for pe in pool or []:
        if isinstance(pe, dict) and str(pe.get("provider") or "") == provider:
            chain.append(str(pe.get("model") or "").strip())
    chain.extend(catalog_ids or [])
    seen: set = set()
    out: list = []
    for mid in chain:
        if not mid or mid in seen:
            continue
        seen.add(mid)
        out.append(mid)
    if role == "repair":
        out.insert(0, REPAIR_AUTO)
    out.append(custom_sentinel)
    return out


def resolve_pick(value: str, custom_text: str = "",
                 custom_sentinel: str = CUSTOM_SENTINEL) -> str:
    """Map a selectbox value to the model id to save."""
    if value == custom_sentinel:
        return (custom_text or "").strip()
    return (value or "").strip()


def format_option(option: str, contexts: dict | None = None, *,
                  role: str = "") -> str:
    """Selectbox label: id plus context-window badge when the catalog knows it."""
    if option == CUSTOM_SENTINEL:
        return option
    if option == REPAIR_AUTO and role == "repair":
        return REPAIR_AUTO_LABEL
    if not contexts:
        return option
    ctx = contexts.get(option)
    if not ctx:
        return option
    return f"{option} \u00b7 ctx {ctx // 1000}k" if ctx >= 1000 else f"{option} \u00b7 ctx {ctx}"


def age_label(age_secs: int) -> str:
    """`5400` -> `"2 h"`; `-1` (unknown fetch time) -> `"?"`."""
    if age_secs < 0:
        return "?"
    if age_secs < 90:
        return f"{age_secs} s"
    mins = age_secs // 60
    if mins < 90:
        return f"{mins} min"
    hours = mins // 60
    if hours < 48:
        return f"{hours} h"
    return f"{hours // 24} d"
