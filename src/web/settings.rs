//! Settings read/write behind the Settings view (Streamlit
//! `views/settings.py` + `components/config_store.py` parity).
//!
//! Reads always load `config.json` fresh via the Rust core
//! ([`crate::config::load_at`]); writes go back through
//! [`crate::config::save_at`] (baseline-diff merge over the fresh disk
//! file, atomic, 0600), so unknown fields survive exactly like the
//! Streamlit read→merge→atomic-write saves. Secret **values never
//! leave this module**: the DTO carries only stored/env-override
//! status, and the redacted inspector masks secret-looking keys.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};

use crate::model::{
    AgentModel, AppConfig, Effort, OrchestratorMode, Provider, ReviewMode, ServiceTier,
};
use crate::web::WebState;
use crate::web::actions::{MessageView, run_cli_capture};
use crate::web::guard::{self, ApiErr};

/// `(config field, label, env vars that override it)` — mirrors
/// Streamlit `KEY_FIELDS` (same order for the doctor key count).
pub const KEY_FIELDS: &[(&str, &str, &[&str])] = &[
    (
        "api_key",
        "OpenRouter API key",
        &["SHOYA_API_KEY", "HONYA_API_KEY", "OPENROUTER_API_KEY"],
    ),
    (
        "tokenrouter_api_key",
        "Tokenrouter API key",
        &[
            "SHOYA_TOKENROUTER_API_KEY",
            "HONYA_TOKENROUTER_API_KEY",
            "TOKENROUTER_API_KEY",
        ],
    ),
    (
        "opencode_api_key",
        "OpenCodeGo API key",
        &[
            "SHOYA_OPENCODE_API_KEY",
            "HONYA_OPENCODE_API_KEY",
            "OPENCODE_API_KEY",
        ],
    ),
    (
        "google_api_key",
        "Google Gemini API key",
        &[
            "SHOYA_GOOGLE_API_KEY",
            "HONYA_GOOGLE_API_KEY",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
        ],
    ),
    (
        "cloudflare_api_token",
        "Cloudflare API token",
        &[
            "SHOYA_CLOUDFLARE_API_TOKEN",
            "HONYA_CLOUDFLARE_API_TOKEN",
            "CLOUDFLARE_API_TOKEN",
            "CLOUDFLARE_API_KEY",
            "CF_API_TOKEN",
        ],
    ),
    (
        "typesafe_api_key",
        "TypeSafe API key (System One gate)",
        &[
            "SHOYA_TYPESAFE_API_KEY",
            "HONYA_TYPESAFE_API_KEY",
            "TYPESAFE_API_KEY",
        ],
    ),
];

/// Plain-text provider settings (same save/clear affordance as keys).
pub const TEXT_FIELDS: &[(&str, &str, &[&str])] = &[(
    "cloudflare_account_id",
    "Cloudflare account id",
    &[
        "SHOYA_CLOUDFLARE_ACCOUNT_ID",
        "HONYA_CLOUDFLARE_ACCOUNT_ID",
        "CLOUDFLARE_ACCOUNT_ID",
        "CF_ACCOUNT_ID",
    ],
)];

/// Provider wire slugs in Streamlit display order.
pub const PROVIDER_SLUGS: &[&str] = &[
    "opencode-go",
    "open-router",
    "tokenrouter",
    "google",
    "cloudflare",
];

const ROLES: &[&str] = &["orchestrator", "translator", "reviewer", "refine", "repair"];

fn provider_slug(provider: Provider) -> String {
    serde_json::to_value(provider)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| provider.label().to_string())
}

fn parse_provider(raw: &str) -> Result<Provider, ApiErr> {
    serde_json::from_value::<Provider>(serde_json::Value::String(raw.trim().to_string()))
        .map_err(|_| guard::bad_request(format!("unknown provider: {raw}")))
}

fn parse_effort(raw: &str) -> Result<Option<Effort>, ApiErr> {
    if raw.trim().eq_ignore_ascii_case("off") || raw.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_value::<Effort>(serde_json::Value::String(raw.trim().to_string()))
        .map(Some)
        .map_err(|_| guard::bad_request(format!("unknown effort: {raw}")))
}

/// Name of the first set env var among `envs`, if any.
fn env_override(envs: &[&str]) -> Option<String> {
    envs.iter()
        .find(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
        .map(|name| (*name).to_string())
}

/// Stored-ness of one secret/text field on a loaded config.
fn field_stored(cfg: &AppConfig, field: &str) -> bool {
    let value = match field {
        "api_key" => cfg.api_key.as_deref(),
        "tokenrouter_api_key" => cfg.tokenrouter_api_key.as_deref(),
        "opencode_api_key" => cfg.opencode_api_key.as_deref(),
        "google_api_key" => cfg.google_api_key.as_deref(),
        "cloudflare_api_token" => cfg.cloudflare_api_token.as_deref(),
        "typesafe_api_key" => cfg.typesafe_api_key.as_deref(),
        "cloudflare_account_id" => cfg.cloudflare_account_id.as_deref(),
        _ => None,
    };
    value.is_some_and(|v| !v.is_empty())
}

fn set_field(cfg: &mut AppConfig, field: &str, value: Option<String>) -> Result<(), ApiErr> {
    match field {
        "api_key" => cfg.api_key = value,
        "tokenrouter_api_key" => cfg.tokenrouter_api_key = value,
        "opencode_api_key" => cfg.opencode_api_key = value,
        "google_api_key" => cfg.google_api_key = value,
        "cloudflare_api_token" => cfg.cloudflare_api_token = value,
        "typesafe_api_key" => cfg.typesafe_api_key = value,
        "cloudflare_account_id" => cfg.cloudflare_account_id = value,
        other => return Err(guard::bad_request(format!("unknown key field: {other}"))),
    }
    Ok(())
}

fn keys_configured(cfg: &AppConfig) -> usize {
    KEY_FIELDS
        .iter()
        .filter(|(field, _, envs)| field_stored(cfg, field) || env_override(envs).is_some())
        .count()
}

// --------------------------------------------------------------------- DTO ---

#[derive(Debug, Clone, Serialize)]
pub struct RoleView {
    pub role: String,
    /// `repair` is optional: `false` = Auto (follows reviewer).
    pub present: bool,
    pub provider: String,
    pub model: String,
    /// `"off"` when no effort is configured.
    pub effort: String,
    pub provider_models: BTreeMap<String, String>,
}

fn role_view(role: &str, agent: Option<&AgentModel>) -> RoleView {
    match agent {
        Some(agent) => RoleView {
            role: role.to_string(),
            present: true,
            provider: provider_slug(agent.provider),
            model: agent.model.clone(),
            effort: Effort::label(agent.effort).to_string(),
            provider_models: agent
                .provider_models
                .iter()
                .map(|(p, m)| (provider_slug(*p), m.clone()))
                .collect(),
        },
        None => RoleView {
            role: role.to_string(),
            present: false,
            provider: String::new(),
            model: String::new(),
            effort: "off".to_string(),
            provider_models: BTreeMap::new(),
        },
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineView {
    pub parallel_workers: usize,
    pub chunk_target_tokens: usize,
    pub chunk_hard_cap_tokens: usize,
    pub continuity_sentences: usize,
    pub review_mode: String,
    pub orchestrator_mode: String,
    pub prepass_extract: bool,
    pub coherence_check: bool,
    pub retry_attempts: u32,
    pub retry_cooldown_secs: u64,
    pub request_timeout_secs: u64,
    pub first_token_timeout_secs: u64,
    pub loop_stall_secs: u64,
    pub max_attempts: u32,
    pub max_chapter_retranslates: u32,
    pub system_one_enabled: bool,
    pub system_one_review_gate: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeyView {
    pub field: String,
    pub label: String,
    pub stored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env_override: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogStatus {
    pub slug: String,
    pub count: Option<usize>,
    pub fresh: bool,
    pub age_secs: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsView {
    pub agents: Vec<RoleView>,
    pub pipeline: PipelineView,
    pub bilingual_epub: bool,
    pub preferred_language: String,
    /// `"off"` (None) | `"flex"` | `"priority"`.
    pub service_tier: String,
    pub keys: Vec<KeyView>,
    pub catalog: Vec<CatalogStatus>,
}

/// Raw `system_one` block passthrough (removed from the Rust core in
/// Welle 2a; unknown keys stay on disk and round-trip like Streamlit).
fn system_one_raw(config_dir: &std::path::Path) -> (bool, String) {
    let raw = raw_config(config_dir);
    let block = raw.get("system_one");
    let enabled = block
        .and_then(|b| b.get("enabled"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let gate = block
        .and_then(|b| b.get("review_gate"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("off")
        .to_string();
    (enabled, gate)
}

/// Fresh raw `config.json` object; `{}` when missing/corrupt/non-object.
fn raw_config(config_dir: &std::path::Path) -> serde_json::Value {
    let path = config_dir.join("config.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) if value.is_object() => value,
            _ => serde_json::Value::Object(Default::default()),
        },
        Err(_) => serde_json::Value::Object(Default::default()),
    }
}

fn catalog_status(cache_dir: &std::path::Path, slug: &str) -> CatalogStatus {
    let provider = parse_provider(slug).ok();
    let cached = provider.and_then(|p| crate::llm::models::read_cache_in(p, cache_dir));
    match cached {
        Some(cat) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0) as i64;
            let age = if cat.fetched_at_unix_secs == 0 {
                -1
            } else {
                now - cat.fetched_at_unix_secs as i64
            };
            CatalogStatus {
                slug: slug.to_string(),
                count: Some(cat.models.len()),
                fresh: cat.fresh,
                age_secs: age,
            }
        }
        None => CatalogStatus {
            slug: slug.to_string(),
            count: None,
            fresh: false,
            age_secs: -1,
        },
    }
}

/// `GET /api/settings` — full settings DTO (secret values never included).
pub async fn get_settings(State(state): State<WebState>) -> Json<SettingsView> {
    let cfg = crate::config::load_at(&state.config_dir);
    let (sys_enabled, sys_gate) = system_one_raw(&state.config_dir);
    Json(SettingsView {
        agents: vec![
            role_view("orchestrator", Some(&cfg.models.orchestrator)),
            role_view("translator", Some(&cfg.models.translator)),
            role_view("reviewer", Some(&cfg.models.reviewer)),
            role_view("refine", Some(&cfg.models.refine)),
            role_view("repair", cfg.models.repair.as_ref()),
        ],
        pipeline: PipelineView {
            parallel_workers: cfg.parallel_workers,
            chunk_target_tokens: cfg.chunk_target_tokens,
            chunk_hard_cap_tokens: cfg.chunk_hard_cap_tokens,
            continuity_sentences: cfg.continuity_sentences,
            review_mode: cfg.review_mode.label().to_string(),
            orchestrator_mode: cfg.orchestrator_mode.label().to_string(),
            prepass_extract: cfg.prepass_extract,
            coherence_check: cfg.coherence_check,
            retry_attempts: cfg.retry_attempts,
            retry_cooldown_secs: cfg.retry_cooldown_secs,
            request_timeout_secs: cfg.request_timeout_secs,
            first_token_timeout_secs: cfg.first_token_timeout_secs,
            loop_stall_secs: cfg.loop_stall_secs,
            max_attempts: cfg.max_attempts,
            max_chapter_retranslates: cfg.max_chapter_retranslates,
            system_one_enabled: sys_enabled,
            system_one_review_gate: sys_gate,
        },
        bilingual_epub: cfg.bilingual_epub,
        preferred_language: serde_json::to_value(cfg.preferred_language)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "de".to_string()),
        service_tier: ServiceTier::label(cfg.service_tier).to_lowercase(),
        keys: KEY_FIELDS
            .iter()
            .chain(TEXT_FIELDS.iter())
            .map(|(field, label, envs)| KeyView {
                field: (*field).to_string(),
                label: (*label).to_string(),
                stored: field_stored(&cfg, field),
                env_override: env_override(envs),
            })
            .collect(),
        catalog: PROVIDER_SLUGS
            .iter()
            .map(|slug| catalog_status(&state.cache_dir, slug))
            .collect(),
    })
}

fn save_cfg(state: &WebState, cfg: &AppConfig) -> Result<(), ApiErr> {
    crate::config::save_at(cfg, &state.config_dir)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))
}

fn saved(message: &str) -> Json<MessageView> {
    Json(MessageView {
        ok: true,
        message: message.to_string(),
        pid: None,
        requeued: None,
    })
}

// ------------------------------------------------------------------- agents ---

#[derive(Debug, Deserialize)]
pub struct AgentPick {
    pub role: String,
    pub provider: String,
    pub model: String,
    #[serde(default = "effort_off")]
    pub effort: String,
}

fn effort_off() -> String {
    "off".to_string()
}

#[derive(Debug, Deserialize)]
pub struct AgentsBody {
    pub roles: Vec<AgentPick>,
}

/// `PUT /api/settings/agents` — per-role provider/model/effort picks.
/// Empty model keeps the stored model (Streamlit `_save_agents`
/// semantics); empty repair model clears the slot (Auto = reviewer).
pub async fn put_agents(
    State(state): State<WebState>,
    Json(body): Json<AgentsBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let mut cfg = crate::config::load_at(&state.config_dir);
    for pick in &body.roles {
        if !ROLES.contains(&pick.role.as_str()) {
            return Err(guard::bad_request(format!(
                "unknown agent role: {}",
                pick.role
            )));
        }
        let provider = parse_provider(&pick.provider)?;
        let effort = parse_effort(&pick.effort)?;
        let model = pick.model.trim();
        let slot: &mut Option<AgentModel> = match pick.role.as_str() {
            "orchestrator" => {
                apply_pick(&mut cfg.models.orchestrator, provider, model, effort);
                continue;
            }
            "translator" => {
                apply_pick(&mut cfg.models.translator, provider, model, effort);
                continue;
            }
            "reviewer" => {
                apply_pick(&mut cfg.models.reviewer, provider, model, effort);
                continue;
            }
            "refine" => {
                apply_pick(&mut cfg.models.refine, provider, model, effort);
                continue;
            }
            _ => &mut cfg.models.repair,
        };
        if model.is_empty() {
            *slot = None;
        } else {
            *slot = Some(AgentModel::new(provider, model, effort));
        }
    }
    save_cfg(&state, &cfg)?;
    Ok(saved("agents saved"))
}

fn apply_pick(agent: &mut AgentModel, provider: Provider, model: &str, effort: Option<Effort>) {
    agent.provider = provider;
    if model.is_empty() {
        agent.remember_active_model();
    } else {
        agent.set_model(model);
    }
    agent.effort = effort;
}

// --------------------------------------------------------------------- keys ---

#[derive(Debug, Deserialize)]
pub struct KeyBody {
    pub field: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Serialize)]
pub struct KeyResult {
    pub ok: bool,
    pub message: String,
    pub unchanged: bool,
}

/// `PUT /api/settings/key` — set one secret/text field. An empty value
/// keeps the stored key untouched (Streamlit parity, reported via
/// `unchanged: true` instead of writing).
pub async fn put_key(
    State(state): State<WebState>,
    Json(body): Json<KeyBody>,
) -> Result<Json<KeyResult>, ApiErr> {
    let mut cfg = crate::config::load_at(&state.config_dir);
    if body.value.is_empty() {
        // Still validates the field name against the whitelist.
        let known = KEY_FIELDS
            .iter()
            .chain(TEXT_FIELDS.iter())
            .any(|(f, _, _)| *f == body.field);
        if !known {
            return Err(guard::bad_request(format!(
                "unknown key field: {}",
                body.field
            )));
        }
        return Ok(Json(KeyResult {
            ok: true,
            message: "empty — stored key untouched".to_string(),
            unchanged: true,
        }));
    }
    set_field(&mut cfg, &body.field, Some(body.value.clone()))?;
    save_cfg(&state, &cfg)?;
    let label = KEY_FIELDS
        .iter()
        .chain(TEXT_FIELDS.iter())
        .find(|(f, _, _)| *f == body.field)
        .map(|(_, l, _)| *l)
        .unwrap_or(&body.field);
    Ok(Json(KeyResult {
        ok: true,
        message: format!("{label} saved"),
        unchanged: false,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ClearKeyBody {
    pub field: String,
    #[serde(default)]
    pub confirm: bool,
}

/// `POST /api/settings/key/clear` — delete one persisted secret;
/// requires explicit `confirm: true` (the Streamlit checkbox).
pub async fn post_clear_key(
    State(state): State<WebState>,
    Json(body): Json<ClearKeyBody>,
) -> Result<Json<KeyResult>, ApiErr> {
    if !body.confirm {
        return Err(guard::bad_request(
            "tick the checkbox first to confirm deletion".into(),
        ));
    }
    let mut cfg = crate::config::load_at(&state.config_dir);
    set_field(&mut cfg, &body.field, None)?;
    save_cfg(&state, &cfg)?;
    let label = KEY_FIELDS
        .iter()
        .chain(TEXT_FIELDS.iter())
        .find(|(f, _, _)| *f == body.field)
        .map(|(_, l, _)| *l)
        .unwrap_or(&body.field);
    Ok(Json(KeyResult {
        ok: true,
        message: format!("{label} cleared"),
        unchanged: false,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ServiceTierBody {
    pub tier: String,
}

/// `PUT /api/settings/service-tier` — `"off"` removes the field.
pub async fn put_service_tier(
    State(state): State<WebState>,
    Json(body): Json<ServiceTierBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let tier = match body.tier.trim().to_lowercase().as_str() {
        "off" => None,
        "flex" => Some(ServiceTier::Flex),
        "priority" => Some(ServiceTier::Priority),
        other => return Err(guard::bad_request(format!("unknown service tier: {other}"))),
    };
    let mut cfg = crate::config::load_at(&state.config_dir);
    cfg.service_tier = tier;
    save_cfg(&state, &cfg)?;
    Ok(saved("tier saved"))
}

// ----------------------------------------------------------------- pipeline ---

#[derive(Debug, Deserialize)]
pub struct PipelineBody {
    pub parallel_workers: usize,
    pub chunk_target_tokens: usize,
    pub chunk_hard_cap_tokens: usize,
    pub continuity_sentences: usize,
    pub review_mode: String,
    pub orchestrator_mode: String,
    pub prepass_extract: bool,
    pub coherence_check: bool,
    pub retry_attempts: u32,
    pub retry_cooldown_secs: u64,
    pub request_timeout_secs: u64,
    pub first_token_timeout_secs: u64,
    pub loop_stall_secs: u64,
    pub max_attempts: u32,
    pub max_chapter_retranslates: u32,
    pub system_one_enabled: bool,
    pub system_one_review_gate: String,
}

fn check_range(name: &str, value: u64, min: u64, max: u64) -> Result<(), ApiErr> {
    if value < min || value > max {
        return Err(guard::bad_request(format!(
            "{name} out of range ({min}..={max}): {value}"
        )));
    }
    Ok(())
}

/// `PUT /api/settings/pipeline` — all pipeline fields with the same
/// numeric bounds as the Streamlit widgets; unknown enum values 400.
pub async fn put_pipeline(
    State(state): State<WebState>,
    Json(body): Json<PipelineBody>,
) -> Result<Json<MessageView>, ApiErr> {
    check_range("parallel_workers", body.parallel_workers as u64, 1, 16)?;
    check_range(
        "chunk_target_tokens",
        body.chunk_target_tokens as u64,
        100,
        20000,
    )?;
    check_range(
        "chunk_hard_cap_tokens",
        body.chunk_hard_cap_tokens as u64,
        500,
        20000,
    )?;
    check_range(
        "continuity_sentences",
        body.continuity_sentences as u64,
        0,
        20,
    )?;
    check_range("retry_attempts", body.retry_attempts as u64, 0, 50)?;
    check_range("retry_cooldown_secs", body.retry_cooldown_secs, 0, 3600)?;
    check_range("request_timeout_secs", body.request_timeout_secs, 10, 3600)?;
    check_range(
        "first_token_timeout_secs",
        body.first_token_timeout_secs,
        5,
        3600,
    )?;
    check_range("loop_stall_secs", body.loop_stall_secs, 0, 7200)?;
    check_range("max_attempts", body.max_attempts as u64, 1, 20)?;
    check_range(
        "max_chapter_retranslates",
        body.max_chapter_retranslates as u64,
        0,
        20,
    )?;
    if !matches!(
        body.system_one_review_gate.as_str(),
        "off" | "gate" | "standalone"
    ) {
        return Err(guard::bad_request(format!(
            "unknown system_one review gate: {}",
            body.system_one_review_gate
        )));
    }
    let review_mode: ReviewMode = serde_json::from_value(serde_json::Value::String(
        body.review_mode.clone(),
    ))
    .map_err(|_| guard::bad_request(format!("unknown review_mode: {}", body.review_mode)))?;
    let orchestrator_mode: OrchestratorMode = serde_json::from_value(serde_json::Value::String(
        body.orchestrator_mode.clone(),
    ))
    .map_err(|_| {
        guard::bad_request(format!(
            "unknown orchestrator_mode: {}",
            body.orchestrator_mode
        ))
    })?;

    let mut cfg = crate::config::load_at(&state.config_dir);
    cfg.parallel_workers = body.parallel_workers;
    cfg.chunk_target_tokens = body.chunk_target_tokens;
    cfg.chunk_hard_cap_tokens = body.chunk_hard_cap_tokens;
    cfg.continuity_sentences = body.continuity_sentences;
    cfg.review_mode = review_mode;
    cfg.orchestrator_mode = orchestrator_mode;
    cfg.prepass_extract = body.prepass_extract;
    cfg.coherence_check = body.coherence_check;
    cfg.retry_attempts = body.retry_attempts;
    cfg.retry_cooldown_secs = body.retry_cooldown_secs;
    cfg.request_timeout_secs = body.request_timeout_secs;
    cfg.first_token_timeout_secs = body.first_token_timeout_secs;
    cfg.loop_stall_secs = body.loop_stall_secs;
    cfg.max_attempts = body.max_attempts;
    cfg.max_chapter_retranslates = body.max_chapter_retranslates;
    save_cfg(&state, &cfg)?;

    // System One block: unknown to the typed core — merge it over the
    // fresh raw object (preserving sibling keys) and write atomically.
    let mut raw = raw_config(&state.config_dir);
    if let serde_json::Value::Object(obj) = &mut raw {
        let entry = obj
            .entry("system_one".to_string())
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if !entry.is_object() {
            *entry = serde_json::Value::Object(Default::default());
        }
        if let serde_json::Value::Object(block) = entry {
            block.insert(
                "enabled".into(),
                serde_json::Value::Bool(body.system_one_enabled),
            );
            block.insert(
                "review_gate".into(),
                serde_json::Value::String(body.system_one_review_gate.clone()),
            );
        }
    }
    let path = state.config_dir.join("config.json");
    let text = serde_json::to_string_pretty(&raw)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    #[cfg(unix)]
    let mode = 0o600;
    #[cfg(not(unix))]
    let mode = 0;
    crate::fs::atomic_write(&path, text.as_bytes(), mode)
        .map_err(|e| guard::io_error(format!("save failed: {e}")))?;
    Ok(saved("pipeline saved"))
}

// ------------------------------------------------------------------ general ---

#[derive(Debug, Deserialize)]
pub struct GeneralBody {
    pub bilingual_epub: bool,
    pub preferred_language: String,
}

/// `PUT /api/settings/general` — bilingual EPUB + preferred language
/// (short code or legacy long form accepted, stored canonically).
pub async fn put_general(
    State(state): State<WebState>,
    Json(body): Json<GeneralBody>,
) -> Result<Json<MessageView>, ApiErr> {
    let language: crate::model::TargetLanguage =
        serde_json::from_value(serde_json::Value::String(body.preferred_language.clone()))
            .map_err(|_| {
                guard::bad_request(format!(
                    "unknown preferred_language: {}",
                    body.preferred_language
                ))
            })?;
    let mut cfg = crate::config::load_at(&state.config_dir);
    cfg.bilingual_epub = body.bilingual_epub;
    cfg.preferred_language = language;
    save_cfg(&state, &cfg)?;
    Ok(saved("general saved"))
}

// ------------------------------------------------------------ catalog/redacted/doctor ---

#[derive(Debug, Clone, Serialize)]
pub struct CatalogModel {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogView {
    pub slug: String,
    pub models: Vec<CatalogModel>,
    pub fetched_at_unix_secs: u64,
    pub fresh: bool,
    pub age_secs: i64,
}

/// `GET /api/settings/catalog` — per-provider backend cache contents
/// (disk only; never a provider API call), display-freshness included.
pub async fn get_catalog(State(state): State<WebState>) -> Json<Vec<CatalogView>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    Json(
        PROVIDER_SLUGS
            .iter()
            .filter_map(|slug| {
                let provider = parse_provider(slug).ok()?;
                let cat = crate::llm::models::read_cache_in(provider, &state.cache_dir);
                Some(match cat {
                    Some(cat) => CatalogView {
                        slug: (*slug).to_string(),
                        models: cat
                            .models
                            .iter()
                            .map(|m| CatalogModel {
                                id: m.id.clone(),
                                label: m.label.clone(),
                                context: m.context,
                            })
                            .collect(),
                        fetched_at_unix_secs: cat.fetched_at_unix_secs,
                        fresh: cat.fresh,
                        age_secs: if cat.fetched_at_unix_secs == 0 {
                            -1
                        } else {
                            now - cat.fetched_at_unix_secs as i64
                        },
                    },
                    None => CatalogView {
                        slug: (*slug).to_string(),
                        models: Vec::new(),
                        fetched_at_unix_secs: 0,
                        fresh: false,
                        age_secs: -1,
                    },
                })
            })
            .collect(),
    )
}

const SECRET_HINTS: &[&str] = &["key", "token", "secret", "auth"];

/// `GET /api/settings/redacted` — raw `config.json` with secret-looking
/// top-level values masked (Streamlit `redacted_view` parity).
pub async fn get_redacted(State(state): State<WebState>) -> Json<serde_json::Value> {
    let mut raw = raw_config(&state.config_dir);
    if let serde_json::Value::Object(obj) = &mut raw {
        for (key, value) in obj.iter_mut() {
            let low = key.to_lowercase();
            let secret = SECRET_HINTS.iter().any(|h| low.contains(h));
            let present = match value {
                serde_json::Value::Null => false,
                serde_json::Value::String(s) => !s.is_empty(),
                _ => true,
            };
            if secret && present {
                *value = serde_json::Value::String("••• hidden".to_string());
            }
        }
    }
    Json(raw)
}

#[derive(Debug, Serialize)]
pub struct DoctorView {
    pub ok: bool,
    pub output: String,
    pub keys_configured: usize,
    pub keys_total: usize,
}

/// `POST /api/settings/doctor` — run `<cli> doctor` on click (60 s
/// timeout, like the Streamlit doctor block) plus the key tally.
pub async fn post_doctor(State(state): State<WebState>) -> Json<DoctorView> {
    let cfg = crate::config::load_at(&state.config_dir);
    let configured = keys_configured(&cfg);
    let args = vec![state.cli_bin.display().to_string(), "doctor".to_string()];
    let (ok, output) = run_cli_capture(args, Duration::from_secs(60)).await;
    Json(DoctorView {
        ok,
        output: if output.is_empty() {
            if ok {
                "(no output)".to_string()
            } else {
                "doctor failed".to_string()
            }
        } else {
            output
        },
        keys_configured: configured,
        keys_total: KEY_FIELDS.len(),
    })
}
