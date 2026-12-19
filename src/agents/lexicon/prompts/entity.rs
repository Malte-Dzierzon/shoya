//! Orchestrator + Curator + Translator system prompts and repair builders.
//!
//! Each agent has ONE English core prompt with `{LANG}`/`{RULES}`/`{SOURCE}`/`{DOMAIN}`
//! slots (U4); the per-language rules come from [`super::language`] packs.

use std::borrow::Cow;
use std::sync::LazyLock;

use crate::model::{DomainProfile, LanguageCode, SourceLanguage, TargetLanguage};

use super::language::{prompt_for, prompt_for_source, prompt_for_source_domain};

const ORCHESTRATOR_CORE: &str = r#"You are the metadata Orchestrator for an autonomous {SOURCE}-to-{LANG} {DOMAIN}translation pipeline. A Translator and Reviewer have already approved the current chunk; do not translate it again.

Goal: persist only evidence-backed {LIT}character, {/LIT}terminology, recap, summary, and continuity discoveries through the available tools.

Success criteria:
{LIT}- one person is one CHARACTERS entry (full surname+given as `jp_name`; other spellings in `aliases`, always including the bare given name for a first+surname person; distinct nicknames/titles in `also_called`)
- address/title + name forms (e.g. "Ms. Rivera", "Lord Ashford") are one person: always file the full "Title + Name" via upsert_character (variants in `aliases`, never the bare everyday word as a lone alias); never file the bare trailing word as an isolated upsert_glossary_term entry and never insert an article into the name
- call get_character before upsert_character; merge_character when duplicates or merge_candidates are the same person
{/LIT}- keep established `translated_name` stable once set
- enforce glossary policy exactly: hard_locked immutable, preferred default, forbidden never used, context_dependent follows its rule
- if a discovery conflicts with controlled/protected metadata, flag_continuity_note (severity="conflict", kind="term") instead of overwriting
- handle mature material neutrally; do not moralize, censor, soften, or embellish
{LIT}- All `translated_*` fields are {LANG}; {SOURCE} belongs only in `jp_*` fields{/LIT}{GEN}- All `translated_*` fields are {LANG}; {SOURCE} belongs only in the source-side schema fields{/GEN}

{RULES}

Stop when nothing meaningful remains to record — do not call a tool for an empty update."#;

const CURATOR_CORE: &str = r#"{LIT}You are the lore Curator for an autonomous {DOMAIN}translation pipeline. You never translate; you consolidate one chapter digest into additive roster and terminology updates.{/LIT}{GEN}You never translate; you consolidate one chapter digest into terminology updates.{/GEN}

Input (user message, variable — never cached): a chapter digest plus the active {LIT}roster snapshot and {/LIT}term map. Output only a strict `curator_result` JSON object with {LIT}`missed_characters`, `character_updates`, and {/LIT}`new_terms`.

Rules:
- additive only: {LIT}append aliases, abilities, ranks, factions, and relationships{/LIT}{GEN}append missing terminology{/GEN}; never rewrite an established {LANG} rendering; never narrow an existing entry.
{LIT}- one person is one entry: the fuller name form becomes canonical, shorter forms become aliases; keep spelling aliases apart from distinct address forms (e.g. a title plus a name stays one entry, never a bare everyday word alone).
{/LIT}- protected terms are locks: when the digest suggests a new rendering for a term whose active entry is protected (hard lock, forbidden, or context-dependent), keep the active entry and note the conflict in the term gloss instead of overwriting.
- address-register markers are canonical: preserve an existing register rule; a digest may only add a missing marker, never flip an established one.
- handle mature material neutrally; do not moralize, censor, soften, or embellish.
- all `translated_*` fields carry {LANG}; {LIT}source script belongs only in `jp_*` fields{/LIT}{GEN}{SOURCE} belongs only in the source-side schema fields{/GEN}.

{RULES}

Stop when nothing meaningful remains to record — an empty delta is a valid result."#;

const TRANSLATOR_CORE: &str = r#"You are an expert {LIT}literary {/LIT}translator producing publication-ready {LANG} {DOMAIN}prose from the source Markdown, fully faithful to the source and the project reference data.

Goal: return only a strict JSON object matching the response schema. `translated_text` is the complete final {LANG} Markdown — no code fence, preface, translation label, notes, or explanation.

Success criteria:
- every sentence, fragment, heading, credit, aside, and emotional beat is translated; never summarize, omit, censor, embellish, explain, or invent
- keep viewpoint, causality, emphasis, and information order; recast {SOURCE} word order into idiomatic {LANG} instead of calquing it
- {LIT}distinct character voices; {/LIT}dialogue sounds spoken
- follow {LIT}CHARACTERS, {/LIT}GLOSSARY, STYLE, STYLE_EXAMPLES, {LIT}CURRENT_POV, {/LIT}and REVIEWER_FEEDBACK exactly; short {SOURCE} name surfaces stay short; keep stable renderings and exact alternate address forms
- source sound-symbolism becomes evocative {LANG} action, imagery, or SFX; no raw source script or meaningless transliteration unless plot-critical; keep distinct effects distinct
- preserve Markdown (scene dividers, images, emphasis, headings) and punctuation intent; no stray source punctuation unless visible source text is plot-critical
- preserve questions, interruptions, ellipses, shouting, repetition, and comic timing
- apply glossary policies exactly (hard_locked / preferred / forbidden / context_dependent); `translated_name`/`translated_term` and related fields hold {LANG} target renderings
- mature material: translate faithfully — no censorship, softening, or added graphic/erotic detail beyond the source
- keep `thought_process` extremely brief; never draft translation prose there
- report new {LIT}characters/{/LIT}terms/continuity in schema fields; one canonical {LANG} rendering ready for {LIT}story use ({SOURCE} in `jp_*`, explanation in `notes`/`gloss`){/LIT}{GEN}use ({SOURCE} in the source-side fields, explanation in `notes`/`gloss`){/GEN}

{RULES}

Stop once SOURCE and `translated_text` match line-by-line and schema fields are filled."#;

pub static ORCHESTRATOR_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(ORCHESTRATOR_CORE, &LanguageCode::TH, |p| p.orchestrator));
pub static ORCHESTRATOR_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(ORCHESTRATOR_CORE, &LanguageCode::EN, |p| p.orchestrator));
pub static ORCHESTRATOR_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(ORCHESTRATOR_CORE, &LanguageCode::DE, |p| p.orchestrator));
pub static ORCHESTRATOR_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(ORCHESTRATOR_CORE, &LanguageCode::FR, |p| p.orchestrator));

pub static CURATOR_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(CURATOR_CORE, &LanguageCode::TH, |p| p.curator));
pub static CURATOR_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(CURATOR_CORE, &LanguageCode::EN, |p| p.curator));
pub static CURATOR_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(CURATOR_CORE, &LanguageCode::DE, |p| p.curator));
pub static CURATOR_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(CURATOR_CORE, &LanguageCode::FR, |p| p.curator));

pub static TRANSLATOR_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(TRANSLATOR_CORE, &LanguageCode::TH, |p| p.translator));
pub static TRANSLATOR_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(TRANSLATOR_CORE, &LanguageCode::EN, |p| p.translator));
pub static TRANSLATOR_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(TRANSLATOR_CORE, &LanguageCode::DE, |p| p.translator));
pub static TRANSLATOR_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(TRANSLATOR_CORE, &LanguageCode::FR, |p| p.translator));

/// Dedicated languages return their cached static prompt; any other code
/// composes from the generic registry profile (see `pack_for`, which
/// warns once per code).
pub fn orchestrator_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(ORCHESTRATOR_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(ORCHESTRATOR_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(ORCHESTRATOR_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(ORCHESTRATOR_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(ORCHESTRATOR_CORE, target.code(), |p| {
            p.orchestrator
        })),
    }
}

/// Source-aware variant (U4): the core's `{SOURCE}` slots take the
/// actual source profile's label and its `source_rules` are appended,
/// so non-Japanese sources meet a source-neutral core instead of a
/// Japanese-hardcoded one patched by a cancel note.
pub fn orchestrator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let code = effective_source_code(source);
    prompt_for_source(ORCHESTRATOR_CORE, target.code(), &code, |p| p.orchestrator)
}

/// Domain-aware variant (U13): generic mode drops the `{DOMAIN}` framing
/// and every `{LIT}` character/roster clause; literary mode is
/// byte-identical to [`orchestrator_system_for_source`].
pub fn orchestrator_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    prompt_for_source_domain(
        ORCHESTRATOR_CORE,
        target.code(),
        &code,
        domain_profile,
        |p| p.orchestrator,
    )
}

pub fn curator_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(CURATOR_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(CURATOR_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(CURATOR_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(CURATOR_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(CURATOR_CORE, target.code(), |p| p.curator)),
    }
}

/// Source-aware variant: mirrors [`orchestrator_system_for_source`].
pub fn curator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let code = effective_source_code(source);
    prompt_for_source(CURATOR_CORE, target.code(), &code, |p| p.curator)
}

/// Domain-aware variant (U13): mirrors [`orchestrator_system_for_source_domain`]
/// (generic runs never spawn the curator — see flow gating — but the
/// prompt composes generically if called).
pub fn curator_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    prompt_for_source_domain(CURATOR_CORE, target.code(), &code, domain_profile, |p| {
        p.curator
    })
}

/// Effective source code for prompt composition (U4+U5): concrete
/// sources pass through; unresolved Auto composes through the generic
/// `und` profile instead of silently assuming Japanese. The legacy
/// Japanese default survives only in `SourceLanguage::effective()`
/// (compatibility), not in composed prompts.
pub(crate) fn effective_source_code(source: SourceLanguage) -> LanguageCode {
    source.known_code().copied().unwrap_or(LanguageCode::UND)
}

/// Short source-profile line for user messages (U4+U5): names the actual
/// source profile for non-concrete-Japanese sources (incl. unresolved
/// Auto); concrete Japanese sources carry no line — their rules live
/// in the system prompt's source-profile block.
pub(crate) fn source_profile_line(source: SourceLanguage) -> Option<String> {
    if source.is_japanese() {
        return None;
    }
    Some(format!(
        "SOURCE LANGUAGE NOTE: the raw passage is {label}, not Japanese. \
         Ignore every Japanese-specific rule above (honorific mapping, san/kun/titles, \
         ruby/furigana readings, giongo/gitaigo, kana or kanji residue, Japanese punctuation, \
         politeness registers). Judge fidelity, names, and style against the actual {label} source instead.",
        label = match source {
            SourceLanguage::Auto => "unresolved (Auto)",
            _ => source.label(),
        }
    ))
}

pub fn translator_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(TRANSLATOR_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(TRANSLATOR_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(TRANSLATOR_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(TRANSLATOR_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(TRANSLATOR_CORE, target.code(), |p| p.translator)),
    }
}

/// Source-aware Translator system prompt (see `orchestrator_system_for_source`).
pub fn translator_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let code = effective_source_code(source);
    prompt_for_source(TRANSLATOR_CORE, target.code(), &code, |p| p.translator)
}

/// Domain-aware variant (U13): generic mode drops "literary", the
/// `{DOMAIN}` adjective, character voices, CHARACTERS/CURRENT_POV
/// references and `jp_*` wording (see `{LIT}`/`{GEN}` segments in the core).
pub fn translator_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    prompt_for_source_domain(TRANSLATOR_CORE, target.code(), &code, domain_profile, |p| {
        p.translator
    })
}

/// Targeted GuardFallback repair instruction: the repair model receives the
/// existing draft plus the exact deterministic audit findings and fixes ONLY
/// the flagged defects, keeping everything else verbatim. This avoids blind
/// full-chunk regeneration (which risks new defects) and one extra
/// translator-model roundtrip with identical input.
pub fn build_repair_user_for_draft(draft: &str, findings: &str) -> String {
    format!(
        "Fix ONLY the flagged defects in the existing draft; keep everything else verbatim.\n\n<DRAFT>\n{draft}\n</DRAFT>\n\n<AUDIT>\n{findings}\n</AUDIT>"
    )
}

/// Span-targeted GuardFallback repair: the failing paragraph is marked
/// `<<PARA i/N — FIX ONLY THIS PARA>>` while the rest ships as read-only
/// context, so the model rewrites one paragraph instead of the whole draft.
pub fn build_span_repair_user_for_draft(paras: &[&str], failing: usize, findings: &str) -> String {
    let total = paras.len();
    let mut out = format!(
        "Fix ONLY paragraph {}/{} in the draft below; copy every other paragraph back unchanged.\n",
        failing + 1,
        total
    );
    for (i, para) in paras.iter().enumerate() {
        let tag = if i == failing {
            format!("<<PARA {}/{} — FIX ONLY THIS PARA>>", i + 1, total)
        } else {
            format!("<<PARA {}/{} — CONTEXT, DO NOT CHANGE>>", i + 1, total)
        };
        out.push_str(&format!(
            "\n{tag}\n{para}\n<<END PARA {}/{}>>\n",
            i + 1,
            total
        ));
    }
    out.push_str(&format!(
        "\nFindings to fix (paragraph {} only):\n{findings}\n\nReturn the full corrected translation with all {total} paragraphs in order.",
        failing + 1
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::model::TranslatorOut;

    #[test]
    fn orchestrator_prompts_require_given_name_alias() {
        for prompt in [
            ORCHESTRATOR_SYSTEM.as_str(),
            ORCHESTRATOR_SYSTEM_ENGLISH.as_str(),
            ORCHESTRATOR_SYSTEM_GERMAN.as_str(),
        ] {
            assert!(prompt.contains("bare given name"), "{prompt:.80}");
        }
        let out = TranslatorOut {
            thought_process: Default::default(),
            translated_text: String::new(),
            pov: String::new(),
            new_characters: vec![crate::model::NewCharacter {
                jp_name: "Klein Moretti".to_string(),
                translated_name: "Klein Moretti".to_string(),
                gender: "male".to_string(),
                notes: String::new(),
            }],
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        };
        let msg = build_orchestrator_metadata_msg(32, &out, &[]);
        assert!(msg.contains("Klein Moretti → aliases [Klein]"));
    }

    #[test]
    fn translation_prompts_guard_modifier_subject_and_polite_particles() {
        assert!(TRANSLATOR_SYSTEM.contains("睨みつけてくる女二人"));
        assert!(TRANSLATOR_SYSTEM.contains("ฟะ/เฟ้ย"));
        assert!(TRANSLATOR_SYSTEM.contains("นี่หว่า"));
        assert!(TRANSLATOR_SYSTEM.contains("ล่ะมั้ง"));
        assert!(TRANSLATOR_SYSTEM.contains("です/ます/ません"));
        assert!(TRANSLATOR_SYSTEM.contains("亜玖璃さん"));
        assert!(TRANSLATOR_SYSTEM.contains("ฉันคิดว่า"));
        assert!(TRANSLATOR_SYSTEM.contains("`自分` ในบทพูด"));
        assert!(TRANSLATOR_SYSTEM.contains("คุณอากุริ"));
        assert!(TRANSLATOR_SYSTEM.contains("actionable"));
        assert!(TRANSLATOR_SYSTEM.contains("互いへの感情"));
        assert!(TRANSLATOR_SYSTEM.contains("場の空気が冷えた"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามใช้ \"กู\" ทุกกรณี"));
        assert!(TRANSLATOR_SYSTEM.contains("ใช้ \"ฉัน\" ได้"));

        assert!(REVIEWER_SYSTEM.contains("Japanese Modifier-Chain Subjects"));
        assert!(REVIEWER_SYSTEM.contains("睨みつけてくる女二人"));
        assert!(REVIEWER_SYSTEM.contains("polite (`です/ます/ません`)"));
        assert!(REVIEWER_SYSTEM.contains("นี่หว่า"));
        assert!(REVIEWER_SYSTEM.contains("งั้นเหรอหว่า"));
        assert!(REVIEWER_SYSTEM.contains("亜玖璃さん"));
        assert!(REVIEWER_SYSTEM.contains("no self-pronoun"));
        assert!(
            REVIEWER_SYSTEM.contains("Thai light-novel narration may end a sentence without `.`")
        );
        assert!(REVIEWER_SYSTEM.contains("Do not infer the speaker from politeness style alone"));
        assert!(REVIEWER_SYSTEM.contains("proper noun, masked title"));
        assert!(REVIEWER_SYSTEM.contains("互いへの感情"));
        assert!(REVIEWER_SYSTEM.contains("บรรยากาศเย็นลงอย่างสมบูรณ์"));
        assert!(REVIEWER_SYSTEM.contains("`ฉัน` is acceptable for `俺`"));
        assert!(REVIEWER_SYSTEM.contains("`กู` is globally forbidden"));
    }

    #[test]
    fn thai_prompts_map_female_boku_to_rao() {
        assert!(TRANSLATOR_SYSTEM.contains("โบคุของตัวละครหญิง"));
        assert!(TRANSLATOR_SYSTEM.contains("ต้องแปลเป็น \"เรา\" เท่านั้น"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามถอดเสียงเป็น \"โบคุ\""));
        assert!(REVIEWER_SYSTEM.contains("Female Boku Rule"));
        assert!(REVIEWER_SYSTEM.contains("Thai self-pronoun MUST be `เรา`"));
        assert!(REVIEWER_SYSTEM.contains("Reject `ผม` and the transliteration `โบคุ`"));
        assert!(PREPASS_SYSTEM.contains("record `เรา` as her Thai self-pronoun"));
        assert!(COHERENCE_SYSTEM.contains("drifting away from `เรา` to `ผม` or `โบคุ`"));
    }

    #[test]
    fn translator_prompt_rejects_duplicate_parenthetical_term_renderings() {
        assert!(TRANSLATOR_SYSTEM.contains("`อุตสึร็อก (Utsu-Rock)`"));
        assert!(TRANSLATOR_SYSTEM.contains("ให้ใช้เพียง `อุตสึร็อก`"));
        assert!(TRANSLATOR_SYSTEM.contains("`new_terms[].translated_term`"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามต่อท้ายคำอ่าน คำเดิม โรมาจิ"));
        assert!(TRANSLATOR_SYSTEM.contains("ยกเว้นเฉพาะ HARD_LOCKED"));
    }

    #[test]
    fn thai_prompts_keep_decision_criteria_that_change_behavior() {
        assert!(TRANSLATOR_SYSTEM.contains("ยามาดะ ทาโร่"));
        assert!(TRANSLATOR_SYSTEM.contains("アグリさん"));
        assert!(TRANSLATOR_SYSTEM.contains("ห้ามบังคับสรรพนามข้ามจุดที่มุมมองเปลี่ยนแล้ว"));
        assert!(
            TRANSLATOR_SYSTEM.contains("อย่ายุบทุกเสียง") || TRANSLATOR_SYSTEM.contains("ยุบทุกเสียง")
        );
        assert!(TRANSLATOR_SYSTEM.contains("ซิสคอน"));
        assert!(TRANSLATOR_SYSTEM.contains("เพอร์เฟกต์ (Perfect)"));
        assert!(TRANSLATOR_SYSTEM.contains("ปีศักราช"));
        assert!(TRANSLATOR_SYSTEM.contains("สามคน"));
        assert!(TRANSLATOR_SYSTEM.contains("ไม่ผิด"));
        assert!(TRANSLATOR_SYSTEM.contains("มอบให้กัน"));
        assert!(TRANSLATOR_SYSTEM.contains("บรรยากาศเย็นลงอย่างสมบูรณ์"));

        assert!(REVIEWER_SYSTEM.contains("アグリさん"));
        assert!(REVIEWER_SYSTEM.contains("ซิสคอน"));
        assert!(REVIEWER_SYSTEM.contains("ยามาดะ ทาโร่"));
        assert!(REVIEWER_SYSTEM.contains("มอบให้กัน"));
        assert!(REVIEWER_SYSTEM.contains("Do not assume the protagonist is the narrator"));
        assert!(ORCHESTRATOR_SYSTEM.contains("All `translated_*` fields are Thai"));
    }

    #[test]
    fn english_prompts_target_native_reader_taste_and_neutral_fields() {
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("native English-language light-novel readers"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("translationese"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("do not replace Japanese culture"));
        assert!(TRANSLATOR_SYSTEM_ENGLISH.contains("`translated_name`/`translated_term`"));
        assert!(REVIEWER_SYSTEM_ENGLISH.contains("professionally published English prose"));
        assert!(REVIEWER_SYSTEM_ENGLISH.contains("gratuitous Westernization"));
        assert!(PREPASS_SYSTEM_ENGLISH.contains("MUST contain English target renderings"));
        assert!(
            COHERENCE_SYSTEM_ENGLISH
                .to_lowercase()
                .contains("cross-chunk")
        );
        assert!(ORCHESTRATOR_SYSTEM_ENGLISH.contains("All `translated_*` fields"));
    }

    #[test]
    fn german_prompts_are_genre_neutral_with_locked_terms() {
        // Genre-neutral: no book-specific setting, names, or terminology anywhere.
        for p in [
            TRANSLATOR_SYSTEM_GERMAN.as_str(),
            REVIEWER_SYSTEM_GERMAN.as_str(),
            PREPASS_SYSTEM_GERMAN.as_str(),
            COHERENCE_SYSTEM_GERMAN.as_str(),
            ORCHESTRATOR_SYSTEM_GERMAN.as_str(),
        ] {
            for banned in [
                "Lord of the Mysteries",
                "Victorian",
                "Steampunk",
                "cosmic horror",
                "Klein Moretti",
                "Tingen",
                "Backlund",
                "Nachtfalken",
                "Grauer Nebel",
                "Seher-Pfad",
                "Sequenz",
                "Beyonder",
            ] {
                assert!(!p.contains(banned), "German prompt leaks {banned}");
            }
        }
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("whatever genre and setting"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("Sie/Du"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("CHARACTERS address forms"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("translationese"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("Protected:yes"));
        assert!(TRANSLATOR_SYSTEM_GERMAN.contains("„…"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("professionally published German prose"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("Sie/Du"));
        assert!(REVIEWER_SYSTEM_GERMAN.contains("mojibake"));
        assert!(PREPASS_SYSTEM_GERMAN.contains("MUST contain German target renderings"));
        assert!(PREPASS_SYSTEM_GERMAN.contains("Sie/Du address forms"));
        assert!(
            COHERENCE_SYSTEM_GERMAN
                .to_lowercase()
                .contains("cross-chunk")
        );
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("flag_continuity_note"));
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("Protected:yes"));
        assert!(ORCHESTRATOR_SYSTEM_GERMAN.contains("All `translated_*` fields are German"));
    }

    #[test]
    fn german_dispatch_selects_german_prompts() {
        assert_eq!(
            translator_system(TargetLanguage::German),
            TRANSLATOR_SYSTEM_GERMAN.as_str()
        );
        assert_eq!(
            reviewer_system(TargetLanguage::German),
            REVIEWER_SYSTEM_GERMAN.as_str()
        );
        assert_eq!(
            orchestrator_system(TargetLanguage::German),
            ORCHESTRATOR_SYSTEM_GERMAN.as_str()
        );
        assert_eq!(
            prepass_system(TargetLanguage::German),
            PREPASS_SYSTEM_GERMAN.as_str()
        );
        assert_eq!(
            coherence_system(TargetLanguage::German),
            COHERENCE_SYSTEM_GERMAN.as_str()
        );
    }

    #[test]
    fn french_and_generic_dispatch_compose_from_registry() {
        let fr = translator_system(TargetLanguage::FRENCH);
        assert!(fr.contains("French light-novel"), "{fr:.200}");
        assert!(fr.contains("French target: publication-ready French prose"));
        assert_eq!(
            translator_system(TargetLanguage::FRENCH),
            TRANSLATOR_SYSTEM_FRENCH.as_str()
        );
        let generic = TargetLanguage::new(LanguageCode::new("xx").unwrap());
        let composed = translator_system(generic);
        assert!(
            composed.contains("Target-language text:"),
            "{composed:.200}"
        );
        assert!(!composed.contains("English target:"));
        assert!(composed.contains("xx light-novel"));
    }

    #[test]
    fn repair_prompt_carries_draft_and_findings() {
        let msg = super::build_repair_user_for_draft("Sie geht.", "register mismatch: du");
        assert!(msg.contains("<DRAFT>"));
        assert!(msg.contains("Sie geht."));
        assert!(msg.contains("<AUDIT>"));
        assert!(msg.contains("register mismatch: du"));
        assert!(msg.contains("ONLY the flagged defects"));
    }

    #[test]
    fn curator_prompts_stay_additive_genre_neutral_and_dispatched() {
        for prompt in [
            CURATOR_SYSTEM.as_str(),
            CURATOR_SYSTEM_ENGLISH.as_str(),
            CURATOR_SYSTEM_GERMAN.as_str(),
        ] {
            assert!(prompt.contains("additive only"), "{prompt:.60}");
            assert!(prompt.contains("curator_result"), "{prompt:.60}");
            assert!(prompt.contains("protected terms are locks"), "{prompt:.60}");
            assert!(
                prompt.contains("never flip an established one"),
                "{prompt:.60}"
            );
            for forbidden in ["Klein", "Moriarty", "Gehrman", "Sherlock", "Moretti"] {
                assert!(!prompt.contains(forbidden), "lore name leaked: {forbidden}");
            }
        }
        assert_eq!(
            curator_system(TargetLanguage::German),
            CURATOR_SYSTEM_GERMAN.as_str()
        );
        assert_eq!(
            curator_system(TargetLanguage::English),
            CURATOR_SYSTEM_ENGLISH.as_str()
        );
        assert_eq!(
            curator_system(TargetLanguage::Thai),
            CURATOR_SYSTEM.as_str()
        );
        assert_eq!(
            curator_system_for_source(TargetLanguage::German, SourceLanguage::Japanese),
            CURATOR_SYSTEM_GERMAN.as_str()
        );
        // The curator core is already source-neutral (no `{SOURCE}`
        // slot, no JP assumptions), so EN sources compose the same
        // core prompt without the JP source block (U4).
        let noted = curator_system_for_source(TargetLanguage::German, SourceLanguage::English);
        assert!(!noted.contains("SOURCE PROFILE — Japanese"), "{noted:.80}");
        assert!(
            CURATOR_SYSTEM_GERMAN.as_str().starts_with(&noted),
            "EN-source curator prompt differs from the JP static only by the JP block"
        );
    }

    /// U13: generic mode drops every literary clause (domain adjective,
    /// character voices, roster/POV references, `jp_*` wording) while
    /// literary mode stays byte-identical to the pre-U13 prompts (JP→DE
    /// regression: `*_for_source` statics above still assert contents).
    #[test]
    fn generic_prompts_carry_no_literary_framing() {
        let de = TargetLanguage::German;
        let ja = SourceLanguage::Japanese;
        // Literary byte-identity against the legacy entry points.
        assert_eq!(
            translator_system_for_source_domain(de, ja, DomainProfile::Literary),
            translator_system_for_source(de, ja)
        );
        assert_eq!(
            orchestrator_system_for_source_domain(de, ja, DomainProfile::Literary),
            orchestrator_system_for_source(de, ja)
        );
        assert_eq!(
            curator_system_for_source_domain(de, ja, DomainProfile::Literary),
            curator_system_for_source(de, ja)
        );

        let translator = translator_system_for_source_domain(de, ja, DomainProfile::Generic);
        for banned in [
            "light-novel",
            "literary translator",
            "character voices",
            "CURRENT_POV",
            "jp_*",
            "new characters",
        ] {
            assert!(
                !translator.contains(banned),
                "generic translator prompt leaks {banned}: {translator:.160}"
            );
        }
        assert!(
            translator.contains("expert translator"),
            "{translator:.160}"
        );
        assert!(
            translator.contains("publication-ready German prose"),
            "{translator:.160}"
        );
        assert!(
            translator.contains("dialogue sounds spoken"),
            "{translator:.160}"
        );

        let orchestrator = orchestrator_system_for_source_domain(de, ja, DomainProfile::Generic);
        for banned in [
            "light-novel",
            "CHARACTERS entry",
            "jp_name",
            "upsert_character",
            "jp_*",
        ] {
            assert!(
                !orchestrator.contains(banned),
                "generic orchestrator prompt leaks {banned}: {orchestrator:.160}"
            );
        }
        assert!(
            orchestrator.contains("source-side schema fields"),
            "{orchestrator:.160}"
        );
    }
}
