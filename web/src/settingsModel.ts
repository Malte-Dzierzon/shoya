// Pure Settings derivations — mirrors `web_ui` (Streamlit) widget logic:
// `views/settings.py` + `components/model_catalog.py`. No Solid/DOM here.
import type { KeyView, PipelineView, RoleView } from "./api.ts";

export const EFFORTS = ["off", "minimal", "low", "medium", "high", "xhigh"];
export const REVIEW_MODES = ["guard-fallback", "always", "selective"];
export const ORCH_MODES = ["chapter-pre-sync", "per-chunk"];
export const REVIEW_GATES = ["off", "gate", "standalone"];
export const SERVICE_TIERS = ["off", "flex", "priority"];

export const PROVIDERS = ["opencode-go", "open-router", "tokenrouter", "google", "cloudflare"];

export const DEFAULT_MODELS: Record<string, string> = {
  "opencode-go": "deepseek-v3.2",
  "open-router": "google/gemini-3.5-flash",
  tokenrouter: "google/gemini-3.5-flash",
  google: "gemini-3.5-flash",
  cloudflare: "@cf/meta/llama-3.1-8b-instruct",
};

/** Last model-select option; choosing it reveals the free-text custom id. */
export const CUSTOM_SENTINEL = "✎ Eigene ID …";

/** `repair` value meaning "fall back to reviewer" (saved as empty). */
export const REPAIR_AUTO = "";

export const LANGUAGES = ["german", "english", "french", "japanese", "chinese", "korean", "thai"];

/** Rust short codes -> legacy long forms (`_stored_language` mirror). */
export const LANGUAGE_CODES: Record<string, string> = {
  de: "german",
  en: "english",
  fr: "french",
  ja: "japanese",
  zh: "chinese",
  ko: "korean",
  th: "thai",
};

/** Legacy wire slug -> canonical (`openrouter` is still seen in old files). */
export function normalizeProvider(slug: string): string {
  return slug === "openrouter" ? "open-router" : slug;
}

/** Options with an unknown stored value preserved first (`_options_with_current`). */
export function withCurrent(options: readonly string[], value: string): string[] {
  return options.includes(value) ? [...options] : [value, ...options];
}

/** Provider select options: canonical list, unknown current provider first. */
export function providerOptions(current: string): string[] {
  return withCurrent(PROVIDERS, normalizeProvider(current));
}

/**
 * Fallback chain for one role's model select (`build_options` mirror):
 * stored role model → `provider_models[provider]` → provider default →
 * other roles on the same provider → catalog ids. Deduplicated,
 * current value first; `repair` offers Auto first; custom sentinel last.
 */
export function buildModelOptions(args: {
  role: string;
  provider: string;
  roles: RoleView[];
  catalogIds: string[];
}): string[] {
  const { role, provider, roles, catalogIds } = args;
  const mine = roles.find((r) => r.role === role);
  const chain: string[] = [
    mine?.model ?? "",
    mine?.provider_models?.[provider] ?? "",
    DEFAULT_MODELS[provider] ?? "",
  ];
  for (const other of roles) {
    if (other.role === role) continue;
    if (normalizeProvider(other.provider) === provider) chain.push(other.model);
  }
  chain.push(...catalogIds);
  const seen = new Set<string>();
  const out: string[] = [];
  for (const id of chain) {
    if (!id || seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  if (role === "repair") out.unshift(REPAIR_AUTO);
  out.push(CUSTOM_SENTINEL);
  return out;
}

/** Map a select pick to the model id to save (`resolve_pick` mirror). */
export function resolveModelPick(pick: string, customText: string): string {
  return (pick === CUSTOM_SENTINEL ? customText : pick).trim();
}

/** Display label for a model option (`format_option` mirror). */
export function formatModelOption(option: string, contexts: Record<string, number>, role = ""): string {
  if (role === "repair" && option === REPAIR_AUTO) return "Auto (folgt reviewer)";
  const ctx = contexts[option];
  if (ctx !== undefined && ctx >= 1000) return `${option} · ctx ${Math.floor(ctx / 1000)}k`;
  if (ctx !== undefined) return `${option} · ctx ${ctx}`;
  return option;
}

/**
 * `preferred_language` as a `LANGUAGES` entry (`_stored_language` mirror):
 * short codes map to long forms; long forms pass (lowercased); anything
 * else is preserved untouched so the select can keep it via `withCurrent`.
 */
export function storedLanguage(raw: string | undefined): string {
  const value = (raw ?? "german").trim();
  const low = value.toLowerCase();
  if (low in LANGUAGE_CODES) return LANGUAGE_CODES[low];
  return low in LANGUAGES ? low : value;
}

export interface PipelineFieldSpec {
  key: keyof PipelineView;
  label: string;
  min: number;
  max: number;
  step: number;
}

/** Number-widget ranges, identical to the Streamlit pipeline tab. */
export const PIPELINE_FIELDS: PipelineFieldSpec[] = [
  { key: "parallel_workers", label: "Parallel workers", min: 1, max: 16, step: 1 },
  { key: "chunk_target_tokens", label: "Chunk target tokens", min: 100, max: 20000, step: 100 },
  { key: "chunk_hard_cap_tokens", label: "Chunk hard-cap tokens", min: 500, max: 20000, step: 100 },
  { key: "continuity_sentences", label: "Continuity sentences", min: 0, max: 20, step: 1 },
  { key: "retry_attempts", label: "Retry attempts", min: 0, max: 50, step: 1 },
  { key: "retry_cooldown_secs", label: "Retry cooldown (s)", min: 0, max: 3600, step: 1 },
  { key: "request_timeout_secs", label: "Request timeout (s)", min: 10, max: 3600, step: 1 },
  { key: "first_token_timeout_secs", label: "First-token timeout (s)", min: 5, max: 3600, step: 1 },
  { key: "loop_stall_secs", label: "Loop stall threshold (s)", min: 0, max: 7200, step: 1 },
  { key: "max_attempts", label: "Max attempts", min: 1, max: 20, step: 1 },
  { key: "max_chapter_retranslates", label: "Max chapter retranslates", min: 0, max: 20, step: 1 },
];

/** Client-side range errors (the backend re-validates with 400). */
export function validatePipeline(pipeline: PipelineView): string[] {
  const errors: string[] = [];
  for (const spec of PIPELINE_FIELDS) {
    const value = pipeline[spec.key];
    if (typeof value !== "number" || Number.isNaN(value)) {
      errors.push(`${spec.label}: not a number`);
    } else if (value < spec.min || value > spec.max) {
      errors.push(`${spec.label}: ${value} outside ${spec.min}–${spec.max}`);
    }
  }
  return errors;
}

export type KeyStatus = "env" | "stored" | "missing";

/** Key status precedence: env override > stored > not configured. */
export function keyStatus(key: KeyView): KeyStatus {
  if (key.env_override) return "env";
  return key.stored ? "stored" : "missing";
}

export function keyStatusLabel(key: KeyView): string {
  switch (keyStatus(key)) {
    case "env":
      return "env override";
    case "stored":
      return "stored";
    default:
      return "not configured";
  }
}

/** Catalog count label; `null` = no cache on disk (producer `CatalogStatus.count`). */
export function catalogCountLabel(count: number | null): string {
  return count === null ? "no cache" : `${count} model${count === 1 ? "" : "s"}`;
}

/**
 * Catalog age label. The producer encodes "no fetch timestamp" (missing
 * cache or a cache file with `fetched_at_unix_secs == 0`, see
 * `catalog_status` in `src/web/settings.rs`) as `age_secs = -1`; clock
 * skew can also go negative. Never render those as a literal "-1s old".
 */
export function catalogAgeLabel(ageSecs: number): string {
  return ageSecs >= 0 ? `${ageSecs}s old` : "no timestamp";
}

/** Strip ANSI/VT escapes (doctor output carries terminal probe bytes). */
export function stripAnsi(text: string): string {
  return text.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]|\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)|\u001b[@-Z\\-_]/g, "");
}
