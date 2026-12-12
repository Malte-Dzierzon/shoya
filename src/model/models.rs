//! Provider, effort and model-set types (from model.rs; unchanged).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Neighbour of `value` in `all`, wrapping at both ends. A value missing from
/// the table cycles from the first entry.
pub(super) fn cycle_in<E: PartialEq + Copy>(all: &[E], value: E, forward: bool) -> E {
    let len = all.len();
    let idx = all.iter().position(|e| *e == value).unwrap_or(0);
    let next = if forward {
        (idx + 1) % len
    } else {
        (idx + len - 1) % len
    };
    all[next]
}

/// LLM provider an agent routes to. OpenRouter, Tokenrouter, OpenCodeGo, and
/// Cloudflare Workers AI share the chat/completions client; Google uses the
/// Gemini Interactions API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    /// Canonical wire name `open-router`. Aliases: `openrouter` (legacy
    /// value written by older Streamlit/Rotator paths) and `codex` (provider
    /// removed in de61d23; configs naming it migrate to OpenRouter instead
    /// of failing the whole config parse).
    #[default]
    #[serde(rename = "open-router", alias = "openrouter", alias = "codex")]
    OpenRouter,
    Tokenrouter,
    Google,
    Cloudflare,
    /// opencode.ai Zen Go (OpenAI-compatible). The serde name is pinned:
    /// kebab-case would render `OpenCodeGo` as `open-code-go`.
    #[serde(rename = "opencode-go")]
    OpenCodeGo,
}

impl Provider {
    pub const ALL: [Self; 5] = [
        Provider::OpenRouter,
        Provider::Tokenrouter,
        Provider::Google,
        Provider::Cloudflare,
        Provider::OpenCodeGo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Provider::OpenRouter => "OpenRouter",
            Provider::Tokenrouter => "Tokenrouter",
            Provider::Google => "Google",
            Provider::Cloudflare => "Cloudflare",
            Provider::OpenCodeGo => "OpenCodeGo",
        }
    }

    pub fn cycled(self, forward: bool) -> Self {
        cycle_in(&Self::ALL, self, forward)
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Provider::OpenRouter | Provider::Tokenrouter => "google/gemini-3.5-flash",
            // Zen Go marketplace id; `glm-5` is the fallback if unavailable.
            Provider::OpenCodeGo => "deepseek-v3.2",
            Provider::Google => "gemini-3.5-flash",
            Provider::Cloudflare => "@cf/meta/llama-3.1-8b-instruct",
        }
    }
}

/// Reasoning effort for a reasoning-capable model. Stored as `Option` on an
/// [`AgentModel`]: `None` omits the `reasoning` param; `Some(_)` sends the effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

impl Effort {
    pub const ALL: [Self; 5] = [
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::Xhigh,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
        }
    }

    /// Short label for the Settings line (`Off` when unset).
    pub fn label(this: Option<Self>) -> &'static str {
        match this {
            None => "Off",
            Some(e) => e.as_str(),
        }
    }

    /// Google thinking level for this effort: the Gemini domain has no
    /// `xhigh`, so it folds onto `high` here — the one place the mapping lives.
    pub fn google_thinking_level(self) -> &'static str {
        match self {
            Effort::Xhigh => "high",
            effort => effort.as_str(),
        }
    }

    /// Cycle Off → minimal → low → medium → high → xhigh → Off.
    pub fn cycled(this: Option<Self>) -> Option<Self> {
        match this {
            None => Some(Effort::ALL[0]),
            Some(effort) => {
                let idx = Effort::ALL.iter().position(|e| *e == effort).unwrap_or(0);
                Effort::ALL.get(idx + 1).copied()
            }
        }
    }
}

/// One agent's active provider/model plus remembered model ids per provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentModel {
    pub provider: Provider,
    pub model: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_models: BTreeMap<Provider, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl AgentModel {
    pub fn new(provider: Provider, model: impl Into<String>, effort: Option<Effort>) -> Self {
        let model = model.into();
        let mut this = Self {
            provider,
            model,
            provider_models: BTreeMap::new(),
            effort,
        };
        this.remember_active_model();
        this
    }

    /// A plain OpenRouter model with no reasoning effort (the legacy/default shape).
    pub fn openrouter(model: impl Into<String>) -> Self {
        Self::new(Provider::OpenRouter, model, None)
    }

    /// The `reasoning` request param for this agent, if an effort is configured.
    pub fn reasoning_param(&self) -> Option<serde_json::Value> {
        self.effort
            .map(|e| serde_json::json!({ "effort": e.as_str() }))
    }

    pub fn remember_active_model(&mut self) {
        let model = self.model.trim();
        if !model.is_empty() {
            self.provider_models
                .insert(self.provider, model.to_string());
        }
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
        self.remember_active_model();
    }

    pub fn switch_provider(&mut self, next: Provider, fallback: Option<&str>) {
        self.remember_active_model();
        self.provider = next;
        let model = self
            .provider_models
            .get(&next)
            .filter(|m| !m.trim().is_empty())
            .cloned()
            .or_else(|| fallback.map(str::to_string))
            .unwrap_or_else(|| next.default_model().to_string());
        self.model = model;
        self.remember_active_model();
    }
}

impl ModelSet {
    pub fn remember_active_models(&mut self) {
        self.orchestrator.remember_active_model();
        self.translator.remember_active_model();
        self.reviewer.remember_active_model();
        self.refine.remember_active_model();
        if let Some(repair) = self.repair.as_mut() {
            repair.remember_active_model();
        }
        if let Some(curator) = self.curator.as_mut() {
            curator.remember_active_model();
        }
    }
}
/// Accept either a bare model-id string (legacy configs, where every agent ran on
/// OpenRouter) or the full `{provider, model, effort}` object.
impl<'de> Deserialize<'de> for AgentModel {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            Obj {
                #[serde(default)]
                provider: Provider,
                model: String,
                #[serde(default)]
                provider_models: BTreeMap<Provider, String>,
                #[serde(default)]
                effort: Option<Effort>,
            },
        }
        Ok(match Raw::deserialize(deserializer)? {
            Raw::Str(model) => AgentModel::openrouter(model),
            Raw::Obj {
                provider,
                model,
                mut provider_models,
                effort,
            } => {
                let mut agent = AgentModel {
                    provider,
                    model,
                    provider_models: std::mem::take(&mut provider_models),
                    effort,
                };
                agent.remember_active_model();
                agent
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSet {
    /// Each agent falls back to its fresh-install model so sparse configs load.
    #[serde(default = "default_orchestrator_model")]
    pub orchestrator: AgentModel,
    #[serde(default = "default_translator_model")]
    pub translator: AgentModel,
    #[serde(default = "default_reviewer_model")]
    pub reviewer: AgentModel,
    /// Default keeps older configs loadable.
    #[serde(default = "default_refine_model")]
    pub refine: AgentModel,
    /// Optional asymmetric repair model. `None` falls back to reviewer, then
    /// translator at call time, so existing `config.json` files stay valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<AgentModel>,
    /// Optional lore-curator model. `None` falls back to the orchestrator at
    /// call time, so existing `config.json` files stay valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curator: Option<AgentModel>,
}

pub(super) fn default_orchestrator_model() -> AgentModel {
    AgentModel::openrouter("google/gemini-3.5-flash")
}

pub(super) fn default_translator_model() -> AgentModel {
    AgentModel::openrouter("google/gemini-3-flash-preview")
}

pub(super) fn default_reviewer_model() -> AgentModel {
    AgentModel::openrouter("google/gemini-3.1-flash-lite")
}

pub(super) fn default_refine_model() -> AgentModel {
    // Refine/repair get low reasoning by default; translator/reviewer/
    // orchestrator stay `None` (off) via `openrouter`, which pins explicit
    // zero-thinking fields on the wire and a 400-fallback in `llm::client`.
    AgentModel::new(Provider::OpenRouter, "openai/gpt-5.5", Some(Effort::Low))
}

impl Default for ModelSet {
    fn default() -> Self {
        Self {
            orchestrator: default_orchestrator_model(),
            translator: default_translator_model(),
            reviewer: default_reviewer_model(),
            refine: default_refine_model(),
            repair: None,
            curator: None,
        }
    }
}

impl ModelSet {
    /// Effective repair model: explicit `repair` slot, else reviewer, else
    /// translator. Keeps old configs (no `repair` key) working unchanged.
    pub fn repair_model(&self) -> AgentModel {
        self.repair.clone().unwrap_or_else(|| self.reviewer.clone())
    }

    /// Effective curator model: explicit `curator` slot, else orchestrator.
    /// Keeps old configs (no `curator` key) working unchanged.
    pub fn curator_or_orchestrator(&self) -> AgentModel {
        self.curator
            .clone()
            .unwrap_or_else(|| self.orchestrator.clone())
    }
}

/// Transport for the System One review gate. Both speak the same
/// request/response shape, differing only in URL, key and model id — so one
/// client serves both. Deliberately **not** a [`Provider`]: a System One model
/// returns typed decisions, never text, so it can never drive an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionsProvider {
    /// Jev over the caller's existing OpenRouter key — no extra credential.
    #[default]
    OpenRouter,
    /// Jev straight from TypeSafe, on its own key.
    TypeSafe,
}

impl DecisionsProvider {
    pub fn label(self) -> &'static str {
        match self {
            DecisionsProvider::OpenRouter => "OpenRouter",
            DecisionsProvider::TypeSafe => "TypeSafe",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            DecisionsProvider::OpenRouter => "typesafe/jev-1.13",
            DecisionsProvider::TypeSafe => "jev-latest",
        }
    }

    /// Only two variants, so direction is immaterial; the parameter keeps the
    /// call shape uniform with [`Provider::cycled`].
    pub fn cycled(self, _forward: bool) -> Self {
        match self {
            DecisionsProvider::OpenRouter => DecisionsProvider::TypeSafe,
            DecisionsProvider::TypeSafe => DecisionsProvider::OpenRouter,
        }
    }
}
