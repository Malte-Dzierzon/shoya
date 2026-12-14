//! Persisted application configuration (from model.rs; unchanged).

use serde::{Deserialize, Serialize};

use super::models::ModelSet;
use super::settings::{
    GlyphId, OrchestratorMode, ReleaseChannel, ReviewMode, ServiceTier, SystemOne, TargetLanguage,
    ThemeId, UpdateMode,
};

use crate::llm::egress::EgressConfig;

/// One extra provider lane: another OpenRouter-compatible base URL plus the
/// models it serves (empty = every model). Built by `ClientSet::build` into
/// direct clients with their own scheduler keys; timeouts come from
/// `request_timeout_secs` like every other lane, so no new timeout fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraLane {
    /// Lane endpoint (trailing slashes normalize away at build).
    #[serde(default)]
    pub base_url: String,
    /// Models this lane serves; empty means every model.
    #[serde(default)]
    pub models: Vec<String>,
}

/// Current `config.json` schema version. Files written before the field
/// existed carry no version and migrate to this on load; newer-than-current
/// versions are kept (`max`) so an older binary never stamps them back down.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

fn default_referer() -> Option<String> {
    Some("https://github.com/Malte-Dzierzon/shoya".into())
}

fn default_title() -> Option<String> {
    Some("shoya".into())
}

/// Global, persisted app configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// On-disk schema version; missing in pre-versioning files, which
    /// migrate to [`CURRENT_SCHEMA_VERSION`] on load.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Default models (per-project ModelSet overrides this).
    #[serde(default)]
    pub models: ModelSet,
    /// Max Translator<->Reviewer retry attempts per chunk before Failed.
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    /// Target chunk size in tokens.
    #[serde(default = "default_chunk_target_tokens")]
    pub chunk_target_tokens: usize,
    /// Hard ceiling for a single chunk.
    #[serde(default = "default_chunk_hard_cap_tokens")]
    pub chunk_hard_cap_tokens: usize,
    /// Sentences of prior target-language text injected for continuity.
    #[serde(default = "default_continuity_sentences")]
    pub continuity_sentences: usize,
    /// Prepare the next same-chapter Translator draft while approved-chunk metadata
    /// is persisted, reusing it only when the rebuilt request is exactly identical.
    /// Only used by the serial paths (`ReviewMode::Always`/`Selective`); the parallel
    /// path replaces it with a JoinSet worker pool.
    #[serde(default = "default_true")]
    pub parallel_lookahead: bool,
    /// Parallel translator workers per chapter (JoinSet + Semaphore).
    #[serde(default = "default_parallel_workers")]
    pub parallel_workers: usize,
    /// Chapters processed concurrently (bounded window; commit stays in
    /// queue order). Default 2: overlaps one chapter's commit/presync tail
    /// with the next chapter's dispatch without multiplying provider load —
    /// the GuardFallback pool keeps one volume-wide AIMD budget regardless.
    /// `1` restores the historical strictly-serial driver.
    #[serde(default = "default_parallel_chapters")]
    pub parallel_chapters: usize,
    /// Stagger between worker starts, in milliseconds.
    #[serde(default = "default_worker_stagger_ms")]
    pub worker_stagger_ms: u64,
    /// How much of the review step the deterministic Rust guard takes over.
    #[serde(default)]
    pub review_mode: ReviewMode,
    /// When chapter terminology is synced into GLOSSARY/CHARACTERS.
    #[serde(default)]
    pub orchestrator_mode: OrchestratorMode,
    /// Initial language selected when creating a new project.
    #[serde(default, alias = "target_language")]
    pub preferred_language: TargetLanguage,
    /// Loop watchdog: a chapter that makes no pipeline progress for this many
    /// seconds — a degenerate repetition loop or a dead stall — is abandoned and
    /// re-translated whole. `0` disables the time/stall arm of the watchdog (the
    /// streamed-output repetition detector still runs). Used by the auto
    /// project-translate run; see [`crate::agents::pipeline`].
    #[serde(default = "default_loop_stall_secs")]
    pub loop_stall_secs: u64,
    /// Send attempts per HTTP call (initial + retries) for a transient fault —
    /// a timeout, a dropped connection, a 5xx. A rate limit gets a deeper
    /// budget, since waiting is the whole remedy for one.
    #[serde(default = "default_retry_attempts")]
    pub retry_attempts: u32,
    /// The longest any single backoff waits, in seconds. Caps the provider's
    /// own `Retry-After` hint too, so one call cannot stall a run for minutes.
    #[serde(default = "default_retry_cooldown_secs")]
    pub retry_cooldown_secs: u64,
    /// How many times a single chapter may be re-translated from scratch after the
    /// loop watchdog trips before the whole run aborts. `0` aborts on the first
    /// detected loop (no re-translate).
    #[serde(default = "default_max_chapter_retranslates")]
    pub max_chapter_retranslates: u32,
    /// Per-request HTTP timeout in seconds. Wired into `ClientConfig` so slow
    /// providers get room without tripping the loop watchdog.
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    /// First-token watchdog in seconds: an SSE stream that yields no bytes
    /// within this window after the request is sent trips a retryable stall.
    /// Once bytes flow the 90 s stream-idle budget applies; the pipeline loop
    /// watchdog stays on `loop_stall_secs`.
    #[serde(default = "default_first_token_timeout_secs")]
    pub first_token_timeout_secs: u64,
    /// HTTP referer/title sent to OpenRouter (ranking headers). Serde
    /// defaults match `impl Default` so a file missing them migrates to the
    /// fresh-install values instead of failing the whole parse.
    #[serde(default = "default_referer")]
    pub referer: Option<String>,
    #[serde(default = "default_title")]
    pub title: Option<String>,
    /// Persisted OpenRouter API key, captured at first launch. The environment
    /// variables SHOYA_API_KEY / HONYA_API_KEY / OPENROUTER_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Persisted Tokenrouter API key. Env SHOYA_TOKENROUTER_API_KEY /
    /// HONYA_TOKENROUTER_API_KEY / TOKENROUTER_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenrouter_api_key: Option<String>,
    /// Persisted OpenCodeGo API key. Env SHOYA_OPENCODE_API_KEY /
    /// HONYA_OPENCODE_API_KEY / OPENCODE_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_api_key: Option<String>,
    /// Persisted Google Gemini API key. Env SHOYA_GOOGLE_API_KEY /
    /// HONYA_GOOGLE_API_KEY / GEMINI_API_KEY / GOOGLE_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_api_key: Option<String>,
    /// Persisted Cloudflare account id for Workers AI. Env
    /// SHOYA_CLOUDFLARE_ACCOUNT_ID / HONYA_CLOUDFLARE_ACCOUNT_ID /
    /// CLOUDFLARE_ACCOUNT_ID / CF_ACCOUNT_ID override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloudflare_account_id: Option<String>,
    /// Persisted Cloudflare API token for Workers AI. Env
    /// SHOYA_CLOUDFLARE_API_TOKEN / HONYA_CLOUDFLARE_API_TOKEN /
    /// CLOUDFLARE_API_TOKEN / CLOUDFLARE_API_KEY / CF_API_TOKEN override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloudflare_api_token: Option<String>,
    /// Persisted TypeSafe API key for the System One review gate. Env
    /// SHOYA_TYPESAFE_API_KEY / HONYA_TYPESAFE_API_KEY / TYPESAFE_API_KEY
    /// override this when set. Only
    /// needed for the TypeSafe transport; the OpenRouter one reuses `api_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typesafe_api_key: Option<String>,
    /// System One (Jev): the master switch, transport, and a toggle per
    /// judgement. The `review_gate` alias loads configs written before the other
    /// judgements existed; those keep the gate they had and nothing more.
    #[serde(default, alias = "review_gate")]
    pub system_one: SystemOne,
    /// Active color theme (serde default keeps pre-theme configs loading).
    #[serde(default)]
    pub theme: ThemeId,
    /// Icon repertoire (serde default keeps older configs loading as Unicode).
    #[serde(default)]
    pub glyph_set: GlyphId,
    /// True once the user has been through (or dismissed) first-run onboarding.
    /// Drives whether the in-app Welcome overlay auto-opens at launch.
    #[serde(default)]
    pub onboarded: bool,
    /// What to do when a newer release is found at startup (serde default keeps
    /// pre-update-mode configs loading, and defaults them to auto-install).
    #[serde(default)]
    pub update_mode: UpdateMode,
    /// Which builds the self-updater tracks: stable releases or latest git
    /// (built from source on this machine).
    #[serde(default)]
    pub release_channel: ReleaseChannel,
    /// Optional provider request tier (`flex` = cheaper and slower, `priority` =
    /// faster). `None` omits the field — the provider default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    /// Fallback model ids, tried in order after an upstream-shared-pool 429
    /// fails over off the failed lane. Empty = fail over with the same model
    /// on the next lane.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_models: Vec<String>,
    /// Extra provider lanes: same wire format, new base URLs, and therefore
    /// new scheduler keys — a 429 gate on one lane never blocks another.
    /// Empty = single endpoint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_lanes: Vec<ExtraLane>,
    /// Run a one-time terminology/character pre-extraction pass over a volume's raw
    /// chapters before translating chunk 1, seeding CHARACTERS.md / GLOSSARY.md and a
    /// few style exemplars so early chapters get the same context as late ones.
    #[serde(default = "default_false")]
    pub prepass_extract: bool,
    /// After a chapter's chunks are all written, run a whole-chapter coherence sweep
    /// (pronoun / term / name consistency across chunks) and record findings as
    /// continuity notes for the QA inbox.
    #[serde(default = "default_false")]
    pub coherence_check: bool,
    /// Mirror every translated paragraph with its source paragraph in EPUB
    /// exports (Path A only). Off by default; toggled in Settings.
    #[serde(default = "default_false")]
    pub bilingual_epub: bool,
    /// Holds the relay `device_token` secret, so config.json's 0600 handling matters.
    /// Remote enablement is per-session, not persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<RemoteAccount>,
    /// Optional in-process egress/relay pool. Empty (default) = direct only,
    /// byte-identical wire behavior.
    #[serde(default)]
    pub egress: EgressConfig,
}

/// Linked GitHub identity and relay credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAccount {
    pub github_login: String,
    pub device_id: String,
    pub device_token: String,
}

/// Pending GitHub device-flow prompt shown while sign-in is in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthCodePrompt {
    pub code: String,
    pub uri: String,
    pub uri_complete: String,
}

/// Serde default for opt-in-by-default booleans (so older configs enable them).
fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

/// Missing numeric core fields fall back to the fresh-install values so older
/// or hand-written configs keep loading instead of resetting everything.
fn default_max_attempts() -> u32 {
    2
}

pub(super) fn default_chunk_target_tokens() -> usize {
    2500
}

pub(super) fn default_chunk_hard_cap_tokens() -> usize {
    3400
}

fn default_continuity_sentences() -> usize {
    3
}

fn default_parallel_workers() -> usize {
    3
}

fn default_parallel_chapters() -> usize {
    2
}

fn default_worker_stagger_ms() -> u64 {
    400
}

/// Default loop-watchdog stall window (seconds). Sits above the 120 s per-request
/// HTTP timeout so a single slow-but-legit call never trips it — only a genuine
/// multi-call stall or a stream that never converges does.
fn default_retry_attempts() -> u32 {
    2
}

fn default_retry_cooldown_secs() -> u64 {
    5
}

fn default_loop_stall_secs() -> u64 {
    180
}

/// Default whole-chapter re-translations allowed before a stalled chapter aborts
/// the run.
fn default_max_chapter_retranslates() -> u32 {
    2
}

fn default_request_timeout_secs() -> u64 {
    120
}

pub(super) fn default_first_token_timeout_secs() -> u64 {
    35
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            models: ModelSet::default(),
            max_attempts: default_max_attempts(),
            chunk_target_tokens: default_chunk_target_tokens(),
            chunk_hard_cap_tokens: default_chunk_hard_cap_tokens(),
            continuity_sentences: default_continuity_sentences(),
            parallel_lookahead: true,
            parallel_workers: default_parallel_workers(),
            parallel_chapters: default_parallel_chapters(),
            worker_stagger_ms: default_worker_stagger_ms(),
            review_mode: ReviewMode::default(),
            orchestrator_mode: OrchestratorMode::default(),
            preferred_language: TargetLanguage::default(),
            loop_stall_secs: default_loop_stall_secs(),
            retry_attempts: default_retry_attempts(),
            retry_cooldown_secs: default_retry_cooldown_secs(),
            max_chapter_retranslates: default_max_chapter_retranslates(),
            request_timeout_secs: default_request_timeout_secs(),
            first_token_timeout_secs: default_first_token_timeout_secs(),
            referer: default_referer(),
            title: default_title(),
            api_key: None,
            tokenrouter_api_key: None,
            opencode_api_key: None,
            google_api_key: None,
            cloudflare_account_id: None,
            cloudflare_api_token: None,
            typesafe_api_key: None,
            system_one: SystemOne::default(),
            theme: ThemeId::default(),
            glyph_set: GlyphId::default(),
            onboarded: false,
            update_mode: UpdateMode::default(),
            release_channel: ReleaseChannel::default(),
            service_tier: None,
            fallback_models: Vec::new(),
            extra_lanes: Vec::new(),
            prepass_extract: false,
            coherence_check: false,
            bilingual_epub: false,
            account: None,
            egress: EgressConfig::default(),
        }
    }
}

impl AppConfig {
    /// Worker count clamped to the supported range (spec: 1..=8).
    pub fn parallel_workers_clamped(&self) -> usize {
        self.parallel_workers.clamp(1, 8)
    }

    /// Chapter-concurrency window clamped to the supported range (spec:
    /// 1..=4). `1` is the historical strictly-serial driver.
    pub fn parallel_chapters_clamped(&self) -> usize {
        self.parallel_chapters.clamp(1, 4)
    }

    /// Active per-request HTTP timeout, honoring the persisted config.
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.request_timeout_secs.max(1))
    }

    /// Fallback models joined for the settings text field (`a, b`).
    pub fn fallback_models_csv(&self) -> String {
        self.fallback_models.join(", ")
    }

    /// Extra lanes joined for the settings text field:
    /// `https://a/v1; https://b/v1|m1, m2` (models only when restricted).
    pub fn extra_lanes_csv(&self) -> String {
        self.extra_lanes
            .iter()
            .map(|lane| {
                if lane.models.is_empty() {
                    lane.base_url.clone()
                } else {
                    format!("{}|{}", lane.base_url, lane.models.join(","))
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Split a comma list back into model ids (whitespace-tolerant, empties
    /// dropped).
    pub fn parse_model_csv(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// Parse the extra-lanes settings field back: `url[|m1,m2]` entries
    /// separated by `;` (whitespace-tolerant, empty URLs dropped).
    pub fn parse_lanes_csv(raw: &str) -> Vec<ExtraLane> {
        raw.split(';')
            .filter_map(|entry| {
                let entry = entry.trim();
                if entry.is_empty() {
                    return None;
                }
                let (url, models) = match entry.split_once('|') {
                    Some((url, models)) => (url.trim(), Self::parse_model_csv(models)),
                    None => (entry, Vec::new()),
                };
                if url.is_empty() {
                    return None;
                }
                Some(ExtraLane {
                    base_url: url.to_string(),
                    models,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;

    #[test]
    fn legacy_config_without_glyph_key_loads_as_unicode() {
        let cfg: AppConfig = serde_json::from_str("{}").expect("empty config loads");
        assert_eq!(cfg.glyph_set, GlyphId::Unicode);
    }

    #[test]
    fn glyph_choice_round_trips_through_json() {
        for id in GlyphId::ALL {
            let cfg = AppConfig {
                glyph_set: id,
                ..AppConfig::default()
            };
            let back: AppConfig =
                serde_json::from_str(&serde_json::to_string(&cfg).expect("serializes"))
                    .expect("deserializes");
            assert_eq!(back.glyph_set, id);
        }
    }
}

#[cfg(test)]
mod failover_config_tests {
    use super::*;

    #[test]
    fn config_compat_legacy_json_without_new_fields() {
        // A config.json written before fallback lanes existed must load with
        // empty failover fields — not fail, and not reset the file.
        let cfg: AppConfig =
            serde_json::from_str(r#"{"max_attempts":5,"request_timeout_secs":42}"#)
                .expect("legacy config loads");
        assert_eq!(cfg.max_attempts, 5);
        assert_eq!(cfg.request_timeout_secs, 42);
        assert!(cfg.fallback_models.is_empty());
        assert!(cfg.extra_lanes.is_empty());
        let empty: AppConfig = serde_json::from_str("{}").expect("empty config loads");
        assert!(empty.fallback_models.is_empty());
        assert!(empty.extra_lanes.is_empty());
    }

    #[test]
    fn fallback_models_csv_round_trip() {
        let cfg = AppConfig {
            fallback_models: vec!["a".into(), "b".into()],
            ..AppConfig::default()
        };
        assert_eq!(cfg.fallback_models_csv(), "a, b");
        assert_eq!(AppConfig::parse_model_csv(" a,, b ,"), vec!["a", "b"]);
        assert!(AppConfig::parse_model_csv("  ").is_empty());
    }

    #[test]
    fn extra_lanes_csv_round_trip() {
        let cfg = AppConfig {
            extra_lanes: vec![
                ExtraLane {
                    base_url: "https://a.example/v1".into(),
                    models: vec![],
                },
                ExtraLane {
                    base_url: "https://b.example/v1".into(),
                    models: vec!["m1".into(), "m2".into()],
                },
            ],
            ..AppConfig::default()
        };
        assert_eq!(
            cfg.extra_lanes_csv(),
            "https://a.example/v1; https://b.example/v1|m1,m2"
        );
        let back =
            AppConfig::parse_lanes_csv(" https://a.example/v1 ; https://b.example/v1|m1, m2 ;; ");
        assert_eq!(back, cfg.extra_lanes);
        assert!(AppConfig::parse_lanes_csv(" ; ").is_empty());
    }
}
