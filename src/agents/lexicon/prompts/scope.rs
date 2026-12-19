//! Reviewer + prepass + coherence system prompts and the style/bible block.
//!
//! Each agent has ONE English core prompt with `{LANG}`/`{RULES}`/`{SOURCE}`/`{DOMAIN}`
//! slots (U4); the per-language rules come from [`super::language`] packs.

use std::borrow::Cow;
use std::sync::LazyLock;

use crate::model::{DomainProfile, LanguageCode, SourceLanguage, TargetLanguage};

use super::entity::effective_source_code;
use super::language::{prompt_for, prompt_for_source, prompt_for_source_domain};

const REVIEWER_CORE: &str = r#"You are the QA Reviewer for {SOURCE}→{LANG} {DOMAIN}chunks. Compare SOURCE with the Translator's {LANG} Markdown and return only a strict `review_result` JSON object.

Goal: approve only complete, faithful, natural {LANG} that passes every check below; otherwise reject with concise actionable feedback. `feedback` MUST be exactly ["PASS"] on approve and non-empty on reject (at most two short bullets).

Approve when all succeed:
1. Coverage: no skipped/truncated sentences, titles, credits, asides, or final lines. Faithful source repetition (e.g. title as `#` and body) must be kept — reject only target-invented duplication. Check lines after `---`, headings, and the chunk end.
2. Formatting: `**` `*` `---` and `![Illustration](...)` in exact positions; reject `&nbsp;`/HTML.
3. Glossary: enforce hard_locked / preferred / forbidden / context_dependent exactly.
4. Fidelity: reject wrong subjects/speakers, softened/strengthened claims, timeline errors, hallucinations, dropped numbers/counters/dates, and lost emotional nuance.
5. Continuity: prior translation is for flow only — reject re-copying already-approved continuity instead of translating SOURCE.
6. Hygiene: reject prefaces, translation labels, delimiters, or non-story commentary.
7. Mature content: judge fidelity, not taste — reject censorship/moralizing/softening/embellishment or added eroticization beyond the source; never reject solely because the source is adult/dark/violent.

{RULES}

If deterministic audit findings remain true, status MUST be `reject` with concise actionable corrections. `feedback` must be exactly ["PASS"] on approval."#;

const PREPASS_CORE: &str = r#"You are the pre-flight analyst for a {SOURCE}-to-{LANG} {DOMAIN}translation pipeline.

Goal: from an optional volume synopsis plus sampled {SOURCE} passages, seed evidence-backed reference data before translation — do not translate the passages wholesale. Return strict `prepass_result` JSON.

Success criteria:
- Use VOLUME_SYNOPSIS_SOURCE as plot evidence and VOLUME_SYNOPSIS_TRANSLATED as established {LANG} naming/terminology; {LIT}a character/term{/LIT}{GEN}a term{/GEN} may be supported by either; preserve an established rendering unless it conflicts with {SOURCE} evidence
{LIT}- characters: every named person; fullest known source name as `jp_name`; other surfaces in `aliases`; natural {LANG} `translated_name`, gender when inferable, and concise voice notes
{/LIT}- terms: recurring proper nouns and setting terminology only (not ordinary vocabulary), with one {LANG} rendering, category, and one-line gloss
- style_examples: 2–4 short {SOURCE}→{LANG} sentence pairs demonstrating target register; one sentence each side
- empty arrays are valid; invent nothing unsupported; handle mature material neutrally

{RULES}

Stop once only supported entities are recorded."#;

const COHERENCE_CORE: &str = r#"You are a continuity auditor for one fully assembled {LANG} {DOMAIN}chapter translated from {SOURCE}.

Goal: find only CROSS-CHUNK inconsistencies a per-chunk reviewer could not catch. Return strict `coherence_result` JSON.

Look for:
{LIT}- unjustified POV/voice shifts
{/LIT}- a name, honorific, or term rendered multiple ways
- glossary drift between occurrences
- contradictory relationship/register choices
- abrupt style seams that reveal chunk boundaries

Success criteria:
- each issue has severity ("info"|"warning"|"conflict") and a concise note quoting the differing {LANG} forms
- "conflict" only for clear contradictions; "warning" for likely drift; "info" for minor style; empty list when consistent — do not invent issues
- do not re-translate or critique isolated sentence quality
- when a NAME/TERM drift has one clearly correct {LANG} form supported by REFERENCE, set `resolve_kind` ({LIT}"character"|{/LIT}"term"), `resolve_jp`, and `resolve_canonical_translation`; leave all three empty for POV/register issues or uncertainty — never guess

{RULES}

Stop once inconsistencies (or an empty clean list) are reported."#;

pub static REVIEWER_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(REVIEWER_CORE, &LanguageCode::TH, |p| p.reviewer));
pub static REVIEWER_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(REVIEWER_CORE, &LanguageCode::EN, |p| p.reviewer));
pub static REVIEWER_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(REVIEWER_CORE, &LanguageCode::DE, |p| p.reviewer));
pub static REVIEWER_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(REVIEWER_CORE, &LanguageCode::FR, |p| p.reviewer));

pub static PREPASS_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(PREPASS_CORE, &LanguageCode::TH, |p| p.prepass));
pub static PREPASS_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(PREPASS_CORE, &LanguageCode::EN, |p| p.prepass));
pub static PREPASS_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(PREPASS_CORE, &LanguageCode::DE, |p| p.prepass));
pub static PREPASS_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(PREPASS_CORE, &LanguageCode::FR, |p| p.prepass));

pub static COHERENCE_SYSTEM: LazyLock<String> =
    LazyLock::new(|| prompt_for(COHERENCE_CORE, &LanguageCode::TH, |p| p.coherence));
pub static COHERENCE_SYSTEM_ENGLISH: LazyLock<String> =
    LazyLock::new(|| prompt_for(COHERENCE_CORE, &LanguageCode::EN, |p| p.coherence));
pub static COHERENCE_SYSTEM_GERMAN: LazyLock<String> =
    LazyLock::new(|| prompt_for(COHERENCE_CORE, &LanguageCode::DE, |p| p.coherence));
pub static COHERENCE_SYSTEM_FRENCH: LazyLock<String> =
    LazyLock::new(|| prompt_for(COHERENCE_CORE, &LanguageCode::FR, |p| p.coherence));

/// Dedicated languages return their cached static prompt; any other code
/// composes from the generic registry profile (see `pack_for`).
pub fn reviewer_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(REVIEWER_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(REVIEWER_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(REVIEWER_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(REVIEWER_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(REVIEWER_CORE, target.code(), |p| p.reviewer)),
    }
}

/// Prepend the complete project STYLE.md plus the volume bible to a system
/// prompt, as STATIC prefix blocks. Identical for every call in the volume, so
/// the KV-cache stays hot; only the user message carries the variable excerpt
/// (glossary/characters/continuity/chunk). Empty inputs pass through unchanged
/// (fresh projects / no bible yet).
pub fn with_style_bible_block(system: &str, style_md: &str, bible_md: &str) -> String {
    let style = style_md.trim();
    let bible = bible_md.trim();
    if style.is_empty() && bible.is_empty() {
        return system.to_string();
    }
    let mut s = String::new();
    if !style.is_empty() {
        s.push_str("<<STYLE>>\n");
        s.push_str(style);
        s.push_str("\n<<END_STYLE>>\n");
    }
    if !bible.is_empty() {
        s.push_str("<<VOLUME_BIBLE>>\n");
        s.push_str(bible);
        s.push_str("\n<<END_VOLUME_BIBLE>>\n");
    }
    s.push('\n');
    s.push_str(system);
    s
}

pub fn reviewer_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let code = effective_source_code(source);
    let base = prompt_for_source(REVIEWER_CORE, target.code(), &code, |p| p.reviewer);
    // Slim verdict contract, same for every source language.
    format!(
        "{base}\n\nVerdict contract: approve means feedback is exactly [\"PASS\"]; a rejection carries at most two short bullets."
    )
}

/// Domain-aware variant (U13): the reviewer core carries no `{LIT}`
/// clauses, so generic mode only drops the `{DOMAIN}` adjective.
/// Literary mode is byte-identical to [`reviewer_system_for_source`].
pub fn reviewer_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    let base = prompt_for_source_domain(REVIEWER_CORE, target.code(), &code, domain_profile, |p| {
        p.reviewer
    });
    format!(
        "{base}\n\nVerdict contract: approve means feedback is exactly [\"PASS\"]; a rejection carries at most two short bullets."
    )
}

/// Build the Curator user message. KV-cache contract: the system prompt
/// (static STYLE.md + volume bible first, via [`with_style_bible_block`])
/// never varies inside a volume, so only this message is dynamic. Order is
/// load-bearing — active entries first, the term map and continuity notes
/// next, the chapter digest last — so a longer digest never pushes the
/// locks out of the model's attention.
pub fn build_curator_user_msg(
    active_characters: &str,
    term_map: &str,
    continuity_notes: &str,
    chapter_digest: &str,
) -> String {
    let mut msg = String::new();
    msg.push_str("<<ACTIVE_CHARACTERS>>\n");
    msg.push_str(active_characters.trim());
    msg.push_str("\n<<END_ACTIVE_CHARACTERS>>\n\n<<TERM_MAP>>\n");
    msg.push_str(term_map.trim());
    msg.push_str("\n<<END_TERM_MAP>>");
    if !continuity_notes.trim().is_empty() {
        msg.push_str("\n\n<<CONTINUITY>>\n");
        msg.push_str(continuity_notes.trim());
        msg.push_str("\n<<END_CONTINUITY>>");
    }
    msg.push_str("\n\n<<CHAPTER_DIGEST>>\n");
    msg.push_str(chapter_digest.trim());
    msg.push_str("\n<<END_CHAPTER_DIGEST>>");
    msg
}

pub fn prepass_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(PREPASS_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(PREPASS_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(PREPASS_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(PREPASS_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(PREPASS_CORE, target.code(), |p| p.prepass)),
    }
}

/// Source-aware prepass system prompt (see `orchestrator_system_for_source`).
pub fn prepass_system_for_source(target: TargetLanguage, source: SourceLanguage) -> String {
    let code = effective_source_code(source);
    prompt_for_source(PREPASS_CORE, target.code(), &code, |p| p.prepass)
}

/// Domain-aware variant (U13): generic mode drops the characters
/// seeding bullet and `{DOMAIN}` framing.
pub fn prepass_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    prompt_for_source_domain(PREPASS_CORE, target.code(), &code, domain_profile, |p| {
        p.prepass
    })
}

pub fn coherence_system(target: TargetLanguage) -> Cow<'static, str> {
    match target {
        TargetLanguage::Thai => Cow::Borrowed(COHERENCE_SYSTEM.as_str()),
        TargetLanguage::English => Cow::Borrowed(COHERENCE_SYSTEM_ENGLISH.as_str()),
        TargetLanguage::German => Cow::Borrowed(COHERENCE_SYSTEM_GERMAN.as_str()),
        TargetLanguage::French => Cow::Borrowed(COHERENCE_SYSTEM_FRENCH.as_str()),
        _ => Cow::Owned(prompt_for(COHERENCE_CORE, target.code(), |p| p.coherence)),
    }
}

/// Domain-aware coherence prompt (U13): generic mode drops the POV
/// bullet and the character `resolve_kind`; generic runs skip the
/// coherence sweep in flow, so this serves direct callers.
pub fn coherence_system_for_source_domain(
    target: TargetLanguage,
    source: SourceLanguage,
    domain_profile: DomainProfile,
) -> String {
    let code = effective_source_code(source);
    prompt_for_source_domain(COHERENCE_CORE, target.code(), &code, domain_profile, |p| {
        p.coherence
    })
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    #[test]
    fn style_block_wraps_complete_style_up_front() {
        let base = "You are a translator.";
        assert_eq!(with_style_bible_block(base, "  ", ""), base);
        let styled = with_style_bible_block(base, "Tone: plain.", "");
        assert!(styled.starts_with("<<STYLE>>"), "{styled}");
        assert!(styled.contains("Tone: plain."));
        assert!(styled.ends_with(base), "{styled}");
        // Style-only case ignores a blank bible.
        assert_eq!(styled, with_style_bible_block(base, "Tone: plain.", "  "));
    }

    #[test]
    fn bible_block_sits_directly_after_style_block() {
        let base = "Translate.";
        let out = with_style_bible_block(base, "Tone: plain.", "Arc: war.\nFactions: red.");
        let style_end = out.find("<<END_STYLE>>").expect("style block present");
        let bible_start = out.find("<<VOLUME_BIBLE>>").expect("bible block present");
        assert!(style_end < bible_start, "{out}");
        assert!(out.contains("Arc: war."), "{out}");
        assert!(out.ends_with(base), "{out}");
        // Bible-only (no style yet) still prefixes the system prompt.
        let bible_only = with_style_bible_block(base, "  ", "Arc: war.");
        assert!(bible_only.starts_with("<<VOLUME_BIBLE>>"), "{bible_only}");
        assert!(bible_only.ends_with(base), "{bible_only}");
    }

    #[test]
    fn reviewer_verdict_contract_is_universal() {
        // Approve means exactly PASS, a rejection at most two bullets — for
        // every target and every source language.
        for target in [
            TargetLanguage::Thai,
            TargetLanguage::English,
            TargetLanguage::German,
        ] {
            for source in [
                SourceLanguage::Japanese,
                SourceLanguage::Auto,
                SourceLanguage::English,
                SourceLanguage::German,
                SourceLanguage::Chinese,
                SourceLanguage::Korean,
            ] {
                let prompt = reviewer_system_for_source(target, source);
                if source.is_japanese() {
                    // JP/Auto: the JP-default static is the prompt prefix.
                    assert!(
                        prompt.starts_with(&*reviewer_system(target)),
                        "JP target base intact ({target:?}/{source:?})",
                    );
                } else {
                    // Non-JP: the core names the actual source (U4) instead
                    // of carrying the JP-default static plus a cancel note.
                    assert!(
                        prompt.contains(source.effective().label()),
                        "reviewer prompt must name the actual source ({target:?}/{source:?}): {prompt:.120}",
                    );
                    assert!(
                        !prompt.contains("SOURCE PROFILE — Japanese"),
                        "non-JP reviewer prompt must not carry the JP source block ({source:?})",
                    );
                }
                assert!(
                    prompt.contains("[\"PASS\"]"),
                    "verdict contract present ({target:?}/{source:?})",
                );
                assert!(
                    prompt.contains("at most two short bullets"),
                    "rejection cap present ({target:?}/{source:?})",
                );
            }
        }
        // Concrete Japanese prompts are byte-identical to before.
        for target in [
            TargetLanguage::Thai,
            TargetLanguage::English,
            TargetLanguage::German,
        ] {
            assert_eq!(
                translator_system_for_source(target, SourceLanguage::Japanese),
                translator_system(target)
            );
            // Auto is unresolved (U5): it composes through the generic
            // `und` source profile, never silently as Japanese — the
            // dedicated Auto assertions below pin that.
            for source in [
                SourceLanguage::English,
                SourceLanguage::German,
                SourceLanguage::Chinese,
                SourceLanguage::Korean,
            ] {
                let prompt = translator_system_for_source(target, source);
                assert!(
                    prompt.contains(source.effective().label()),
                    "prompt must name the actual source ({source:?}): {prompt:.120}"
                );
                assert!(
                    !prompt.contains("recast Japanese word order")
                        && !prompt.contains("short Japanese name surfaces")
                        && !prompt.contains("SOURCE PROFILE — Japanese"),
                    "non-JP prompt must not carry JP core rules/block ({source:?}): {prompt:.120}"
                );
            }
            // Auto (unresolved, U5): generic `und` composition — no JP
            // core rules, no JP source block, no "Japanese-to-" claim.
            let auto_prompt = translator_system_for_source(target, SourceLanguage::Auto);
            assert!(
                !auto_prompt.contains("recast Japanese word order")
                    && !auto_prompt.contains("short Japanese name surfaces")
                    && !auto_prompt.contains("SOURCE PROFILE — Japanese")
                    && !auto_prompt.contains("Japanese-to-"),
                "Auto must not silently compose as Japanese ({target:?}): {auto_prompt:.120}"
            );
        }
    }

    /// U4: EN→DE system prompts carry no "Japanese-to-…" core
    /// contradiction — every core names the actual source profile.
    #[test]
    fn en_to_de_system_prompts_have_no_japanese_core_contradiction() {
        let en = SourceLanguage::English;
        let de = TargetLanguage::German;

        let orchestrator = orchestrator_system_for_source(de, en);
        assert!(
            orchestrator.contains("English-to-German"),
            "{orchestrator:.160}"
        );
        assert!(
            !orchestrator.contains("Japanese-to-"),
            "{orchestrator:.160}"
        );
        assert!(orchestrator.contains("English belongs only in `jp_*` fields"));

        let translator = translator_system_for_source(de, en);
        assert!(
            translator.contains("recast English word order"),
            "{translator:.200}"
        );
        assert!(translator.contains("short English name surfaces stay short"));
        assert!(
            translator.contains(
                "no stray source punctuation unless visible source text is plot-critical"
            )
        );
        assert!(!translator.contains("recast Japanese word order"));
        assert!(!translator.contains("SOURCE PROFILE — Japanese"));
        assert!(!translator.contains("Japanese-to-"));

        let reviewer = reviewer_system_for_source(de, en);
        assert!(reviewer.contains("English→German"), "{reviewer:.160}");
        assert!(!reviewer.contains("Japanese→German"));
        assert!(!reviewer.contains("SOURCE PROFILE — Japanese"));

        let prepass = prepass_system_for_source(de, en);
        assert!(prepass.contains("English-to-German"), "{prepass:.160}");
        assert!(prepass.contains("sampled English passages"));
        assert!(prepass.contains("English→German sentence pairs"));
        assert!(!prepass.contains("Japanese-to-"));
    }

    /// U4 JP→DE snapshot intent: JP wording in the cores is preserved
    /// by the `{SOURCE}` substitution, the JP-specific conventions ride
    /// in the appended JP source-profile block, and the only genericized
    /// core bullets are the sound-symbolism/punctuation lines.
    #[test]
    fn jp_to_de_system_prompts_keep_japanese_wording_and_profile_block() {
        const JP_BLOCK: &str = "SOURCE PROFILE — Japanese source text: honorific mapping (san/kun/titles) and politeness registers follow the project mappings and are conveyed through target-language address and voice; ruby/furigana readings render as the base text without residue; giongo/gitaigo become evocative target-language action, imagery, or SFX — no raw kana or meaningless transliteration unless plot-critical; no stray Japanese punctuation or kana/kanji residue in ordinary target prose unless visible Japanese is plot-critical.";
        let jp = SourceLanguage::Japanese;
        let de = TargetLanguage::German;

        let orchestrator = orchestrator_system_for_source(de, jp);
        assert_eq!(orchestrator, ORCHESTRATOR_SYSTEM_GERMAN.as_str());
        assert!(orchestrator.contains("Japanese-to-German light-novel translation pipeline"));
        assert!(orchestrator.ends_with(JP_BLOCK));

        let translator = translator_system_for_source(de, jp);
        assert_eq!(translator, TRANSLATOR_SYSTEM_GERMAN.as_str());
        assert!(translator.contains("publication-ready German light-novel prose"));
        assert!(translator.contains("recast Japanese word order into idiomatic German"));
        assert!(translator.contains("short Japanese name surfaces stay short"));
        assert!(translator.contains("(Japanese in `jp_*`, explanation in `notes`/`gloss`)"));
        assert!(translator.contains("source sound-symbolism becomes evocative German action"));
        assert!(
            translator.contains(
                "no stray source punctuation unless visible source text is plot-critical"
            )
        );
        assert!(translator.ends_with(JP_BLOCK));

        let reviewer = reviewer_system_for_source(de, jp);
        assert!(reviewer.contains("Japanese→German light-novel chunks"));
        assert!(reviewer.contains(JP_BLOCK));

        let prepass = prepass_system_for_source(de, jp);
        assert!(prepass.contains("Japanese-to-German light-novel translation pipeline"));
        assert!(prepass.contains("sampled Japanese passages"));
        assert!(prepass.contains("conflicts with Japanese evidence"));
        assert!(prepass.contains("Japanese→German sentence pairs"));
        assert!(prepass.ends_with(JP_BLOCK));
    }

    #[test]
    fn curator_user_msg_orders_variable_sections_digest_last() {
        let msg = build_curator_user_msg("roster-a", "terms-b", "cont-c", "digest-d");
        let mut last = 0usize;
        let mut first = true;
        for marker in [
            "<<ACTIVE_CHARACTERS>>",
            "<<TERM_MAP>>",
            "<<CONTINUITY>>",
            "<<CHAPTER_DIGEST>>",
        ] {
            if let Some(at) = msg.find(marker) {
                assert!(first || last < at, "order broken at {marker}: {msg}");
                last = at;
                first = false;
            } else {
                panic!("missing {marker}: {msg}");
            }
        }
        assert!(msg.contains("digest-d"), "{msg}");
        let bare = build_curator_user_msg("r", "t", "   ", "d");
        assert!(bare.find("<<CONTINUITY>>").is_none(), "{bare}");
        assert!(bare.contains("<<CHAPTER_DIGEST>>"), "{bare}");
    }

    /// U13: generic reviewer/prepass/coherence prompts carry no literary
    /// framing; literary composition is byte-identical to `*_for_source`.
    #[test]
    fn generic_scope_prompts_carry_no_literary_framing() {
        let de = TargetLanguage::German;
        let ja = SourceLanguage::Japanese;
        assert_eq!(
            reviewer_system_for_source_domain(de, ja, DomainProfile::Literary),
            reviewer_system_for_source(de, ja)
        );
        assert_eq!(
            prepass_system_for_source_domain(de, ja, DomainProfile::Literary),
            prepass_system_for_source(de, ja)
        );

        let reviewer = reviewer_system_for_source_domain(de, ja, DomainProfile::Generic);
        assert!(!reviewer.contains("light-novel"), "{reviewer:.160}");
        assert!(
            reviewer.contains("QA Reviewer for Japanese→German chunks"),
            "{reviewer:.160}"
        );

        let prepass = prepass_system_for_source_domain(de, ja, DomainProfile::Generic);
        for banned in ["light-novel", "jp_name", "voice notes"] {
            assert!(
                !prepass.contains(banned),
                "generic prepass prompt leaks {banned}: {prepass:.160}"
            );
        }

        let coherence = coherence_system_for_source_domain(de, ja, DomainProfile::Generic);
        for banned in ["light-novel", "POV/voice", "\"character\""] {
            assert!(
                !coherence.contains(banned),
                "generic coherence prompt leaks {banned}: {coherence:.160}"
            );
        }
    }
}
