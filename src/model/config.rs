//! Persisted application configuration (from model.rs; unchanged).

use serde::{Deserialize, Serialize};

use super::models::ModelSet;
use super::settings::{
    OrchestratorMode, ReleaseChannel, ReviewMode, ServiceTier, SystemOne,
    TargetLanguage, ThemeId, UpdateMode,
};


/// Global, persisted app configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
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
    /// Only used by the legacy serial path (`ReviewMode::Always`); the parallel
    /// path replaces it with a JoinSet worker pool.
    #[serde(default = "default_true")]
    pub parallel_lookahead: bool,
    /// Parallel translator workers per chapter (JoinSet + Semaphore).
    #[serde(default = "default_parallel_workers")]
    pub parallel_workers: usize,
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
    /// HTTP referer/title sent to OpenRouter (ranking headers).
    pub referer: Option<String>,
    pub title: Option<String>,
    /// Persisted OpenRouter API key, captured at first launch. The environment
    /// variables HONYA_API_KEY / OPENROUTER_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Persisted Tokenrouter API key. Env HONYA_TOKENROUTER_API_KEY /
    /// TOKENROUTER_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenrouter_api_key: Option<String>,
    /// Persisted OpenCodeGo API key. Env HONYA_OPENCODE_API_KEY /
    /// OPENCODE_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_api_key: Option<String>,
    /// Persisted Google Gemini API key. Env HONYA_GOOGLE_API_KEY / GEMINI_API_KEY
    /// / GOOGLE_API_KEY override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_api_key: Option<String>,
    /// Persisted Cloudflare account id for Workers AI. Env
    /// HONYA_CLOUDFLARE_ACCOUNT_ID / CLOUDFLARE_ACCOUNT_ID / CF_ACCOUNT_ID
    /// override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloudflare_account_id: Option<String>,
    /// Persisted Cloudflare API token for Workers AI. Env
    /// HONYA_CLOUDFLARE_API_TOKEN / CLOUDFLARE_API_TOKEN / CLOUDFLARE_API_KEY /
    /// CF_API_TOKEN override this when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloudflare_api_token: Option<String>,
    /// Persisted TypeSafe API key for the System One review gate. Env
    /// HONYA_TYPESAFE_API_KEY / TYPESAFE_API_KEY override this when set. Only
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
    /// Codex OAuth tokens; config.json is written 0600.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_auth: Option<crate::codex::CodexAuth>,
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
            models: ModelSet::default(),
            max_attempts: 2,
            chunk_target_tokens: 2500,
            chunk_hard_cap_tokens: 3400,
            continuity_sentences: 3,
            parallel_lookahead: true,
            parallel_workers: default_parallel_workers(),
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
            referer: Some("https://github.com/altqx/honya".into()),
            title: Some("honya".into()),
            api_key: None,
            tokenrouter_api_key: None,
            opencode_api_key: None,
            google_api_key: None,
            cloudflare_account_id: None,
            cloudflare_api_token: None,
            typesafe_api_key: None,
            system_one: SystemOne::default(),
            theme: ThemeId::default(),
            onboarded: false,
            update_mode: UpdateMode::default(),
            release_channel: ReleaseChannel::default(),
            service_tier: None,
            prepass_extract: false,
            coherence_check: false,
            bilingual_epub: false,
            account: None,
            codex_auth: None,
        }
    }
}

impl AppConfig {
    /// Worker count clamped to the supported range (spec: 1..=8).
    pub fn parallel_workers_clamped(&self) -> usize {
        self.parallel_workers.clamp(1, 8)
    }

    /// Active per-request HTTP timeout, honoring the persisted config.
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.request_timeout_secs.max(1))
    }
}

