"""Load / merge / atomically save `config.json` and `free_models.json`.

All writes are read -> merge -> temp-file -> flush -> fsync -> rename, so a
crash never leaves a half-written config behind. `config.json` is always
`chmod 0600` after writing (keys live in it); unknown pre-existing fields are
preserved on every save.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

from .fs import atomic_write_text, config_paths, honya_config_dir

SECRET_HINTS = ("key", "token", "secret", "auth")


def _fresh_json(path: Path):
    """Uncached parse: cached readers go stale when two saves land in one
    mtime tick, and a stale read here would clobber the file on merge."""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data

#: (config key, label, env vars that override it) for the Providers tab.
KEY_FIELDS: tuple[tuple[str, str, tuple[str, ...]], ...] = (
    ("api_key", "OpenRouter API key", ("HONYA_API_KEY", "OPENROUTER_API_KEY")),
    ("tokenrouter_api_key", "Tokenrouter API key",
     ("HONYA_TOKENROUTER_API_KEY", "TOKENROUTER_API_KEY")),
    ("opencode_api_key", "OpenCodeGo API key",
     ("HONYA_OPENCODE_API_KEY", "OPENCODE_API_KEY")),
    ("google_api_key", "Google Gemini API key",
     ("HONYA_GOOGLE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY")),
    ("cloudflare_api_token", "Cloudflare API token",
     ("HONYA_CLOUDFLARE_API_TOKEN", "CLOUDFLARE_API_TOKEN",
      "CLOUDFLARE_API_KEY", "CF_API_TOKEN")),
    ("typesafe_api_key", "TypeSafe API key (System One gate)",
     ("HONYA_TYPESAFE_API_KEY", "TYPESAFE_API_KEY")),
)

#: (config key, label, env vars) for plain-text provider settings.
TEXT_FIELDS: tuple[tuple[str, str, tuple[str, ...]], ...] = (
    ("cloudflare_account_id", "Cloudflare account id",
     ("HONYA_CLOUDFLARE_ACCOUNT_ID", "CLOUDFLARE_ACCOUNT_ID", "CF_ACCOUNT_ID")),
)


def load_config() -> dict:
    """Parse `config.json`; `{}` when missing or corrupt (never raises)."""
    cfg_path, _, _ = config_paths()
    data = _fresh_json(cfg_path)
    return data if isinstance(data, dict) else {}


def save_config(patch: dict) -> None:
    """Merge `patch` over the on-disk config and write it back atomically.

    Unknown pre-existing fields are preserved. File mode is forced to 0600.
    """
    cfg_path, _, _ = config_paths()
    current = load_config()
    current.update(patch)
    atomic_write_text(cfg_path, json.dumps(current, indent=2, ensure_ascii=False) + "\n")
    try:
        os.chmod(cfg_path, 0o600)
    except OSError:
        pass


def clear_config_key(key: str) -> None:
    """Remove one persisted secret (explicit clear action only)."""
    cfg_path, _, _ = config_paths()
    current = load_config()
    if key in current:
        del current[key]
        atomic_write_text(cfg_path, json.dumps(current, indent=2, ensure_ascii=False) + "\n")
        try:
            os.chmod(cfg_path, 0o600)
        except OSError:
            pass


def load_pool_raw() -> dict | list:
    """Parse `free_models.json` verbatim; `{}` when missing or corrupt."""
    _, free_path, _ = config_paths()
    data = _fresh_json(free_path)
    return data if isinstance(data, (dict, list)) else {}


def pool_entries(raw: dict | list) -> tuple[list[dict], dict]:
    """Normalize the pool file to `(entries, meta)`.

    Supports the rotator shape (`{"pool": [...], "default_cooldown_secs"}`),
    the legacy shapes (`[...]` / `{"models": [...]}`), and bare id strings.
    """
    meta: dict = {}
    items: list = []
    if isinstance(raw, dict):
        meta = {k: v for k, v in raw.items() if k != "pool" and k != "models"}
        items = raw.get("pool", raw.get("models", [])) or []
    elif isinstance(raw, list):
        items = raw
    entries: list[dict] = []
    for it in items:
        if isinstance(it, dict):
            entries.append({
                "provider": str(it.get("provider", "") or ""),
                "model": str(it.get("model", "") or it.get("id", "") or ""),
                "cooldown_until": it.get("cooldown_until", 0) or 0,
                "last_error": str(it.get("last_error", "") or ""),
            })
        elif isinstance(it, str) and it.strip():
            entries.append({"provider": "", "model": it.strip(),
                            "cooldown_until": 0, "last_error": ""})
    return entries, meta


def save_pool(entries: list[dict], meta: dict) -> None:
    """Write the pool back, preserving non-pool keys (e.g. `role_map`)."""
    _, free_path, _ = config_paths()
    payload = dict(meta)
    payload["pool"] = [
        {"provider": e.get("provider", ""), "model": e.get("model", ""),
         "cooldown_until": e.get("cooldown_until", 0) or 0,
         "last_error": e.get("last_error", "") or ""}
        for e in entries if (e.get("model") or "").strip()
    ]
    atomic_write_text(free_path, json.dumps(payload, indent=2, ensure_ascii=False) + "\n")


def is_secret_key(key: str) -> bool:
    low = key.lower()
    return any(hint in low for hint in SECRET_HINTS)


def redacted_view(cfg: dict) -> dict:
    """Copy of `cfg` with every secret-looking value masked (read-only UI)."""
    return {k: ("••• hidden" if is_secret_key(k) and v else v)
            for k, v in cfg.items()}


def env_override(vars: tuple[str, ...]) -> str:
    """Name of the first set env var, or `""`."""
    for var in vars:
        if os.environ.get(var):
            return var
    return ""


def opencode_key_file() -> Path:
    return honya_config_dir() / "opencode.key"
