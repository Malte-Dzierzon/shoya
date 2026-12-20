//! Run modes, theme/update channels, languages and tiers (from model.rs; unchanged).

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::language::{LanguageCode, profile_label_en};
use super::models::cycle_in;

/// Once-per-process gate for the Auto-unresolved warning in
/// [`SourceLanguage::resolve_for_text`]: the first unresolved text of a
/// run warns on the debug bus, every later one is silently swallowed —
/// the hot per-chunk path otherwise re-emits the identical configuration
/// warning hundreds of times per chapter. A fresh process re-arms.
static AUTO_UNRESOLVED_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Claim the unresolved-Auto warning slot on `gate`: `true` for the
/// first caller only, `false` for every later one.
fn claim_auto_unresolved_warning(gate: &std::sync::atomic::AtomicBool) -> bool {
    !gate.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// Test-only re-arm of the once-per-process unresolved-Auto warning
/// gate, so visibility pins can observe the first warning even when a
/// parallel test already claimed the slot in this process.
#[cfg(test)]
pub(crate) fn reset_auto_unresolved_warning_for_tests() {
    AUTO_UNRESOLVED_WARNED.store(false, std::sync::atomic::Ordering::Relaxed);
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
    pub const JAPANESE: Self = Self(LanguageCode::JA);
    pub const CHINESE: Self = Self(LanguageCode::ZH);
    pub const KOREAN: Self = Self(LanguageCode::KO);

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
    #[allow(non_upper_case_globals)]
    pub const Japanese: Self = Self::JAPANESE;
    #[allow(non_upper_case_globals)]
    pub const Chinese: Self = Self::CHINESE;
    #[allow(non_upper_case_globals)]
    pub const Korean: Self = Self::KOREAN;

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

    /// Selectable target languages in UI cycle order: exactly the
    /// dedicated-profile set (`language.rs` `dedicated_profile`:
    /// th/en/de/fr/ja/zh/ko) in fixed order `de → en → fr → ja → zh → ko →
    /// th`. Thai is included: its profile is fully dedicated (pack,
    /// reviewer, prepass and coherence rules plus Thai script data in
    /// `THAI_PROFILE`), and its earlier exclusion from the cycle traced
    /// to the DE/EN-only UI decision taken when German was added
    /// (90c43f4), not to any functional gap — the empty `th.json`
    /// catalog merely falls back to English (`agents/language.rs`).
    pub const ALL: [Self; 7] = [
        Self::GERMAN,
        Self::ENGLISH,
        Self::FRENCH,
        Self::JAPANESE,
        Self::CHINESE,
        Self::KOREAN,
        Self::THAI,
    ];

    /// Next (`forward`) or previous language in [`Self::ALL`], wrapping at
    /// both ends. A code outside the cycle (a generic or unknown code such
    /// as `es`) lands on the first entry — German, the default — in both
    /// directions, rather than stepping away from index 0 as `cycle_in`
    /// would for a missing value.
    pub fn cycled(self, forward: bool) -> Self {
        let i = match Self::ALL.iter().position(|&l| l == self) {
            Some(i) => i,
            None => return Self::ALL[0],
        };
        let n = Self::ALL.len();
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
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

    /// Legacy compatibility only: Auto resolves to Japanese here. This
    /// is kept so old stored/serialized data keeps its historical
    /// meaning, but it must NOT be used on live paths — pipeline,
    /// prompt, audit, TM and resume code resolves through
    /// [`Self::resolve_for_text`] (or [`Self::code_or_undetermined`]
    /// where no text is at hand) so an unresolved project never runs
    /// silently as Japanese (U5, OQ1 a+c: concrete `ja` data in legacy
    /// JP projects is unaffected).
    pub fn effective(&self) -> Self {
        match self {
            Self::Auto => Self::Japanese,
            Self::Known(code) => Self::Known(*code),
        }
    }

    /// True only for a concrete Japanese source. Unresolved Auto is
    /// not Japanese: callers must not apply Japanese-only handling to
    /// it (U5).
    pub fn is_japanese(&self) -> bool {
        match self {
            Self::Auto => false,
            Self::Known(code) => code.primary_subtag() == "ja",
        }
    }

    /// Honest runtime resolution against a concrete source text:
    /// `Known(c)` stays `c`; `Auto` runs [`Self::detect`] over the text
    /// and takes its concrete result when detection decides. When
    /// nothing in the text decides (kanji-only Han, signal-free Latin,
    /// empty), the generic undetermined code ([`LanguageCode::UND`])
    /// is returned and a warning is recorded on the debug bus — once
    /// per process, later unresolved texts stay silent — never a
    /// silent Japanese (or Chinese/English) assumption.
    pub fn resolve_for_text(&self, text: &str) -> LanguageCode {
        match self {
            Self::Known(code) => *code,
            Self::Auto => match Self::detect(text).known_code() {
                Some(code) => *code,
                None => {
                    if claim_auto_unresolved_warning(&AUTO_UNRESOLVED_WARNED) {
                        crate::debug::bus::global().record_log(
                            "warn",
                            "Auto source language unresolved for this text \
                             (detect: no decisive script/word signal); binding as \
                             generic undetermined code `und` instead of assuming a language",
                        );
                    }
                    LanguageCode::UND
                }
            },
        }
    }

    /// Textless resolution for bindings that carry no source text
    /// (project-level TM/resume discriminators): `Known(c)` stays `c`;
    /// `Auto` binds the generic undetermined code instead of silently
    /// becoming Japanese via [`Self::effective`].
    pub fn code_or_undetermined(&self) -> LanguageCode {
        match self {
            Self::Known(code) => *code,
            Self::Auto => LanguageCode::UND,
        }
    }

    /// Local script-distribution heuristic over the raw text — no LLM.
    /// Script-decisive ranges first: kana decides Japanese, Hangul
    /// Korean, and — unless Han text outnumbers them (a Chinese chapter
    /// quoting a few Thai characters stays Chinese) — Thai/Arabic/
    /// Hebrew/Devanagari decide `th`/`ar`/`he`/`hi` (U19). A Han
    /// majority decides Chinese only with a simplified/traditional-
    /// exclusive glyph ([`HAN_ZH_DISTINCTIVE`]): Han script alone cannot
    /// separate kanji-only Japanese from Chinese, so glyph-ambiguous
    /// Han-only text stays Auto instead of taking a ZH default (U5).
    /// Latin text needs a German/English function-word signal (umlauts
    /// decide German); bare Latin (French, Spanish, names, a lone word)
    /// stays Auto rather than defaulting to English — the pre-U19
    /// fallback returned English for every signal-free Latin text.
    pub fn detect(text: &str) -> Self {
        let mut hiragana_katakana = 0u32;
        let mut han = 0u32;
        let mut han_zh_distinctive = 0u32;
        let mut hangul = 0u32;
        let mut thai = 0u32;
        let mut arabic = 0u32;
        let mut hebrew = 0u32;
        let mut devanagari = 0u32;
        let mut latin = 0u32;
        let mut umlaut = 0u32;
        for ch in text.chars() {
            match ch {
                '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' => hiragana_katakana += 1,
                '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' => hangul += 1,
                '\u{0E00}'..='\u{0E7F}' => thai += 1,
                '\u{0600}'..='\u{06FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' => {
                    arabic += 1
                }
                '\u{0590}'..='\u{05FF}' => hebrew += 1,
                '\u{0900}'..='\u{097F}' => devanagari += 1,
                '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' => {
                    han += 1;
                    if HAN_ZH_DISTINCTIVE.contains(&ch) {
                        han_zh_distinctive += 1;
                    }
                }
                'ä' | 'ö' | 'ü' | 'Ä' | 'Ö' | 'Ü' | 'ß' => {
                    umlaut += 1;
                    latin += 1;
                }
                '\u{00C0}'..='\u{024F}' if ch.is_alphabetic() => latin += 1,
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
        if thai > 0 && thai >= han {
            return Self::Known(LanguageCode::TH);
        }
        if arabic > 0 && arabic >= han {
            return Self::Known(LanguageCode::AR);
        }
        if hebrew > 0 && hebrew >= han {
            return Self::Known(LanguageCode::HE);
        }
        if devanagari > 0 && devanagari >= han {
            return Self::Known(LanguageCode::HI);
        }
        let script = hiragana_katakana + hangul + han + thai + arabic + hebrew + devanagari + latin;
        if han > 0 && u64::from(han) * 2 >= u64::from(script) {
            return if han_zh_distinctive > 0 {
                Self::Chinese
            } else {
                Self::Auto
            };
        }
        if latin == 0 {
            return Self::Auto;
        }
        if umlaut > 0 {
            return Self::German;
        }
        let (de_score, en_score) = latin_function_word_scores(text);
        if de_score > 0 && de_score > en_score {
            return Self::German;
        }
        if en_score >= 2 && en_score > de_score {
            return Self::English;
        }
        Self::Auto
    }
}

/// Han glyphs occurring only in Chinese orthography (simplified-only
/// forms first, then the traditional-only forms that never appear as
/// Japanese kanji). Glyphs shared with Japanese shinjitai (学/国/書) or
/// identical in Japanese (門/開/問) are deliberately absent: they cannot
/// separate kanji-only Japanese from Chinese, so their presence alone
/// keeps a Han-majority text at Auto (U5).
const HAN_ZH_DISTINCTIVE: &[char] = &[
    '这', '些', '吗', '们', '说', '话', '谢', '时', '间', '现', '汉', '语', '长', '发', '开', '关',
    '门', '问', '进', '远', '边', '达', '迟', '运', '声', '还', '的', '呢', '吧', '个', '为', '么',
    '测', '试', '這', '說', '麼', '們', '邊', '聲', '裡', '遲',
];

/// Whole-word German/English function-word occurrences in Latin text.
/// German markers are the pre-U19 substring set as whole tokens; English
/// needs at least two occurrences to win in [`SourceLanguage::detect`]
/// because single words like `a`/`in` occur across Latin languages.
fn latin_function_word_scores(text: &str) -> (u32, u32) {
    const GERMAN_MARKERS: [&str; 8] = ["der", "die", "das", "und", "ist", "ein", "nicht", "mit"];
    const ENGLISH_MARKERS: [&str; 29] = [
        "the", "a", "an", "and", "is", "was", "were", "are", "has", "have", "had", "will", "would",
        "can", "could", "should", "not", "of", "to", "in", "on", "at", "for", "with", "by", "from",
        "it", "this", "that",
    ];
    let lower = text.to_lowercase();
    let mut de_score = 0u32;
    let mut en_score = 0u32;
    for token in lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|token| !token.is_empty())
    {
        if GERMAN_MARKERS.contains(&token) {
            de_score += 1;
        }
        if ENGLISH_MARKERS.contains(&token) {
            en_score += 1;
        }
    }
    (de_score, en_score)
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
        // New registry-derived cycle (de→en→fr→ja→zh→ko→th): German still
        // steps to English, English now continues to French, and Thai —
        // selectable again via its dedicated profile — wraps to German.
        assert_eq!(TargetLanguage::German.cycled(true), TargetLanguage::English);
        assert_eq!(TargetLanguage::English.cycled(true), TargetLanguage::French);
        assert_eq!(TargetLanguage::Thai.cycled(true), TargetLanguage::German);
        assert_eq!(TargetLanguage::German.cycled(false), TargetLanguage::Thai);
    }

    #[test]
    fn target_language_cycle_walks_dedicated_languages_both_ways() {
        // The forward loop from the default visits exactly ALL, in order,
        // and closes after precisely ALL.len() steps.
        let mut visited = Vec::new();
        let mut cur = TargetLanguage::default();
        for _ in 0..TargetLanguage::ALL.len() {
            visited.push(cur);
            cur = cur.cycled(true);
        }
        assert_eq!(
            cur,
            TargetLanguage::default(),
            "forward loop must close after {} steps",
            TargetLanguage::ALL.len()
        );
        assert_eq!(visited, TargetLanguage::ALL);

        // Backward is the exact inverse of forward for every list member.
        for &l in &TargetLanguage::ALL {
            assert_eq!(l.cycled(true).cycled(false), l);
            assert_eq!(l.cycled(false).cycled(true), l);
        }

        // The cycle is derived from the dedicated profiles: every entry
        // resolves to one, so a future dedicated profile without a cycle
        // entry (or a cycle entry without a profile) fails here.
        for &l in &TargetLanguage::ALL {
            assert!(
                crate::model::profile_for(l.code()).has_dedicated,
                "{} must have a dedicated profile",
                l.code().as_str()
            );
        }

        // A generic code outside the cycle lands on the first entry (DE,
        // the default) in both directions.
        let es = TargetLanguage::new(LanguageCode::new("es").unwrap());
        assert_eq!(es.cycled(true), TargetLanguage::GERMAN);
        assert_eq!(es.cycled(false), TargetLanguage::GERMAN);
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
        assert!(!SourceLanguage::Auto.is_japanese());
        assert!(!SourceLanguage::English.is_japanese());
        assert_eq!(SourceLanguage::German.raw_label(), "German (Source)");
    }

    #[test]
    fn detect_covers_u19_scripts_and_honest_fallbacks() {
        // U19 script-decisive ranges.
        assert_eq!(
            SourceLanguage::detect("นี่คือเรื่องราวของเด็กชายคนหนึ่ง"),
            SourceLanguage::Known(LanguageCode::TH)
        );
        assert_eq!(
            SourceLanguage::detect("هذا هو النص العربي للاختبار هنا"),
            SourceLanguage::Known(LanguageCode::AR)
        );
        assert_eq!(
            SourceLanguage::detect("זהו טקסט בעברית לבדיקה"),
            SourceLanguage::Known(LanguageCode::HE)
        );
        assert_eq!(
            SourceLanguage::detect("यह हिंदी पाठ का परीक्षण है"),
            SourceLanguage::Known(LanguageCode::HI)
        );
        // A few quoted Thai characters do not flip a Chinese chapter.
        assert_eq!(
            SourceLanguage::detect("这是中文测试内容这是中文测试内容 นี่คือ"),
            SourceLanguage::Chinese
        );
        // Kanji-only text: no kana and no Chinese-exclusive glyph, so
        // Japanese cannot be separated from Chinese — Auto, no ZH default.
        assert_eq!(
            SourceLanguage::detect("学生学校先生図書館"),
            SourceLanguage::Auto
        );
        // Latin without a German/English function-word signal stays Auto
        // instead of defaulting to English.
        assert_eq!(
            SourceLanguage::detect("Bonjour le monde ceci est un texte"),
            SourceLanguage::Auto
        );
        assert_eq!(SourceLanguage::detect("Hello"), SourceLanguage::Auto);
        // Established regressions: umlaut-free German and English prose.
        assert_eq!(
            SourceLanguage::detect("Der Wind heulte und der Regen fiel."),
            SourceLanguage::German
        );
        assert_eq!(
            SourceLanguage::detect("The bright light fell across the quiet platform."),
            SourceLanguage::English
        );
    }

    #[test]
    fn resolve_for_text_detects_auto_and_warns_when_undecided() {
        // Known sources pass through untouched, whatever the text says.
        assert_eq!(
            SourceLanguage::German.resolve_for_text("彼女は笑った"),
            LanguageCode::DE
        );
        // Auto with Japanese text resolves by detection — recognized,
        // not guessed via the legacy effective() fallback.
        assert_eq!(
            SourceLanguage::Auto.resolve_for_text("彼女は笑った。強い光が差した。"),
            LanguageCode::JA
        );
        assert_eq!(
            SourceLanguage::Auto.resolve_for_text("นี่คือเรื่องราวของเด็กชายคนหนึ่ง"),
            LanguageCode::TH
        );
        // Auto with undecidable text: generic undetermined code plus a
        // visible warning record on the debug bus. The warning fires
        // once per process, so re-arm the gate first (a parallel test
        // may have claimed it); the feed assertions stay tail-based
        // because the ring is shared across tests.
        reset_auto_unresolved_warning_for_tests();
        let marker = "generic undetermined code `und`";
        assert_eq!(
            SourceLanguage::Auto.resolve_for_text("12345 … —"),
            LanguageCode::UND
        );
        // The bus feed is a capped ring (256) shared across parallel
        // tests, so a before/after count can saturate under churn;
        // assert the just-emitted warning is visible near the tail.
        let feed = crate::debug::bus::global().feed_lines();
        assert!(
            feed.iter().rev().take(64).any(|line| line.contains(marker)),
            "unresolved Auto must warn visibly"
        );
        // Exactly once per process: 1000 further unresolved calls add
        // no new warning record (the shared ring may evict under
        // parallel churn, so the count may only stay or drop).
        let before = feed.iter().filter(|line| line.contains(marker)).count();
        for _ in 0..1000 {
            assert_eq!(
                SourceLanguage::Auto.resolve_for_text("12345 … —"),
                LanguageCode::UND
            );
        }
        let after = crate::debug::bus::global()
            .feed_lines()
            .iter()
            .filter(|line| line.contains(marker))
            .count();
        assert!(
            after <= before,
            "unresolved Auto must warn once per process, not per call ({before} -> {after})"
        );
        // Textless resolution never silently becomes Japanese.
        assert_eq!(
            SourceLanguage::Auto.code_or_undetermined(),
            LanguageCode::UND
        );
        assert_eq!(
            SourceLanguage::Japanese.code_or_undetermined(),
            LanguageCode::JA
        );
    }

    #[test]
    fn auto_unresolved_warn_gate_claims_exactly_once_under_threads() {
        // The once-mechanism itself, isolated from the shared bus: a
        // fresh gate claimed by 1000 calls across parallel workers
        // (the hot path resolves per chunk) yields exactly one winner.
        let gate = std::sync::atomic::AtomicBool::new(false);
        let claims = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        (0..125)
                            .filter(|_| claim_auto_unresolved_warning(&gate))
                            .count()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .sum::<usize>()
        });
        assert_eq!(claims, 1, "exactly one of 1000 claims may warn");
    }

    #[test]
    fn service_tier_serde_round_trip() {
        let tier = ServiceTier::Priority;
        let s = serde_json::to_string(&tier).unwrap();
        assert_eq!(serde_json::from_str::<ServiceTier>(&s).unwrap(), tier);
    }
}
