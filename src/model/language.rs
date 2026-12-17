//! Language identity as data (U1) and the language-profile registry (U3).
//!
//! [`LanguageCode`] is the single canonical identity of a language:
//! BCP-47-shaped (`de`, `de-DE`, `zh-Hans-CN`), canonicalised on the way
//! in (primary subtag lowercase, 4-letter script subtag Titlecase,
//! 2-letter region subtag uppercase). Legacy long forms (`thai`,
//! `english`, `german`, `chinese`, `japanese`, `korean`) still parse and
//! serialise to their short codes, so old config/project data migrates
//! transparently.
//!
//! [`LanguageProfile`] is the one place per-language data lives: labels,
//! prompt-pack rules, script class, sentence terminators/closers/quotes,
//! token weight, the length-ratio corridor, and register terms. Adding a
//! target language is one new profile here, not a new match arm in every
//! consumer. Codes without a dedicated profile resolve to a generic,
//! language-neutral profile ([`generic_profile`]) instead of failing.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Maximum canonical code length in bytes. Real BCP-47 tags are far
/// shorter (`zh-Hans-CN` is 10); the cap is what keeps the type `Copy`.
const MAX_CODE_LEN: usize = 32;

/// Canonical BCP-47-shaped language code, e.g. `de`, `en`, `zh-Hans-CN`.
///
/// Backed by a fixed-capacity inline byte string (canonical form is pure
/// ASCII, at most [`MAX_CODE_LEN`] bytes) rather than an owned `String`:
/// the pre-U1 language enums were `Copy` and callers across the pipeline
/// move them freely, so the code type stays `Copy` and allocation-free.
/// Bytes past `len` are always zero (only the constructors below build
/// values), which keeps derived equality/hash canonical.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LanguageCode {
    buf: [u8; MAX_CODE_LEN],
    len: u8,
}

impl fmt::Debug for LanguageCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

/// A code was neither a legacy long form nor `[a-z]{2,3}(-[A-Za-z0-9]{2,8})*`
/// (case-insensitive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageCodeError(String);

impl LanguageCodeError {
    /// The rejected input, verbatim.
    pub fn input(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LanguageCodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid language code `{}`", self.0)
    }
}

impl std::error::Error for LanguageCodeError {}

/// Legacy long-form names mapped to their short codes (case-insensitive).
fn legacy_code(input: &str) -> Option<&'static str> {
    let lower = input.to_ascii_lowercase();
    match lower.as_str() {
        "thai" => Some("th"),
        "english" => Some("en"),
        "german" => Some("de"),
        "chinese" => Some("zh"),
        "japanese" => Some("ja"),
        "korean" => Some("ko"),
        _ => None,
    }
}

/// Canonicalise subtags, or `None` when the shape is invalid: primary
/// subtag 2–3 ASCII letters, every later subtag 2–8 ASCII alphanumerics.
/// 4-letter alphabetic subtags (script) become Titlecase, 2-letter
/// alphabetic subtags (region) uppercase, everything else lowercase.
fn canonicalize(input: &str) -> Option<String> {
    let mut parts = input.split('-');
    let primary = parts.next()?;
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut out = primary.to_ascii_lowercase();
    for part in parts {
        if !(2..=8).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let canon: String = if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            let lower = part.to_ascii_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => lower,
            }
        } else if part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            part.to_ascii_uppercase()
        } else {
            part.to_ascii_lowercase()
        };
        out.push('-');
        out.push_str(&canon);
    }
    Some(out)
}

impl LanguageCode {
    const fn from_static(s: &'static str) -> Self {
        let mut buf = [0u8; MAX_CODE_LEN];
        let mut i = 0;
        while i < s.len() {
            buf[i] = s.as_bytes()[i];
            i += 1;
        }
        Self {
            buf,
            len: s.len() as u8,
        }
    }

    pub const TH: Self = Self::from_static("th");
    pub const EN: Self = Self::from_static("en");
    pub const DE: Self = Self::from_static("de");
    pub const FR: Self = Self::from_static("fr");
    pub const JA: Self = Self::from_static("ja");
    pub const ZH: Self = Self::from_static("zh");
    pub const KO: Self = Self::from_static("ko");
    pub const AR: Self = Self::from_static("ar");
    pub const HE: Self = Self::from_static("he");
    pub const HI: Self = Self::from_static("hi");
    /// Undetermined language: the generic code for unresolved Auto
    /// sources (U5). Binds no language assumption into TM/resume keys.
    pub const UND: Self = Self::from_static("und");

    /// Parse and canonicalise a code. Legacy long forms (`thai`,
    /// `english`, …) map to their short code; input is case-insensitive,
    /// output is canonical (`DE-de` → `de-DE`). Canonical forms longer
    /// than [`MAX_CODE_LEN`] bytes are rejected.
    pub fn new(input: &str) -> Result<Self, LanguageCodeError> {
        let mapped = legacy_code(input).unwrap_or(input);
        let canon = canonicalize(mapped)
            .filter(|c| c.len() <= MAX_CODE_LEN)
            .ok_or_else(|| LanguageCodeError(input.to_owned()))?;
        let mut buf = [0u8; MAX_CODE_LEN];
        buf[..canon.len()].copy_from_slice(canon.as_bytes());
        Ok(Self {
            len: canon.len() as u8,
            buf,
        })
    }

    /// The canonical code string, e.g. `"de-DE"`.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or("")
    }

    /// Primary subtag (`"de"` of `"de-DE"`); selects the dedicated profile.
    pub fn primary_subtag(&self) -> &str {
        self.as_str().split('-').next().unwrap_or(self.as_str())
    }
}

impl fmt::Display for LanguageCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LanguageCode {
    type Err = LanguageCodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl AsRef<str> for LanguageCode {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for LanguageCode {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for LanguageCode {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for LanguageCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl Serialize for LanguageCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for LanguageCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(&raw).map_err(de::Error::custom)
    }
}

/// Script class of a language; drives token-weight estimates and the
/// script-aware audit checks. `Other` is the generic-profile class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptClass {
    Latin,
    Thai,
    Hangul,
    CjkKana,
    CjkHan,
    Other,
}

impl ScriptClass {
    /// Estimated tokens per char by script class (U10): CJK ≈1.05 and
    /// Latin 0.30 keep the former estimator values; Hangul syllables
    /// (0.65) and Thai chars (0.60) are denser under byte-level BPE than
    /// Latin and were systematically underestimated at 0.30.
    pub const fn token_weight(self) -> f32 {
        match self {
            Self::CjkKana | Self::CjkHan => 1.05,
            Self::Hangul => 0.65,
            Self::Thai => 0.60,
            _ => 0.30,
        }
    }
}

/// Address-register word lists of a profile (Sie/Du for German today;
/// T/V-style lists for other languages are profile data, U20). German
/// semantics in today's guard: `formal` words are matched
/// case-sensitively, `informal` words against the lowercased text — the
/// lists below copy the guard's current word sets verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegisterTerms {
    pub formal: &'static [&'static str],
    pub informal: &'static [&'static str],
}

const DE_REGISTER_TERMS: RegisterTerms = RegisterTerms {
    formal: &[
        "Sie", "Ihnen", "Ihrer", "Ihren", "Ihrem", "Ihre", "Ihres", "Ihr",
    ],
    informal: &[
        "du", "dich", "dir", "dein", "deine", "deinem", "deinen", "deiner", "deines", "deinem",
    ],
};

/// Generic-fallback sentence data (U10): codes without a dedicated
/// profile keep the former global superset so unknown scripts still
/// split on the common terminators/closers/quotes.
const GLOBAL_TERMINATORS: &[char] = &['.', '!', '?', '。', '！', '？', '．', '…'];
/// Trailing closers allowed after a terminator (generic fallback set).
const GLOBAL_CLOSERS: &[char] = &['」', '』', '）', '】', ')', ']', '”', '’'];
/// Dialogue quote pairs for the generic fallback (neutral superset).
const GLOBAL_QUOTES: &[(&str, &str)] =
    &[("„", "“"), ("\"", "\""), ("“", "”"), ("‚", "‘"), ("«", "»")];

/// Per-profile sentence terminators (U10): each dedicated profile carries
/// only its own script's terminators instead of the shared global set.
const JA_TERMINATORS: &[char] = &['。', '！', '？', '．', '.', '!', '?', '…'];
const JA_CLOSERS: &[char] = &['」', '』', '）', '】', ')', ']', '”', '’'];
const JA_QUOTES: &[(&str, &str)] = &[("「", "」"), ("『", "』"), ("“", "”"), ("\"", "\"")];
const ZH_TERMINATORS: &[char] = &['。', '！', '？', '．', '.', '!', '?', '…'];
const ZH_QUOTES: &[(&str, &str)] = &[("「", "」"), ("『", "』"), ("“", "”"), ("\"", "\"")];
const KO_TERMINATORS: &[char] = &['.', '!', '?', '…', '。'];
const KO_CLOSERS: &[char] = &[')', ']', '”', '’'];
const KO_QUOTES: &[(&str, &str)] = &[("“", "”"), ("\"", "\""), ("「", "」"), ("«", "»")];
const TH_TERMINATORS: &[char] = &['.', '!', '?', '…'];
const TH_CLOSERS: &[char] = &[')', ']', '”', '’'];
const TH_QUOTES: &[(&str, &str)] = &[("\"", "\""), ("“", "”")];
const EN_TERMINATORS: &[char] = &['.', '!', '?', '…'];
const EN_CLOSERS: &[char] = &[')', ']', '”', '’', '"'];
const EN_QUOTES: &[(&str, &str)] = &[("\"", "\""), ("“", "”"), ("‘", "’")];
const DE_TERMINATORS: &[char] = &['.', '!', '?', '…'];
const DE_CLOSERS: &[char] = &[')', ']', '”', '’', '“', '»', '‘'];
const DE_QUOTES: &[(&str, &str)] = &[("„", "“"), ("‚", "‘"), ("«", "»"), ("“", "”"), ("\"", "\"")];
const FR_CLOSERS: &[char] = &[')', ']', '”', '’', '»'];
const FR_QUOTES: &[(&str, &str)] = &[("«", "»"), ("“", "”"), ("\"", "\"")];

/// Abbreviations whose trailing '.' does not end a sentence (chunk
/// splitting, U10): formerly a hardcoded English list in `chunk.rs`.
const EN_ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "approx", "fig", "figs", "no",
    "nos", "inc", "ltd", "corp", "dept", "est", "al", "jan", "feb", "mar", "apr", "jun", "jul",
    "aug", "sep", "sept", "oct", "nov", "dec",
];
const DE_ABBREVIATIONS: &[&str] = &[
    "dr", "prof", "nr", "ca", "bzw", "usw", "inkl", "ggf", "evtl",
];

/// Narrative-signal pattern lists (chunking, U10/S4): formerly hardcoded
/// JP/EN sets in `chunk/signals.rs`. Profiles without lexical signals
/// (TH/DE/FR/ZH/KO and the generic fallback) carry empty lists, so their
/// chunking sees only language-neutral signals (quote pairs from
/// `quotes`, paragraph/structural breaks).
const JA_POV_MARKERS: &[&str] = &["俺", "私", "僕", "あたし", "わたし", "おれ", "ぼく"];
const JA_SPEECH_VERBS: &[&str] = &[
    "言った",
    "答えた",
    "述べた",
    "続けた",
    "叫んだ",
    "尋ねた",
    "つぶやいた",
    "ささやいた",
    "返した",
];
const JA_TRANSITIONS: &[&str] = &[
    "その頃",
    "一方",
    "数日後",
    "数時間後",
    "数週間後",
    "翌日",
    "その夜",
    "その翌日",
    "後日",
    "場所を移し",
    "場面は変わ",
];
const EN_POV_MARKERS: &[&str] = &["I"];
const EN_SPEECH_VERBS: &[&str] = &[
    "said",
    "replied",
    "asked",
    "whispered",
    "shouted",
    "answered",
    "muttered",
    "continued",
    "added",
];
const EN_TRANSITIONS: &[&str] = &[
    "meanwhile",
    "elsewhere",
    "later that ",
    "later,",
    "the next morning",
    "the next day",
    "the next afternoon",
    "the next evening",
    "a few days later",
    "a few hours later",
    "a few weeks later",
    "hours later",
    "that evening",
    "that morning",
    "that night",
];

/// Language-neutral translator rules for the generic profile: the English
/// pack's shape with every English-specific assumption removed.
const GENERIC_PACK_RULES: &str = r#"Target-language text: publication-ready prose for native readers of the target language.
- idiomatic, commercially published prose over source word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- clean narration with varied rhythm and natural contractions where the target language uses them; avoid translationese (calqued sentence rhythm, mechanical connectives, over-explicit subjects)
- honorifics and forms of address are characterization: follow project mappings; retain a source honorific only when style or relationship requires it; do not mechanically append transliterated honorifics; do not replace source culture with target-culture equivalents
- preserve culture, food, places, institutions, jokes, and relationships without gratuitous localization or parenthetical glosses; natural target-language punctuation"#;

/// Language-neutral reviewer checks for the generic profile.
const GENERIC_REVIEWER_RULES: &str = r#"Target-language review checks:
- Approve only publication-ready work that reads like professionally published prose for native target-language readers.
- Reject literal translationese, calqued connectives, stiff calques, repeated explicit subjects, robotic connective prose, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interrupts, comic timing, and intensity.
- Cultural judgment: preserve the source setting, relationships, food, institutions, jokes, and forms of address without gratuitous localization or intrusive explanation; honorifics follow project style and exact mappings.
- Residue: reject raw source-script residue or meaningless transliteration unless visible source text is plot-critical; keep distinct sound effects distinct."#;

/// Language-neutral prepass guidance for the generic profile.
const GENERIC_PREPASS_RULES: &str = "- `translated_name`, `translated_term`, and style `translated_text` MUST contain target-language renderings; source text only in the source (`jp_*`) fields; no duplicate source readings in parentheses after the target rendering";

/// All static per-language data for one language (U3 registry entry).
///
/// The pack slots mirror the per-agent rule layers the prompt composer
/// stitches into each agent's English core: `pack_rules` is the
/// Translator layer, the remaining `*_rules` fields fill the other
/// agents' `{RULES}` slots. Consumers that only need the Translator
/// rules read `pack_rules`; the composer reads every slot.
#[derive(Debug, Clone)]
pub struct LanguageProfile {
    pub code: LanguageCode,
    /// English display name (`"German"`); the requested code for generic
    /// profiles.
    pub label_en: Cow<'static, str>,
    pub label_native: Cow<'static, str>,
    /// Translator style rules (the pack's main layer).
    pub pack_rules: &'static str,
    pub orchestrator_rules: &'static str,
    pub curator_rules: &'static str,
    pub reviewer_rules: &'static str,
    pub prepass_rules: &'static str,
    pub coherence_rules: &'static str,
    pub script: ScriptClass,
    pub sentence_terminators: &'static [char],
    pub closers: &'static [char],
    pub quotes: &'static [(&'static str, &'static str)],
    /// Lowercase abbreviations whose trailing '.' does not end a sentence
    /// (chunk splitting); empty for profiles without such a rule.
    pub abbreviations: &'static [&'static str],
    /// First-person narrator markers for POV-change signals (chunking);
    /// empty when the profile carries no lexical POV signal.
    pub pov_markers: &'static [&'static str],
    /// Speech-attribution verbs for speaker-change signals (chunking);
    /// empty when the profile carries no lexical speech signal.
    pub speech_verbs: &'static [&'static str],
    /// Paragraph-initial time/place transition openers for
    /// location-change signals (chunking, lowercase for spaced scripts);
    /// empty when the profile carries no lexical transition signal.
    pub transitions: &'static [&'static str],
    /// Estimated tokens per character, from [`ScriptClass::token_weight`].
    pub token_weight: f32,
    /// Source→target character-ratio corridor `(min, max)`: the audit's
    /// too-short thresholds (TH `<0.75`, EN `<0.50`, DE `<0.40` of the
    /// source character count). No upper bound exists today, so `max`
    /// is `f32::INFINITY` everywhere.
    pub len_ratio: (f32, f32),
    /// Address-register word lists, where the language has a register
    /// distinction the guard enforces (German today). Consumer migration
    /// of the Sie/Du rule onto this data is U20 (wave 3).
    pub register: Option<RegisterTerms>,
    /// Prompt-pack version, for resume/TM identity (U6 consumes it).
    pub prompt_version: u32,
    /// `false` for the generic fallback profile.
    pub has_dedicated: bool,
}

const THAI_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::TH,
    label_en: Cow::Borrowed("Thai"),
    label_native: Cow::Borrowed("ไทย"),
    pack_rules: r#"Thai target: polished, natural Thai light-novel prose for Thai readers.

Thai constraints (invariants):
1. Glossary: hard_locked ตรงตัว · preferred เป็นค่าเริ่มต้น · forbidden ห้ามใช้ · context_dependent ตามกฎ · ห้ามบัญญัติใหม่ถ้ามีแล้ว
2. รูปศัพท์หลักรูปเดียว: ค่าหลัง → คือรูปใช้ในเรื่อง สำหรับ PREFERRED/ข้อมูลเก่า ถ้ามีวงเล็บซ้ำ เช่น `อุตสึร็อก (Utsu-Rock)` ให้ใช้เพียง `อุตสึร็อก` — ยกเว้นเฉพาะ HARD_LOCKED หรือเมื่อรูปอักษร/เสียงเป็นพล็อตจาก SOURCE; `new_terms[].translated_term` ต้องเป็นรูปหลักเดียว ห้ามต่อท้ายคำอ่าน คำเดิม โรมาจิ ในวงเล็บ (เก็บ JP ใน `jp_term`, คำอธิบายใน `gloss`)
3. ชื่อตัวละคร: ใช้รูปไทยหลัง → เป็นสมอสะกด แต่ผิวคำสั้นใน SOURCE (เช่น 山田 จาก 山田太郎 → ยามาดะ ไม่ใช่ ยามาดะ ทาโร่) คงสั้น — อย่าขยายเป็นชื่อเต็มโดยไม่มีเหตุ; "เรียกอีกชื่อ" ใช้รูปของผิวคำนั้น
4. Honorific: さん→คุณ (เช่น `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ เว้นแต่ GLOSSARY/REFERENCE กำหนด exact surface ไว้เป็นอย่างอื่น — อย่าเอาข้อยกเว้นของผิวคำอื่น เช่น `アグリさん` ไปใช้กับ `亜玖璃さん`
5. POV นอกคำพูด: สรรพนามบุรุษที่ 1 หมายถึงผู้เล่าฉากนั้น — ระบุผู้เล่าจากเนื้อหา/ตัวแบ่งฉาก (`---` / สัญลักษณ์คั่นฉาก / ภาพเดี่ยว) / `CURRENT_POV`; อย่าสมมติว่าเป็นตัวเอก; เมื่อมุมมองเปลี่ยนหลังตัวแบ่งฉากต้องเปลี่ยนสรรพนามทันที; CONTINUITY/`CURRENT_POV` เป็นจุดตั้งต้นเท่านั้น ห้ามบังคับสรรพนามข้ามจุดที่มุมมองเปลี่ยนแล้ว; `俺` เป็นสัญญาณบุรุษที่ 1/น้ำเสียงกันเอง ใช้ "ฉัน" ได้เมื่อไทยธรรมชาติ — ห้ามใช้ "กู" ทุกกรณีแม้ REFERENCE เก่าเสนอไว้
6. โบคุของตัวละครหญิง: ถ้าผู้เล่า/ผู้พูดเป็นหญิงและ SOURCE ใช้ `僕/ぼく/ボク` ต้องแปลเป็น "เรา" เท่านั้น — ห้าม "ผม" และห้ามถอดเสียงเป็น "โบคุ"; อย่าเดาเพศจาก `僕` เพียงอย่างเดียว ให้ยืนยันจากบริบท/CHARACTERS
7. บทพูด: สรรพนามในเครื่องหมายคำพูดเป็นของผู้พูดประโยคนั้น ไม่ใช่ POV; ระบุผู้พูดจากเบาะแสในเนื้อความก่อนเลือกสรรพนาม; ถ้าไม่มีสรรพนามตัวเอง อย่าเติม "ฉันคิดว่า" โดยไม่จำเป็น; `自分` ในบทพูด อาจหมายถึงผู้พูดหรือผู้ฟัง — ถ้าหมายถึงผู้ฟังใช้รูปเรียกตาม CHARACTERS/also_called เช่น คุณอากุริ ห้าม `เธอ/แก` เมื่อเสียงสุภาพ
8. คำลงท้าย: เลี่ยง "วะ/ว่ะ" หยาบ → ใช้ "ฟะ"; "เฟ้ย" สำหรับโวยวายทั่วไป; "เว้ย" หายากเมื่อจำเป็น (เช่น "โธ่เว้ย"); คง "นี่หว่า"/"อะไรหว่า"/"งั้นเหรอหว่า"/"ล่ะมั้ง"/"แฮะ"/"นี่นา"/"สินะ" เมื่อเข้ากับ SOURCE — ห้ามใช้ "ฟะ/เฟ้ย" กับ です/ます/ません หรือผู้พูดหญิงสุภาพ เว้นแต่ต้นฉบับระบุความหยาบ
9. Modifier-chain: ใน `...睨みつけてくる女二人に、俺は...` กริยาก่อนคำนามเป็นของคำนามนั้น ไม่ใช่ของ `俺は`
10. Reciprocal: `互いへの感情` / 互いに・お互い・向け合う กับ 絆/関係/思い = มีต่อกัน/ผูกพันกัน ไม่ใช่ "มอบให้" ฝ่ายเดียว (อย่าแปลเป็น "มอบให้กัน")
11. Atmosphere: `場の空気が冷えた` = บรรยากาศกร่อย/เย็นชา ไม่ใช่อุณหภูมิ — ห้าม "บรรยากาศเย็นลงอย่างสมบูรณ์"
12. Giongo/gitaigo: ถ่ายทอดเป็นไทยที่เห็นภาพ รักษาความต่างของแต่ละเสียง/อาการ — ห้ามคะนะดิบ พยางค์ไร้ความหมาย หรือยุบทุกเสียงให้เป็นคำเดียวกัน
13. รูบิ `Base (Reading)`: แปลฐานแล้วตัดวงเล็บคำอ่าน/คำเดิม/โรมาจิเป็นค่าเริ่มต้น (เช่น ห้าม `เพอร์เฟกต์ (Perfect)`); คงรูปเดิมเฉพาะเมื่อเป็นพล็อต; วงเล็บคำอธิบายความหมายไทยที่จำเป็น เช่น `ซิสคอน (รักน้องสาวหลงน้องสาว)` อนุญาตได้
14. ตัวเลข/หน่วย/วันเวลาตรงต้นฉบับ รวมปีศักราชญี่ปุ่น; ระวัง 万/億/兆 (二万=20,000 ไม่ใช่ 2) และลักษณนามไทย (三人=สามคน, 五冊=ห้าเล่ม)
15. แปลเฉพาะ SOURCE — CONTINUITY/REFERENCE/REVIEWER_FEEDBACK เป็นบริบท ห้ามคัดลอกเข้า translated_text
16. เนื้อหาเรตผู้ใหญ่: แปลซื่อสัตย์ ห้ามเซ็นเซอร์/ทำให้อ่อนลง/ทำให้ยั่วยุเกินต้นฉบับ
17. REVIEWER_FEEDBACK เป็นเงื่อนไขผ่าน/ตกของ retry — แก้เฉพาะข้อ actionable ที่ยังผิดจริง เทียบ SOURCE/REFERENCE ก่อน; ถ้า feedback บอกว่าจุดหนึ่ง "ไม่ผิด"/"ถูกแล้ว"/"ใช้ได้"/"ไม่มีปัญหา" อย่าเปลี่ยนจุดนั้น; อ่านทวนทั้งชังก์หลังแก้

Thai finishing check: ก่อนตอบ เทียบ SOURCE กับ translated_text บรรทัดต่อบรรทัด (รวมหลัง `---` หัวเรื่อง เครดิต ประโยคท้าย); ต้นฉบับจบด้วย `。` ไม่ต้องเติม `.` ในไทยโดยอัตโนมัติ; ห้ามทิ้ง `。？！（）` ญี่ปุ่นในร้อยแก้วไทย เว้นแต่เรื่องตั้งใจแสดงข้อความญี่ปุ่น"#,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: r#"Thai-specific review checks:
- Thai light-novel narration may end a sentence without `.` when the sentence is complete; Japanese `。` need not become a final period.
- Ruby `Base (Reading)` must become Thai base without leftover reading/original parentheses by default (reject e.g. `เพอร์เฟกต์ (Perfect)`); allow original only when plot-critical and integrated as prose; Thai meaning glosses such as `ซิสคอน (รักน้องสาวหลงน้องสาว)` may remain when they add necessary semantics.
- Residue: reject stray Japanese punctuation (`。、？！（）「」『』`) in ordinary Thai unless the story displays Japanese text. Preserve question/exclamation/ellipsis force from `？！…`.
- Names: canonical Thai after → is the spelling anchor, not a full-name expansion order. Short SOURCE surfaces stay short (山田 from 山田太郎 → ยามาดะ, not ยามาดะ ทาโร่); "เรียกอีกชื่อ" forms must match. Quote wrong→correct when rejecting.
- Honorifics: さん→คุณ (including `亜玖璃さん`→คุณอากุริ), 先輩→รุ่นพี่ unless an exact GLOSSARY/REFERENCE override; reject untranslated romaji honorifics; do not apply a different surface's exception such as `アグリさん` to kanji `亜玖璃さん`.
- Narrative POV: first-person outside quotes = current narrator. `ฉัน` is acceptable for `俺` when natural; `กู` is globally forbidden. Switch self-pronouns at scene-divider POV changes; CURRENT_POV/CONTINUITY anchor the opening only — do not let them force the previous narrator's pronoun across an in-text POV switch. Do not assume the protagonist is the narrator.
- Female Boku Rule: when the narrator or quoted speaker is known female and uses `僕/ぼく/ボク`, Thai self-pronoun MUST be `เรา`. Reject `ผม` and the transliteration `โบคุ` even if older REFERENCE suggests them; do not infer gender from `僕` alone.
- Dialogue speakers: pronouns inside quotes belong to that line's speaker, not the POV narrator. Identify speakers from in-text cues; Do not infer the speaker from politeness style alone. If quoted Japanese has no self-pronoun, do not require injecting one. `自分` may be self or addressee — require established address forms when it means the listener. Quote the misattributed line and name the real speaker.
- Japanese Modifier-Chain Subjects: in e.g. `机に手をついて立ち上がり、...睨みつけてくる女二人に、俺は...`, pre-nominal actions modify the head noun (`女二人`) unless syntax says otherwise — reject only when Thai assigns those actions to the wrong subject.
- Reciprocal bonds: `互いに`/`お互い`/`互いへの`/`向け合う` with 絆/関係/思い/感情 are mutual; reject one-way "gift" Thai such as `มอบให้กัน` for `互いへの感情` and similar.
- Thai quality: reject awkward literal calques; render giongo/gitaigo as natural Thai keeping distinct effects distinct — not raw kana, meaningless syllables, or one flattened SFX for everything.
- Casual particles: reject ordinary exact `วะ/ว่ะ`; allow realization endings like `นี่หว่า`/`งั้นเหรอหว่า` and mild endings `แฮะ`/`นี่นา`/`สินะ`/`ล่ะมั้ง` when tone fits. Do not reject `วะ` inside a proper noun, masked title, quoted media name, or ordinary syllable. Prefer `ฟะ`/`เฟ้ย`; allow sparse emphatic `เว้ย` (e.g. `โธ่เว้ย`); reject `ฟะ/เฟ้ย` on polite (`です/ます/ません`) or polite/feminine saved voice unless the source marks roughness.
- Idioms: reject literal `บรรยากาศเย็นลงอย่างสมบูรณ์` for `場の空気が冷えた` when it reads as temperature.
- Counters and dates: Japanese era years, 万/億/兆, and Thai classifiers such as 三人→สามคน must stay exact."#,
    prepass_rules: "- when a female character uses `僕/ぼく/ボク`, record `เรา` as her Thai self-pronoun in speech_style — never `ผม` or `โบคุ`; do not infer gender from `僕` alone",
    coherence_rules: "- first-person self-pronoun (สรรพนามตัวเอง) changing mid-chapter without a justifying POV/scene switch\n- a known female `僕/ぼく/ボク` speaker drifting away from `เรา` to `ผม` or `โบคุ`",
    script: ScriptClass::Thai,
    sentence_terminators: TH_TERMINATORS,
    closers: TH_CLOSERS,
    quotes: TH_QUOTES,
    abbreviations: &[],
    pov_markers: &[],
    speech_verbs: &[],
    transitions: &[],
    token_weight: ScriptClass::Thai.token_weight(),
    len_ratio: (0.75, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

const ENGLISH_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::EN,
    label_en: Cow::Borrowed("English"),
    label_native: Cow::Borrowed("English"),
    pack_rules: r#"English target: publication-ready English light-novel prose for native English-language light-novel readers.
- idiomatic, commercially published English over Japanese word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- clean narration with varied rhythm and natural contractions; avoid translationese ("as expected," "that fellow," over-explicit subjects, mechanical connectives)
- honorifics as characterization: follow project mappings; retain a Japanese honorific only when style or relationship requires it; do not mechanically append romanized honorifics; do not replace Japanese culture with Western equivalents
- preserve culture, food, places, institutions, jokes, and relationships without gratuitous Westernization or parenthetical glosses; natural English punctuation"#,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: r#"English-specific review checks:
- This is a Japanese-to-English light-novel translation: approve only publication-ready work that reads like professionally published English prose for native light-novel readers.
- Natural English: polished prose, spoken character-specific dialogue, confident rhythm, sensible contractions, idiomatic collocations; reject literal translationese or flattened tone/subtext.
- Cultural judgment: preserve Japanese setting, relationships, food, institutions, jokes, and forms of address without gratuitous Westernization or intrusive explanation; honorifics follow project style and exact mappings; rough Japanese voice does not auto-license stronger English profanity.
- Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, stock Japanese calques in English, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
- Sound effects: natural English action/imagery/SFX; reject raw kana or meaningless romanization unless visible Japanese is plot-critical."#,
    prepass_rules: "- `translated_name`, `translated_term`, and style `translated_text` MUST contain English target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after English",
    coherence_rules: "",
    script: ScriptClass::Latin,
    sentence_terminators: EN_TERMINATORS,
    closers: EN_CLOSERS,
    quotes: EN_QUOTES,
    abbreviations: EN_ABBREVIATIONS,
    pov_markers: EN_POV_MARKERS,
    speech_verbs: EN_SPEECH_VERBS,
    transitions: EN_TRANSITIONS,
    token_weight: ScriptClass::Latin.token_weight(),
    len_ratio: (0.5, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

const GERMAN_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::DE,
    label_en: Cow::Borrowed("German"),
    label_native: Cow::Borrowed("Deutsch"),
    pack_rules: r#"German target: publication-ready German light-novel prose for native German readers, in whatever genre and setting this book has.
- register: natural, fluent literary German suited to this book's genre and setting; no modern slang where it breaks the setting, no anglicisms where a German word exists, no translationese (no word-for-word calques from Japanese, English, or Chinese intermediary readings — no calqued sentence rhythm or connectives)
- Sie/Du strictly per CHARACTERS address forms: strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; never mix forms for one relationship without source evidence
- GLOSSARY is law: every Protected:yes term appears exactly in its locked German form, capitalized; apply hard_locked / preferred / forbidden / context_dependent exactly
- German punctuation: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; no stray Japanese punctuation unless visible Japanese is plot-critical"#,
    orchestrator_rules: "- Protected:yes entries are canonical: never rewrite them, and on conflict with controlled metadata record a term conflict via flag_continuity_note instead of overwriting\n- Sie/Du address belongs to the address forms, not to the name",
    curator_rules: "- Sie/Du address belongs to the address forms, not to the name",
    reviewer_rules: r#"German-specific review checks:
- Approve only publication-ready work that reads like professionally published German prose for native light-novel readers.
- Natural German: polished prose, spoken character-specific dialogue, confident rhythm, idiomatic collocations; no literal translationese, no word-for-word calques from Japanese or English/Chinese intermediary phrasing, no calqued connectives.
- Sie/Du: address forms follow CHARACTERS exactly — strangers, superiors, and formal settings take Sie; intimates, family, and subordinates take du/ihr where the period setting and relationship allow; reject mixed or modernized address within one relationship; quote the offending line and name the correct form.
- Terminology: every Protected:yes term appears exactly in locked form; enforce every hard_locked, preferred, forbidden, and context_dependent rule; do not expand a short source surface to a full canonical name unless the source does.
- Reader polish: reject stiff calques, repeated explicit subjects, robotic connective prose, generic voices, Anglicisms where a German word exists, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
- German form: direct speech in „…“, nested quotes in ‚…‘; correct ß/ä/ö/ü; reject raw kana, mojibake (Ã¤/Ã¼/ÃŸ patterns), or meaningless transliteration unless visible Japanese is plot-critical; reject stray Japanese punctuation in ordinary German prose.
- Sound effects: natural German action/imagery/SFX; reject raw kana or one flattened SFX for everything; keep distinct effects distinct."#,
    prepass_rules: "- `translated_name`, `translated_term`, and style `translated_text` MUST contain German target renderings; Japanese only in `jp_*`; no duplicate romaji/source readings in parentheses after German\n- Sie/Du address forms follow CHARACTERS; lock canonical established names as Protected:yes from the start where the evidence supports it\n- style examples: 2–4 short Japanese→German sentence pairs of fluent, commercially published light-novel prose (direct speech in „…“, correct ß/ä/ö/ü)",
    coherence_rules: "- a name rendered multiple ways, Sie/Du flips with the same person, glossary drift (locked terminology and Protected:yes terms)",
    script: ScriptClass::Latin,
    sentence_terminators: DE_TERMINATORS,
    closers: DE_CLOSERS,
    quotes: DE_QUOTES,
    abbreviations: DE_ABBREVIATIONS,
    pov_markers: &[],
    speech_verbs: &[],
    transitions: &[],
    token_weight: ScriptClass::Latin.token_weight(),
    len_ratio: (0.4, f32::INFINITY),
    register: Some(DE_REGISTER_TERMS),
    prompt_version: 1,
    has_dedicated: true,
};

const FRENCH_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::FR,
    label_en: Cow::Borrowed("French"),
    label_native: Cow::Borrowed("Français"),
    pack_rules: r#"French target: publication-ready French prose for native French readers.
- idiomatic, commercially published French over source word order; recast modifier chains, omitted subjects, fragments, and topic markers without changing viewpoint, causality, emphasis, or information order
- clean narration with varied rhythm and natural contractions; avoid translationese (calqued sentence rhythm, mechanical connectives, over-explicit subjects)
- honorifics as characterization: follow project mappings; retain a source honorific only when style or relationship requires it; do not mechanically append transliterated honorifics; do not replace source culture with target-culture equivalents
- preserve culture, food, places, institutions, jokes, and relationships without gratuitous localization or parenthetical glosses; natural French punctuation"#,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: r#"French-specific review checks:
- Approve only publication-ready work that reads like professionally published French prose for native French readers.
- Reject literal translationese, calqued connectives, stiff calques, repeated explicit subjects, robotic connective prose, and unnecessary explanatory parentheses; preserve deliberate repetition, fragments, ellipses, interruptions, comic timing, and intensity.
- Terminology follows the project glossary exactly (hard_locked / preferred / forbidden / context_dependent).
- Reject raw source-script residue or meaningless transliteration unless visible source text is plot-critical; keep distinct sound effects distinct."#,
    prepass_rules: "- `translated_name`, `translated_term`, and style `translated_text` MUST contain French target renderings; source text only in the source (`jp_*`) fields; no duplicate source readings in parentheses after French",
    coherence_rules: "",
    script: ScriptClass::Latin,
    sentence_terminators: EN_TERMINATORS,
    closers: FR_CLOSERS,
    quotes: FR_QUOTES,
    abbreviations: &[],
    pov_markers: &[],
    speech_verbs: &[],
    transitions: &[],
    token_weight: ScriptClass::Latin.token_weight(),
    len_ratio: (0.5, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

const JAPANESE_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::JA,
    label_en: Cow::Borrowed("Japanese"),
    label_native: Cow::Borrowed("日本語"),
    pack_rules: GENERIC_PACK_RULES,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: GENERIC_REVIEWER_RULES,
    prepass_rules: GENERIC_PREPASS_RULES,
    coherence_rules: "",
    script: ScriptClass::CjkKana,
    sentence_terminators: JA_TERMINATORS,
    closers: JA_CLOSERS,
    quotes: JA_QUOTES,
    abbreviations: &[],
    pov_markers: JA_POV_MARKERS,
    speech_verbs: JA_SPEECH_VERBS,
    transitions: JA_TRANSITIONS,
    token_weight: ScriptClass::CjkKana.token_weight(),
    len_ratio: (0.5, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

const CHINESE_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::ZH,
    label_en: Cow::Borrowed("Chinese"),
    label_native: Cow::Borrowed("中文"),
    pack_rules: GENERIC_PACK_RULES,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: GENERIC_REVIEWER_RULES,
    prepass_rules: GENERIC_PREPASS_RULES,
    coherence_rules: "",
    script: ScriptClass::CjkHan,
    sentence_terminators: ZH_TERMINATORS,
    closers: GLOBAL_CLOSERS,
    quotes: ZH_QUOTES,
    abbreviations: &[],
    pov_markers: &[],
    speech_verbs: &[],
    transitions: &[],
    token_weight: ScriptClass::CjkHan.token_weight(),
    len_ratio: (0.5, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

const KOREAN_PROFILE: LanguageProfile = LanguageProfile {
    code: LanguageCode::KO,
    label_en: Cow::Borrowed("Korean"),
    label_native: Cow::Borrowed("한국어"),
    pack_rules: GENERIC_PACK_RULES,
    orchestrator_rules: "",
    curator_rules: "",
    reviewer_rules: GENERIC_REVIEWER_RULES,
    prepass_rules: GENERIC_PREPASS_RULES,
    coherence_rules: "",
    script: ScriptClass::Hangul,
    sentence_terminators: KO_TERMINATORS,
    closers: KO_CLOSERS,
    quotes: KO_QUOTES,
    abbreviations: &[],
    pov_markers: &[],
    speech_verbs: &[],
    transitions: &[],
    token_weight: ScriptClass::Hangul.token_weight(),
    len_ratio: (0.5, f32::INFINITY),
    register: None,
    prompt_version: 1,
    has_dedicated: true,
};

fn dedicated_profile(primary: &str) -> Option<&'static LanguageProfile> {
    match primary {
        "th" => Some(&THAI_PROFILE),
        "en" => Some(&ENGLISH_PROFILE),
        "de" => Some(&GERMAN_PROFILE),
        "fr" => Some(&FRENCH_PROFILE),
        "ja" => Some(&JAPANESE_PROFILE),
        "zh" => Some(&CHINESE_PROFILE),
        "ko" => Some(&KOREAN_PROFILE),
        _ => None,
    }
}

/// The profile for `code`: the dedicated profile selected by primary
/// subtag, or the generic fallback (owned, built from the code) when no
/// dedicated profile exists.
pub fn profile_for(code: &LanguageCode) -> Cow<'static, LanguageProfile> {
    match dedicated_profile(code.primary_subtag()) {
        Some(profile) => Cow::Borrowed(profile),
        None => Cow::Owned(generic_profile(*code)),
    }
}

/// Generic, language-neutral profile for a code without a dedicated one:
/// labels are the code itself, the pack rules carry no language
/// assumptions, script data is the global default. `has_dedicated` is
/// `false` so callers can surface the fallback (U3) instead of assuming
/// language-specific behaviour.
pub fn generic_profile(code: LanguageCode) -> LanguageProfile {
    let label: Cow<'static, str> = Cow::Owned(code.as_str().to_owned());
    LanguageProfile {
        code,
        label_en: label.clone(),
        label_native: label,
        pack_rules: GENERIC_PACK_RULES,
        orchestrator_rules: "",
        curator_rules: "",
        reviewer_rules: GENERIC_REVIEWER_RULES,
        prepass_rules: GENERIC_PREPASS_RULES,
        coherence_rules: "",
        script: ScriptClass::Other,
        sentence_terminators: GLOBAL_TERMINATORS,
        closers: GLOBAL_CLOSERS,
        quotes: GLOBAL_QUOTES,
        abbreviations: &[],
        pov_markers: &[],
        speech_verbs: &[],
        transitions: &[],
        token_weight: ScriptClass::Other.token_weight(),
        len_ratio: (0.5, f32::INFINITY),
        register: None,
        prompt_version: 1,
        has_dedicated: false,
    }
}

/// English label for `code` without building a generic profile: the
/// dedicated profile's label, or the code itself.
pub fn profile_label_en(code: &LanguageCode) -> &str {
    match dedicated_profile(code.primary_subtag()) {
        Some(profile) => &profile.label_en,
        None => code.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_canonicalizes_and_maps_legacy_forms() {
        assert_eq!(LanguageCode::new("DE-de").unwrap().as_str(), "de-DE");
        assert_eq!(
            LanguageCode::new("zh-hans-cn").unwrap().as_str(),
            "zh-Hans-CN"
        );
        assert_eq!(LanguageCode::new("thai").unwrap(), LanguageCode::TH);
        assert_eq!(LanguageCode::new("English").unwrap(), LanguageCode::EN);
        assert_eq!(LanguageCode::new("GERMAN").unwrap(), LanguageCode::DE);
        assert_eq!(LanguageCode::new("chinese").unwrap(), LanguageCode::ZH);
        assert_eq!(LanguageCode::new("japanese").unwrap(), LanguageCode::JA);
        assert_eq!(LanguageCode::new("korean").unwrap(), LanguageCode::KO);
        assert_eq!(LanguageCode::new("de").unwrap(), LanguageCode::DE);
        assert_eq!(LanguageCode::new("xx").unwrap().as_str(), "xx");
    }

    #[test]
    fn code_rejects_invalid_shapes() {
        for bad in [
            "",
            "d!",
            "d",
            "abcd",
            "de-",
            "-de",
            "de--DE",
            "de_D",
            "toolongprimary",
        ] {
            assert!(
                LanguageCode::new(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
        assert_eq!(LanguageCode::new("d!").unwrap_err().input(), "d!");
    }

    #[test]
    fn code_serde_round_trips_short_form_and_legacy_input() {
        for (json, code) in [
            (r#""thai""#, LanguageCode::TH),
            (r#""english""#, LanguageCode::EN),
            (r#""german""#, LanguageCode::DE),
            (r#""japanese""#, LanguageCode::JA),
            (r#""korean""#, LanguageCode::KO),
            (r#""chinese""#, LanguageCode::ZH),
            (r#""th""#, LanguageCode::TH),
            (r#""en""#, LanguageCode::EN),
            (r#""de""#, LanguageCode::DE),
            (r#""DE-de""#, LanguageCode::new("de-DE").unwrap()),
        ] {
            let parsed: LanguageCode = serde_json::from_str(json).unwrap();
            assert_eq!(parsed, code);
        }
        assert_eq!(
            serde_json::to_value(LanguageCode::DE).unwrap(),
            serde_json::Value::String("de".to_string())
        );
        assert_eq!(
            serde_json::to_value(LanguageCode::new("de-DE").unwrap()).unwrap(),
            serde_json::Value::String("de-DE".to_string())
        );
        assert!(serde_json::from_str::<LanguageCode>(r#""""#).is_err());
        assert!(serde_json::from_str::<LanguageCode>(r#""d!""#).is_err());
    }

    /// Snapshot anchor for the pre-registry pack constants in
    /// `prompts::language` (THAI/ENGLISH/GERMAN): byte length + FNV-1a
    /// hash of every field, captured from those constants before they
    /// were deleted in favour of this registry (U3).
    #[test]
    fn registry_packs_match_pre_registry_snapshot_hashes() {
        fn fnv(s: &str) -> u64 {
            let mut x: u64 = 0xcbf2_9ce4_8422_2325;
            for b in s.as_bytes() {
                x ^= u64::from(*b);
                x = x.wrapping_mul(0x0000_0100_0000_01b3);
            }
            x
        }
        fn check(field: &str, actual: &str, len: usize, hash: u64) {
            assert_eq!(actual.len(), len, "{field} length");
            assert_eq!(fnv(actual), hash, "{field} bytes");
        }
        let th = profile_for(&LanguageCode::TH);
        check("th.name", &th.label_en, 4, 0x4ffa_c3fb_33a2_ee9b);
        check(
            "th.orchestrator",
            th.orchestrator_rules,
            0,
            0xcbf2_9ce4_8422_2325,
        );
        check("th.curator", th.curator_rules, 0, 0xcbf2_9ce4_8422_2325);
        check("th.translator", th.pack_rules, 8756, 0x40ef_c229_98e0_2a1f);
        check(
            "th.reviewer",
            th.reviewer_rules,
            4027,
            0xb203_1461_afcd_a4c1,
        );
        check("th.prepass", th.prepass_rules, 186, 0x94f7_3b4b_b116_3468);
        check(
            "th.coherence",
            th.coherence_rules,
            234,
            0xe12f_1a08_d539_e052,
        );
        assert!(
            th.pack_rules
                .starts_with("Thai target: polished, natural Thai")
        );

        let en = profile_for(&LanguageCode::EN);
        check("en.name", &en.label_en, 7, 0x4cae_d5b7_a7e5_d89b);
        check(
            "en.orchestrator",
            en.orchestrator_rules,
            0,
            0xcbf2_9ce4_8422_2325,
        );
        check("en.curator", en.curator_rules, 0, 0xcbf2_9ce4_8422_2325);
        check("en.translator", en.pack_rules, 881, 0xab75_dbe3_c9d3_4a68);
        check(
            "en.reviewer",
            en.reviewer_rules,
            1119,
            0xf6c5_8c19_db00_29fe,
        );
        check("en.prepass", en.prepass_rules, 197, 0x8347_f4bd_1111_7a59);
        check("en.coherence", en.coherence_rules, 0, 0xcbf2_9ce4_8422_2325);
        assert!(
            en.prepass_rules
                .contains("MUST contain English target renderings")
        );

        let de = profile_for(&LanguageCode::DE);
        check("de.name", &de.label_en, 6, 0x63e7_1d20_d1ea_ca93);
        check(
            "de.orchestrator",
            de.orchestrator_rules,
            233,
            0x89cf_9787_f7e9_b79e,
        );
        check("de.curator", de.curator_rules, 62, 0x6bb4_31b8_399d_4aac);
        check("de.translator", de.pack_rules, 1047, 0x3c46_162e_95e8_c03c);
        check(
            "de.reviewer",
            de.reviewer_rules,
            1649,
            0xe68f_1e05_0a98_3ec0,
        );
        check("de.prepass", de.prepass_rules, 498, 0x1b8f_2630_7d13_04bd);
        check(
            "de.coherence",
            de.coherence_rules,
            127,
            0x1581_7fdf_57c8_1ac2,
        );
        assert!(
            de.reviewer_rules
                .starts_with("German-specific review checks:")
        );
    }

    #[test]
    fn registry_dedicated_french_and_generic_fallback() {
        let fr = profile_for(&LanguageCode::new("fr").unwrap());
        assert!(fr.has_dedicated);
        assert_eq!(fr.label_en.as_ref(), "French");
        assert_eq!(fr.script, ScriptClass::Latin);
        assert!(fr.pack_rules.starts_with("French target:"));

        let xx = LanguageCode::new("xx").unwrap();
        let generic = profile_for(&xx);
        assert!(!generic.has_dedicated);
        assert_eq!(generic.label_en.as_ref(), "xx");
        assert_eq!(generic.label_native.as_ref(), "xx");
        assert_eq!(generic.code, xx);
        assert_eq!(generic.script, ScriptClass::Other);
        assert!(!generic.pack_rules.contains("English"));
        assert!(!generic_profile(xx).has_dedicated);
        assert_eq!(profile_label_en(&LanguageCode::DE), "German");
        assert_eq!(profile_label_en(&xx), "xx");
    }

    #[test]
    fn registry_carry_current_audit_and_script_data() {
        let de = profile_for(&LanguageCode::DE);
        assert_eq!(de.len_ratio.0, 0.4);
        assert_eq!(de.script, ScriptClass::Latin);
        assert_eq!(de.token_weight, 0.30);
        let reg = de.register.expect("German carries Sie/Du terms");
        assert!(reg.formal.contains(&"Sie") && reg.formal.contains(&"Ihnen"));
        assert!(reg.informal.contains(&"du") && reg.informal.contains(&"dir"));

        let th = profile_for(&LanguageCode::TH);
        assert_eq!(th.len_ratio.0, 0.75);
        assert_eq!(th.token_weight, 0.60);
        assert_eq!(th.script, ScriptClass::Thai);
        assert_eq!(profile_for(&LanguageCode::EN).len_ratio.0, 0.5);
        assert_eq!(profile_for(&LanguageCode::JA).script, ScriptClass::CjkKana);
        assert_eq!(profile_for(&LanguageCode::JA).token_weight, 1.05);
        assert_eq!(profile_for(&LanguageCode::ZH).script, ScriptClass::CjkHan);
        assert_eq!(profile_for(&LanguageCode::KO).script, ScriptClass::Hangul);
        assert_eq!(profile_for(&LanguageCode::KO).token_weight, 0.65);
        assert!(th.sentence_terminators.contains(&'.'));
        assert!(!th.sentence_terminators.contains(&'。'));
        assert!(de.quotes.contains(&("„", "“")));
        assert!(de.quotes.contains(&("«", "»")));
        assert!(
            profile_for(&LanguageCode::JA)
                .sentence_terminators
                .contains(&'。')
        );
        assert!(profile_for(&LanguageCode::EN).abbreviations.contains(&"dr"));
        assert!(profile_for(&LanguageCode::EN).register.is_none());
    }
}
