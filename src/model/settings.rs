//! Run modes, theme/update channels, languages and tiers (from model.rs; unchanged).

use serde::{Deserialize, Serialize};

use super::models::{DecisionsProvider, cycle_in};

/// How the System One review gate takes part in the review step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewGateMode {
    /// No gate — every chunk goes to the LLM reviewer.
    #[default]
    Off,
    /// Screen every chunk first; only a deferred chunk reaches the LLM reviewer.
    Gate,
    /// The gate *is* the reviewer; feedback is synthesized from the failing axes.
    Standalone,
}

impl ReviewGateMode {
    pub fn label(self) -> &'static str {
        match self {
            ReviewGateMode::Off => "off",
            ReviewGateMode::Gate => "gate",
            ReviewGateMode::Standalone => "standalone",
        }
    }

    pub const ALL: [Self; 3] = [Self::Off, Self::Gate, Self::Standalone];

    pub fn cycled(self, forward: bool) -> Self {
        cycle_in(&Self::ALL, self, forward)
    }

    pub fn is_on(self) -> bool {
        !matches!(self, ReviewGateMode::Off)
    }
}

/// How much of the review step the deterministic Rust guard takes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewMode {
    /// Guard screens every chunk; a PASS saves, a FAIL gets one repair call.
    #[default]
    GuardFallback,
    /// Every chunk goes through the LLM reviewer (legacy serial path).
    Always,
    /// Serial path, but a low-risk clean draft skips the LLM reviewer
    /// (M5: Guard + heuristic risk score gates the call). Opt-in; anything
    /// uncertain fails open to a full review.
    Selective,
}

impl ReviewMode {
    pub fn label(self) -> &'static str {
        match self {
            ReviewMode::GuardFallback => "guard-fallback",
            ReviewMode::Always => "always",
            ReviewMode::Selective => "selective",
        }
    }

    pub const ALL: [Self; 3] = [Self::GuardFallback, Self::Always, Self::Selective];

    pub fn cycled(self, forward: bool) -> Self {
        cycle_in(&Self::ALL, self, forward)
    }
}

/// When chapter terminology is synced into GLOSSARY/CHARACTERS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OrchestratorMode {
    /// One bundled pre-sync call per chapter before any chunk translates.
    #[default]
    ChapterPreSync,
    /// Legacy per-chunk metadata turns.
    PerChunk,
}

impl OrchestratorMode {
    pub fn label(self) -> &'static str {
        match self {
            OrchestratorMode::ChapterPreSync => "chapter-pre-sync",
            OrchestratorMode::PerChunk => "per-chunk",
        }
    }

    pub const ALL: [Self; 2] = [Self::ChapterPreSync, Self::PerChunk];

    pub fn cycled(self, forward: bool) -> Self {
        cycle_in(&Self::ALL, self, forward)
    }
}

fn default_system_one_model() -> String {
    DecisionsProvider::OpenRouter.default_model().to_string()
}

fn default_system_one_confidence() -> f64 {
    0.8
}

/// One independently switchable System One judgement. The review gate is not a
/// member: it is tri-state (`ReviewGateMode`) and keeps its own row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemOneFeature {
    Audit,
    Continuity,
    EntityAlignment,
    Segmentation,
    ReferenceScope,
}

impl SystemOneFeature {
    pub const ALL: [SystemOneFeature; 5] = [
        SystemOneFeature::Audit,
        SystemOneFeature::Continuity,
        SystemOneFeature::EntityAlignment,
        SystemOneFeature::Segmentation,
        SystemOneFeature::ReferenceScope,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SystemOneFeature::Audit => "Semantic audit",
            SystemOneFeature::Continuity => "Continuity echo",
            SystemOneFeature::EntityAlignment => "Character alignment",
            SystemOneFeature::Segmentation => "Chapter segmentation",
            SystemOneFeature::ReferenceScope => "Reference scoping",
        }
    }

    pub fn desc(self) -> &'static str {
        match self {
            SystemOneFeature::Audit => {
                "Judges transliteration glosses and pronoun frames instead of matching word lists"
            }
            SystemOneFeature::Continuity => {
                "Catches a reworded echo of the continuity tail, not just a verbatim copy"
            }
            SystemOneFeature::EntityAlignment => {
                "Decides whether two roster entries are the same person before merging"
            }
            SystemOneFeature::Segmentation => {
                "Classifies EPUB spine pages at import instead of per-publisher heuristics"
            }
            SystemOneFeature::ReferenceScope => {
                "Ranks glossary/character entries by relevance when a chunk overflows the cap"
            }
        }
    }
}

/// System One (Jev) settings: one master switch, one transport, and a toggle per
/// judgement. `enabled` gates every feature, so turning it off restores the
/// deterministic code path everywhere in one keystroke.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SystemOne {
    /// Master switch. Off means no decisions call is ever made, whatever the
    /// per-feature toggles say.
    pub enabled: bool,
    pub provider: DecisionsProvider,
    pub model: String,
    /// Confidence a judgement must clear before it is acted on.
    pub min_confidence: f64,
    pub review_gate: ReviewGateMode,
    pub audit: bool,
    pub continuity: bool,
    pub entity_alignment: bool,
    pub segmentation: bool,
    pub reference_scope: bool,
}

/// Deserialization shape accepting both the current `system_one` object and the
/// pre-`system_one` `review_gate` one (which carried `mode` instead of
/// `review_gate` and knew nothing of the other features).
#[derive(Deserialize)]
struct SystemOneWire {
    enabled: Option<bool>,
    provider: Option<DecisionsProvider>,
    model: Option<String>,
    min_confidence: Option<f64>,
    review_gate: Option<ReviewGateMode>,
    /// Legacy name for `review_gate`; its presence identifies the old shape.
    mode: Option<ReviewGateMode>,
    audit: Option<bool>,
    continuity: Option<bool>,
    entity_alignment: Option<bool>,
    segmentation: Option<bool>,
    reference_scope: Option<bool>,
}

impl<'de> Deserialize<'de> for SystemOne {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let w = SystemOneWire::deserialize(d)?;
        // An upgraded config keeps exactly the behaviour it had: the gate as
        // configured, every judgement added since then off until asked for.
        let legacy = w.mode.is_some();
        let review_gate = w.review_gate.or(w.mode).unwrap_or_default();
        let feature_default = !legacy;
        Ok(SystemOne {
            enabled: w
                .enabled
                .unwrap_or(if legacy { review_gate.is_on() } else { true }),
            provider: w.provider.unwrap_or_default(),
            model: w.model.unwrap_or_else(default_system_one_model),
            min_confidence: w
                .min_confidence
                .unwrap_or_else(default_system_one_confidence),
            review_gate,
            audit: w.audit.unwrap_or(feature_default),
            continuity: w.continuity.unwrap_or(feature_default),
            entity_alignment: w.entity_alignment.unwrap_or(feature_default),
            segmentation: w.segmentation.unwrap_or(feature_default),
            reference_scope: w.reference_scope.unwrap_or(feature_default),
        })
    }
}

impl Default for SystemOne {
    fn default() -> Self {
        Self {
            // Opt-in as a whole, but every feature pre-armed, so one switch
            // turns the suite on.
            enabled: false,
            provider: DecisionsProvider::default(),
            model: default_system_one_model(),
            min_confidence: default_system_one_confidence(),
            review_gate: ReviewGateMode::default(),
            audit: true,
            continuity: true,
            entity_alignment: true,
            segmentation: true,
            reference_scope: true,
        }
    }
}

impl SystemOne {
    /// Switch transport, replacing the model id only when it was left at the old
    /// transport's default — the two id namespaces are not interchangeable.
    pub fn switch_provider(&mut self, next: DecisionsProvider) {
        if self.model.trim().is_empty() || self.model == self.provider.default_model() {
            self.model = next.default_model().to_string();
        }
        self.provider = next;
    }

    /// Clamped to a sane probability; a malformed config must not wedge a
    /// judgement permanently open (0.0) or permanently shut (>1.0).
    pub fn confidence_threshold(&self) -> f64 {
        self.min_confidence.clamp(0.0, 1.0)
    }

    /// The effective gate mode: `Off` whenever the master switch is.
    pub fn review_gate_mode(&self) -> ReviewGateMode {
        if self.enabled {
            self.review_gate
        } else {
            ReviewGateMode::Off
        }
    }

    /// A feature's own toggle, ignoring the master switch — what Settings shows
    /// on its row. Use [`SystemOne::feature`] to decide whether to actually run.
    pub fn armed(&self, f: SystemOneFeature) -> bool {
        match f {
            SystemOneFeature::Audit => self.audit,
            SystemOneFeature::Continuity => self.continuity,
            SystemOneFeature::EntityAlignment => self.entity_alignment,
            SystemOneFeature::Segmentation => self.segmentation,
            SystemOneFeature::ReferenceScope => self.reference_scope,
        }
    }

    pub fn feature(&self, f: SystemOneFeature) -> bool {
        let on = match f {
            SystemOneFeature::Audit => self.audit,
            SystemOneFeature::Continuity => self.continuity,
            SystemOneFeature::EntityAlignment => self.entity_alignment,
            SystemOneFeature::Segmentation => self.segmentation,
            SystemOneFeature::ReferenceScope => self.reference_scope,
        };
        self.enabled && on
    }

    pub fn feature_mut(&mut self, f: SystemOneFeature) -> &mut bool {
        match f {
            SystemOneFeature::Audit => &mut self.audit,
            SystemOneFeature::Continuity => &mut self.continuity,
            SystemOneFeature::EntityAlignment => &mut self.entity_alignment,
            SystemOneFeature::Segmentation => &mut self.segmentation,
            SystemOneFeature::ReferenceScope => &mut self.reference_scope,
        }
    }

    /// Whether anything at all would call the decisions backend. Building the
    /// client is pointless otherwise.
    pub fn any_feature_on(&self) -> bool {
        self.enabled
            && (self.review_gate.is_on() || SystemOneFeature::ALL.iter().any(|f| self.feature(*f)))
    }
}

/// Selectable color theme. Pure data (keeps `model.rs` dependency-free); the
/// palettes and labels live in `theme.rs`, keyed by `ThemeId::build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    #[default]
    Washi,
    SolarizedLight,
    Sumi,
    /// Adaptive: inherits the host terminal's own ANSI colors.
    Terminal,
    Gruvbox,
    Nord,
    TokyoNight,
    Dracula,
    Catppuccin,
    SolarizedDark,
    Everforest,
    RosePine,
}

/// Which icon repertoire the UI draws from. Pure data (keeps `model.rs`
/// dependency-free); the tables live in `ui::glyphs`, keyed by conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GlyphId {
    /// The full Unicode repertoire (default).
    #[default]
    Unicode,
    /// Unambiguously single-column ASCII, for narrow fonts or CJK locales
    /// that widen the geometric shapes.
    Ascii,
    /// Nerd Font icons where mapped, Unicode elsewhere.
    Nerd,
}

impl GlyphId {
    /// All repertoires, in cycle order.
    pub const ALL: [GlyphId; 3] = [GlyphId::Unicode, GlyphId::Ascii, GlyphId::Nerd];

    /// Short label for the Settings line.
    pub fn label(self) -> &'static str {
        match self {
            GlyphId::Unicode => "Unicode",
            GlyphId::Ascii => "ASCII",
            GlyphId::Nerd => "Nerd",
        }
    }

    /// The next repertoire (for the Settings stepper).
    pub fn cycled(self, forward: bool) -> Self {
        let i = Self::ALL.iter().position(|&g| g == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }

    /// Index of this id within [`Self::ALL`] (0 if somehow absent).
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&g| g == self).unwrap_or(0)
    }
}

/// How shoya handles a newer release found at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    /// Download, verify, and install the update in the background at launch; the
    /// new binary goes live on the next start. This is the default.
    #[default]
    Auto,
    /// Leave the install to the user — only surface a "shoya update" hint when a
    /// newer release exists (the pre-0.1.12 behavior).
    Notify,
}

impl UpdateMode {
    /// Short label for the Settings line.
    pub fn label(self) -> &'static str {
        match self {
            UpdateMode::Auto => "On startup",
            UpdateMode::Notify => "Notify only",
        }
    }

    /// The other mode (for the Settings toggle).
    pub fn toggled(self) -> Self {
        match self {
            UpdateMode::Auto => UpdateMode::Notify,
            UpdateMode::Notify => UpdateMode::Auto,
        }
    }
}

/// Which line of builds the self-updater tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    /// Prebuilt binaries from GitHub Releases (the default).
    #[default]
    Stable,
    /// Latest `main` commit, built from source on this machine with the local
    /// Rust toolchain. Updates arrive per-commit, same auto/notify behavior.
    Dev,
}

impl ReleaseChannel {
    /// Short label for the Settings line.
    pub fn label(self) -> &'static str {
        match self {
            ReleaseChannel::Stable => "Stable",
            ReleaseChannel::Dev => "Dev (latest git)",
        }
    }

    /// The other channel (for the Settings toggle).
    pub fn toggled(self) -> Self {
        match self {
            ReleaseChannel::Stable => ReleaseChannel::Dev,
            ReleaseChannel::Dev => ReleaseChannel::Stable,
        }
    }
}

/// OpenRouter/OpenAI `service_tier` request parameter, trading latency for cost.
/// Stored as `Option` in `AppConfig`: `None` omits the field entirely so the
/// provider applies its own default; `Some(_)` sends the chosen tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceTier {
    /// Slower, cheaper batch tier (`"flex"`).
    Flex,
    /// Faster, higher-priority tier (`"priority"`).
    Priority,
}

impl ServiceTier {
    /// Short label for the Settings line.
    pub fn label(this: Option<Self>) -> &'static str {
        match this {
            None => "Off",
            Some(ServiceTier::Flex) => "Flex",
            Some(ServiceTier::Priority) => "Priority",
        }
    }

    /// Cycle through Off → Flex → Priority for the Settings toggle.
    pub fn cycled(this: Option<Self>) -> Option<Self> {
        match this {
            None => Some(ServiceTier::Flex),
            Some(ServiceTier::Flex) => Some(ServiceTier::Priority),
            Some(ServiceTier::Priority) => None,
        }
    }

    /// One-line trade-off hint shown under the Settings line.
    pub fn desc(this: Option<Self>) -> &'static str {
        match this {
            None => "requests use each provider's standard tier",
            Some(ServiceTier::Flex) => "~50% cheaper, slower; standard rate if model lacks tiers",
            Some(ServiceTier::Priority) => "faster, costs more; standard rate if model lacks tiers",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TargetLanguage {
    Thai,
    English,
    #[default]
    German,
}

impl TargetLanguage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thai => "Thai",
            Self::English => "English",
            Self::German => "German",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Thai => "th",
            Self::English => "en",
            Self::German => "de",
        }
    }

    /// UI language cycle: German and English only. Thai stays a parseable
    /// variant for legacy project/config data but is no longer selectable.
    pub fn cycled(self) -> Self {
        match self {
            Self::Thai => Self::English,
            Self::English => Self::German,
            Self::German => Self::English,
        }
    }
}

/// The language a project's raw chapters are written in. Stored per project
/// (PROJECT.md data block); auto-detected at import, defaulting to Auto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SourceLanguage {
    /// Unresolved (legacy data, or detection found nothing to hold on to).
    #[default]
    Auto,
    English,
    German,
    Chinese,
    Japanese,
    Korean,
}

impl SourceLanguage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::English => "English",
            Self::German => "German",
            Self::Chinese => "Chinese",
            Self::Japanese => "Japanese",
            Self::Korean => "Korean",
        }
    }

    /// Raw-pane header label in the Reader, e.g. `English (Source)`.
    pub fn raw_label(self) -> String {
        format!("{} (Source)", self.label())
    }

    /// Effective source for prompt/audit branching: Auto is legacy data and
    /// behaves like Japanese (all legacy projects are JP imports).
    pub fn effective(self) -> Self {
        match self {
            Self::Auto => Self::Japanese,
            other => other,
        }
    }

    /// True for Japanese and for unresolved Auto (legacy default).
    pub fn is_japanese(self) -> bool {
        matches!(self.effective(), Self::Japanese)
    }

    /// Local script-distribution heuristic over the raw text — no LLM.
    /// Hiragana/Katakana decide Japanese, Hangul decides Korean, a Han
    /// majority decides Chinese; otherwise a German/English word/umlaut
    /// heuristic, falling back to Auto when there is nothing to hold on to.
    pub fn detect(text: &str) -> Self {
        let mut hiragana_katakana = 0u32;
        let mut hangul = 0u32;
        let mut han = 0u32;
        let mut latin = 0u32;
        let mut umlaut = 0u32;
        for ch in text.chars() {
            match ch {
                '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' => hiragana_katakana += 1,
                '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' => hangul += 1,
                '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' => han += 1,
                'ä' | 'ö' | 'ü' | 'Ä' | 'Ö' | 'Ü' | 'ß' => {
                    umlaut += 1;
                    latin += 1;
                }
                _ if ch.is_ascii_alphabetic() => latin += 1,
                _ => {}
            }
        }
        if hiragana_katakana > 0 {
            return Self::Japanese;
        }
        if hangul > 0 {
            return Self::Korean;
        }
        let script = hiragana_katakana + hangul + han + latin;
        if han > 0 && u64::from(han) * 2 >= u64::from(script) {
            return Self::Chinese;
        }
        if latin == 0 {
            return Self::Auto;
        }
        if umlaut > 0 {
            return Self::German;
        }
        // Common German function words disambiguate umlaut-free prose.
        let lower = text.to_lowercase();
        const GERMAN_MARKERS: [&str; 8] = [
            " der ", " die ", " das ", " und ", " ist ", " ein ", " nicht ", " mit ",
        ];
        if GERMAN_MARKERS.iter().any(|m| lower.contains(m)) {
            return Self::German;
        }
        Self::English
    }
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

    #[test]
    fn gate_modes_cycle_and_report() {
        assert_eq!(ReviewGateMode::default(), ReviewGateMode::Off);
        assert!(!ReviewGateMode::Off.is_on());
        assert!(ReviewGateMode::Gate.is_on() && ReviewGateMode::Standalone.is_on());
        assert_eq!(ReviewGateMode::Off.label(), "off");
        assert_eq!(ReviewGateMode::Standalone.cycled(true), ReviewGateMode::Off);
        assert_eq!(
            ReviewGateMode::Off.cycled(false),
            ReviewGateMode::Standalone
        );
        assert_eq!(ReviewGateMode::ALL.len(), 3);
    }

    #[test]
    fn review_and_orchestrator_modes_cycle() {
        assert_eq!(ReviewMode::default(), ReviewMode::GuardFallback);
        assert_eq!(ReviewMode::GuardFallback.label(), "guard-fallback");
        assert_eq!(
            ReviewMode::Selective.cycled(true),
            ReviewMode::GuardFallback
        );
        assert_eq!(ReviewMode::Always.cycled(true), ReviewMode::Selective);
        assert_eq!(
            OrchestratorMode::default(),
            OrchestratorMode::ChapterPreSync
        );
        assert_eq!(OrchestratorMode::PerChunk.label(), "per-chunk");
        assert_eq!(
            OrchestratorMode::PerChunk.cycled(true),
            OrchestratorMode::ChapterPreSync
        );
    }

    #[test]
    fn system_one_features_cover_all_rows() {
        assert_eq!(SystemOneFeature::ALL.len(), 5);
        let labels: Vec<_> = SystemOneFeature::ALL
            .iter()
            .map(|f| (f.label(), f.desc()))
            .collect();
        assert!(labels.iter().all(|(l, d)| !l.is_empty() && !d.is_empty()));
        let mut seen = std::collections::HashSet::new();
        assert!(labels.iter().all(|(l, _)| seen.insert(l.to_string())));
    }

    #[test]
    fn system_one_default_is_opt_in_armed_suite() {
        let sys = SystemOne::default();
        assert!(!sys.enabled);
        assert!(!sys.any_feature_on());
        assert!(SystemOneFeature::ALL.iter().all(|f| sys.armed(*f)));
        assert_eq!(sys.review_gate_mode(), ReviewGateMode::Off);
        assert!((sys.confidence_threshold() - 0.8).abs() < f64::EPSILON);
        let mut enabled = sys;
        enabled.enabled = true;
        assert!(enabled.any_feature_on());
        assert_eq!(enabled.review_gate_mode(), ReviewGateMode::Off);
    }

    #[test]
    fn system_one_deserializes_modern_and_legacy_shapes() {
        let modern: SystemOne = serde_json::from_str(
            "{\"enabled\":true,\"review_gate\":\"standalone\",\"audit\":false}",
        )
        .unwrap();
        assert!(modern.enabled && modern.review_gate == ReviewGateMode::Standalone);
        assert!(!modern.audit && modern.continuity);
        // Legacy `mode` shape: gate preserved, judgements default off.
        let legacy: SystemOne = serde_json::from_str("{\"mode\":\"gate\"}").unwrap();
        assert_eq!(legacy.review_gate, ReviewGateMode::Gate);
        assert!(legacy.enabled);
        assert!(!legacy.audit && !legacy.reference_scope);
        // Empty object: enabled default true, gate off, features on.
        let empty: SystemOne = serde_json::from_str("{}").unwrap();
        assert!(empty.enabled && empty.review_gate == ReviewGateMode::Off && empty.audit);
    }

    #[test]
    fn settings_enums_label_cycle_and_toggle() {
        assert_eq!(ThemeId::default(), ThemeId::Washi);
        assert_eq!(GlyphId::default(), GlyphId::Unicode);
        assert_eq!(GlyphId::Unicode.cycled(true), GlyphId::Ascii);
        assert_eq!(GlyphId::Unicode.cycled(false), GlyphId::Nerd);
        assert_eq!(GlyphId::Nerd.index(), 2);
        assert_eq!(UpdateMode::default(), UpdateMode::Auto);
        assert_eq!(UpdateMode::Auto.toggled(), UpdateMode::Notify);
        assert_eq!(UpdateMode::Notify.toggled(), UpdateMode::Auto);
        assert_eq!(ReleaseChannel::default(), ReleaseChannel::Stable);
        assert_eq!(ReleaseChannel::Stable.toggled(), ReleaseChannel::Dev);
        assert_eq!(ServiceTier::label(None), "Off");
        assert_eq!(ServiceTier::cycled(None), Some(ServiceTier::Flex));
        assert_eq!(ServiceTier::cycled(Some(ServiceTier::Priority)), None);
        assert!(!ServiceTier::desc(None).is_empty());
    }

    #[test]
    fn target_language_codes_and_cycle() {
        assert_eq!(TargetLanguage::default(), TargetLanguage::German);
        assert_eq!(TargetLanguage::German.code(), "de");
        assert_eq!(TargetLanguage::English.label(), "English");
        assert_eq!(TargetLanguage::German.cycled(), TargetLanguage::English);
        assert_eq!(TargetLanguage::English.cycled(), TargetLanguage::German);
        assert_eq!(TargetLanguage::Thai.cycled(), TargetLanguage::English);
    }

    #[test]
    fn source_language_detects_scripts_and_resolves_legacy() {
        assert_eq!(
            SourceLanguage::detect("彼女は笑った"),
            SourceLanguage::Japanese
        );
        assert_eq!(
            SourceLanguage::detect("한글 테스트"),
            SourceLanguage::Korean
        );
        assert_eq!(
            SourceLanguage::detect("这是中文测试内容"),
            SourceLanguage::Chinese
        );
        assert_eq!(
            SourceLanguage::detect("Heute ist schön und das Wetter ist gut"),
            SourceLanguage::German
        );
        assert_eq!(SourceLanguage::detect("123 !@#"), SourceLanguage::Auto);
        assert_eq!(SourceLanguage::Auto.effective(), SourceLanguage::Japanese);
        assert!(SourceLanguage::Auto.is_japanese());
        assert!(!SourceLanguage::English.is_japanese());
        assert_eq!(SourceLanguage::German.raw_label(), "German (Source)");
    }

    #[test]
    fn mode_enums_serde_round_trip_kebab_case() {
        let mode = ReviewGateMode::Standalone;
        let s = serde_json::to_string(&mode).unwrap();
        assert_eq!(s, "\"standalone\"");
        assert_eq!(serde_json::from_str::<ReviewGateMode>(&s).unwrap(), mode);
        let tier = ServiceTier::Priority;
        let s = serde_json::to_string(&tier).unwrap();
        assert_eq!(serde_json::from_str::<ServiceTier>(&s).unwrap(), tier);
    }
}
