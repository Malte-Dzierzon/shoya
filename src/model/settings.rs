//! Run modes, theme/update channels, languages and tiers (from model.rs; unchanged).

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::language::{LanguageCode, profile_label_en};
use super::models::cycle_in;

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

/// Target language of a translation run: a [`LanguageCode`] newtype (U1),
/// so any registered (or generically handled) language is a target
/// without a new code-level variant. Transparent serde stores the short
/// code (`"de"`); legacy long forms (`"german"`, …) still parse through
/// `LanguageCode`'s legacy mapping. Default is German.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TargetLanguage(LanguageCode);

impl Default for TargetLanguage {
    fn default() -> Self {
        Self::GERMAN
    }
}

impl TargetLanguage {
    pub const THAI: Self = Self(LanguageCode::TH);
    pub const ENGLISH: Self = Self(LanguageCode::EN);
    pub const GERMAN: Self = Self(LanguageCode::DE);
    pub const FRENCH: Self = Self(LanguageCode::FR);

    /// Compatibility aliases for the pre-U1 variant names, so existing
    /// value-position uses (`TargetLanguage::German`) keep compiling.
    #[allow(non_upper_case_globals)]
    pub const Thai: Self = Self::THAI;
    #[allow(non_upper_case_globals)]
    pub const English: Self = Self::ENGLISH;
    #[allow(non_upper_case_globals)]
    pub const German: Self = Self::GERMAN;
    #[allow(non_upper_case_globals)]
    pub const French: Self = Self::FRENCH;

    pub fn new(code: LanguageCode) -> Self {
        Self(code)
    }

    pub fn code(&self) -> &LanguageCode {
        &self.0
    }

    /// Display name from the registry profile (`"German"`, `"French"`, …);
    /// the code itself for languages without a dedicated profile.
    pub fn label(&self) -> &str {
        profile_label_en(&self.0)
    }

    /// UI language cycle: German and English only. Thai stays parseable
    /// legacy data but is no longer selectable; any other code (French,
    /// generic codes) cycles to English, as Thai always did.
    pub fn cycled(self) -> Self {
        if self == Self::ENGLISH {
            Self::GERMAN
        } else {
            Self::ENGLISH
        }
    }
}

impl From<LanguageCode> for TargetLanguage {
    fn from(code: LanguageCode) -> Self {
        Self(code)
    }
}

/// The language a project's raw chapters are written in. Stored per project
/// (PROJECT.md data block); auto-detected at import, defaulting to Auto.
/// `Known` carries the canonical [`LanguageCode`] (U1); `"auto"` is the
/// unresolved legacy form. Serde stores short codes and still parses the
/// legacy long forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceLanguage {
    /// Unresolved (legacy data, or detection found nothing to hold on to).
    #[default]
    Auto,
    Known(LanguageCode),
}

impl SourceLanguage {
    /// Compatibility aliases for the pre-U1 variant values, so existing
    /// value-position uses (`SourceLanguage::Japanese`) keep compiling.
    #[allow(non_upper_case_globals)]
    pub const English: Self = Self::Known(LanguageCode::EN);
    #[allow(non_upper_case_globals)]
    pub const German: Self = Self::Known(LanguageCode::DE);
    #[allow(non_upper_case_globals)]
    pub const Chinese: Self = Self::Known(LanguageCode::ZH);
    #[allow(non_upper_case_globals)]
    pub const Japanese: Self = Self::Known(LanguageCode::JA);
    #[allow(non_upper_case_globals)]
    pub const Korean: Self = Self::Known(LanguageCode::KO);

    pub const fn known(code: LanguageCode) -> Self {
        Self::Known(code)
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Auto => "Auto",
            Self::Known(code) => profile_label_en(code),
        }
    }

    /// Raw-pane header label in the Reader, e.g. `English (Source)`.
    pub fn raw_label(&self) -> String {
        format!("{} (Source)", self.label())
    }

    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn known_code(&self) -> Option<&LanguageCode> {
        match self {
            Self::Auto => None,
            Self::Known(code) => Some(code),
        }
    }

    /// Effective source for prompt/audit branching: Auto is legacy data and
    /// behaves like Japanese (all legacy projects are JP imports). This
    /// silent fallback is legacy behaviour kept for now — U5 (wave 2)
    /// replaces it with honest auto semantics.
    pub fn effective(&self) -> Self {
        match self {
            Self::Auto => Self::Japanese,
            Self::Known(code) => Self::Known(*code),
        }
    }

    /// True for Japanese (by primary subtag) and for unresolved Auto
    /// (legacy default).
    pub fn is_japanese(&self) -> bool {
        match self {
            Self::Auto => true,
            Self::Known(code) => code.primary_subtag() == "ja",
        }
    }

    /// Local script-distribution heuristic over the raw text — no LLM.
    /// Hiragana/Katakana decide Japanese, Hangul decides Korean, a Han
    /// majority decides Chinese; otherwise a German/English word/umlaut
    /// heuristic, falling back to Auto when there is nothing to hold on to.
    pub fn detect(text: &str) -> Self {
        let mut hiragana_katakana = 0u32;
        let mut han = 0u32;
        let mut hangul = 0u32;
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

impl Serialize for SourceLanguage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Known(code) => code.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SourceLanguage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        if raw.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        LanguageCode::new(&raw)
            .map(Self::Known)
            .map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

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
    fn service_tier_serde_round_trip() {
        let tier = ServiceTier::Priority;
        let s = serde_json::to_string(&tier).unwrap();
        assert_eq!(serde_json::from_str::<ServiceTier>(&s).unwrap(), tier);
    }
}
