import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  CUSTOM_SENTINEL,
  buildModelOptions,
  catalogAgeLabel,
  catalogCountLabel,
  formatModelOption,
  keyStatusLabel,
  normalizeProvider,
  providerOptions,
  resolveModelPick,
  storedLanguage,
  stripAnsi,
  validatePipeline,
  withCurrent,
} from "../src/settingsModel.ts";
import type { PipelineView, RoleView } from "../src/api.ts";

function role(overrides: Partial<RoleView> = {}): RoleView {
  return {
    role: "translator",
    present: true,
    provider: "opencode-go",
    model: "deepseek-v3.2",
    effort: "off",
    provider_models: {},
    ...overrides,
  };
}

describe("normalizeProvider / providerOptions", () => {
  it("maps the legacy openrouter slug", () => {
    assert.equal(normalizeProvider("openrouter"), "open-router");
    assert.equal(providerOptions("openrouter").includes("open-router"), true);
    assert.equal(providerOptions("openrouter").includes("openrouter"), false);
  });

  it("preserves an unknown current provider first", () => {
    assert.equal(providerOptions("custom-cloud")[0], "custom-cloud");
    assert.equal(withCurrent(["a", "b"], "a").join(","), "a,b");
    assert.equal(withCurrent(["a", "b"], "z").join(","), "z,a,b");
  });
});

describe("stripAnsi", () => {
  it("removes CSI escapes from doctor output", () => {
    const esc = String.fromCharCode(27);
    assert.equal(stripAnsi(`${esc}[?u${esc}[cshoya 0.15.0`), "shoya 0.15.0");
    assert.equal(stripAnsi("plain text"), "plain text");
  });
});

describe("buildModelOptions fallback chain", () => {
  it("orders stored > provider_models > default > peers > catalog, sentinel last", () => {
    const roles = [
      role({ role: "translator", model: "stored-m", provider_models: { "opencode-go": "pm-m" } }),
      role({ role: "reviewer", provider: "opencode-go", model: "peer-m" }),
      role({ role: "orchestrator", provider: "google", model: "other-m" }),
    ];
    const options = buildModelOptions({ role: "translator", provider: "opencode-go", roles, catalogIds: ["cat-m", "stored-m"] });
    assert.deepEqual(options, ["stored-m", "pm-m", "deepseek-v3.2", "peer-m", "cat-m", CUSTOM_SENTINEL]);
  });

  it("repair offers Auto first", () => {
    const options = buildModelOptions({ role: "repair", provider: "opencode-go", roles: [role({ role: "repair", model: "" })], catalogIds: [] });
    assert.equal(options[0], "");
    assert.equal(options[options.length - 1], CUSTOM_SENTINEL);
  });

  it("resolveModelPick uses custom text only for the sentinel", () => {
    assert.equal(resolveModelPick(CUSTOM_SENTINEL, "  my/model "), "my/model");
    assert.equal(resolveModelPick("cat-m", "ignored"), "cat-m");
  });

  it("formatModelOption labels auto repair and contexts", () => {
    assert.equal(formatModelOption("", {}, "repair"), "Auto (folgt reviewer)");
    assert.equal(formatModelOption("m1", { m1: 128000 }), "m1 · ctx 128k");
    assert.equal(formatModelOption("m1", { m1: 512 }), "m1 · ctx 512");
    assert.equal(formatModelOption("m1", {}), "m1");
  });
});

describe("storedLanguage", () => {
  it("maps short codes and passes long forms through", () => {
    assert.equal(storedLanguage("de"), "german");
    assert.equal(storedLanguage("TH"), "thai");
    assert.equal(storedLanguage("english"), "english");
    assert.equal(storedLanguage(undefined), "german");
  });

  it("preserves unknown values untouched", () => {
    assert.equal(storedLanguage("klingon"), "klingon");
  });
});

function pipeline(overrides: Partial<PipelineView> = {}): PipelineView {
  return {
    parallel_workers: 4,
    chunk_target_tokens: 1200,
    chunk_hard_cap_tokens: 3400,
    continuity_sentences: 3,
    review_mode: "guard-fallback",
    orchestrator_mode: "chapter-pre-sync",
    prepass_extract: false,
    coherence_check: false,
    retry_attempts: 5,
    retry_cooldown_secs: 30,
    request_timeout_secs: 120,
    first_token_timeout_secs: 60,
    loop_stall_secs: 600,
    max_attempts: 2,
    max_chapter_retranslates: 1,
    system_one_enabled: false,
    system_one_review_gate: "off",
    ...overrides,
  };
}

describe("validatePipeline", () => {
  it("accepts the defaults", () => {
    assert.deepEqual(validatePipeline(pipeline()), []);
  });

  it("flags out-of-range numbers with the widget ranges", () => {
    assert.deepEqual(validatePipeline(pipeline({ parallel_workers: 99 })), ["Parallel workers: 99 outside 1–16"]);
    assert.match(validatePipeline(pipeline({ chunk_target_tokens: 50 }))[0], /outside 100–20000/);
  });
});

describe("keyStatusLabel", () => {
  it("prefers env override over stored", () => {
    assert.equal(keyStatusLabel({ field: "x", label: "X", stored: true, env_override: "X_KEY" }), "env override");
    assert.equal(keyStatusLabel({ field: "x", label: "X", stored: true }), "stored");
    assert.equal(keyStatusLabel({ field: "x", label: "X", stored: false }), "not configured");
  });
});

describe("catalog labels", () => {
  it("renders the -1 no-timestamp sentinel honestly, never as an age", () => {
    assert.equal(catalogAgeLabel(-1), "no timestamp");
    assert.equal(catalogAgeLabel(42), "42s old");
    assert.equal(catalogAgeLabel(0), "0s old");
  });

  it("pluralizes the model count and labels a missing cache", () => {
    assert.equal(catalogCountLabel(null), "no cache");
    assert.equal(catalogCountLabel(1), "1 model");
    assert.equal(catalogCountLabel(5), "5 models");
  });
});
