//! Deterministic translation-quality checks that run between Translator and
//! Reviewer. These are intentionally narrow mechanical gates: the LLM Reviewer
//! still judges meaning, tone, glossary, and pronouns.

use once_cell::sync::Lazy;
use regex::Regex;

use crate::model::{Character, GlossaryTerm, TargetLanguage};

mod normalize;
mod rules;
mod span;

use self::rules::{
    audit_character_names, audit_terminology, digit_runs, hard_japanese_punctuation_residue,
    japanese_parenthetical_gloss, japanese_punctuation_residue, untranslated_english_chunk,
};
use self::span::{
    compare_count, count_scene_dividers, glyphs_absent_from_source, is_cjk_ideograph,
    is_non_cjk_alien, japanese_char_count, mojibake_sample, target_script_char_count,
};

pub use self::normalize::normalize_inner;
pub use self::rules::{
    SemanticCandidate, SemanticCheck, SemanticFinding, audit_character_pronoun_rules,
    hard_character_name_findings, normalize_japanese_punctuation_residue, preferred_term_findings,
    semantic_candidates, semantic_findings,
};
pub use self::span::{
    SpanViolation, audit_dialogue_register, strip_copied_continuity_for_language,
};

static HTML_TAG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?ix)
        </?
        (?: a|abbr|b|big|blockquote|br|center|code|del|div|em|font
          | h[1-6]|hr|i|img|image|ins|kbd|li|mark|ol|p|pre|q|rp|rt|ruby
          | s|samp|small|span|strike|strong|sub|sup|svg
          | table|tbody|td|tfoot|translated|thead|tr|tt|u|ul|var|wbr )
        \b
        (?:\s+[^<>\n]{0,160})?
        \s*/?>",
    )
    .expect("html-tag regex is valid")
});

static MARKDOWN_IMAGE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"!\[[^\]\n]*\]\([^\)\n]+\)").expect("image regex is valid"));

static TRANSLATION_LABEL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^\s*(?:translation|translated text|translated translation|übersetzung)\s*[:：\-]",
    )
    .expect("translation-label regex is valid")
});

/// Everything the audit can settle from the text itself — counts, markers,
/// scripts, glossary locks. The judgement-shaped checks are excluded so a caller
/// with System One available can decide those instead; see [`semantic_findings`].
/// The continuity tail is not needed here: the echo check is one of them.
pub fn audit_translation_mechanical(
    target_language: TargetLanguage,
    source_jp: &str,
    translated_text: &str,
    terms: &[GlossaryTerm],
) -> Vec<String> {
    let source = source_jp.trim();
    let translated = translated_text.trim();
    let mut findings = Vec::new();

    if translated.is_empty() {
        findings.push(
            "translated_text is empty; translate the source chunk instead of returning blank output"
                .to_string(),
        );
        return findings;
    }

    if translated.contains("&nbsp;") {
        findings.push("remove `&nbsp;` tokens from translated_text".to_string());
    }

    if let Some(tag) = HTML_TAG.find(translated) {
        findings.push(format!(
            "remove HTML tag `{}` from translated_text; keep Markdown only",
            tag.as_str()
        ));
    }

    if translated.contains("<<SOURCE_JP>>")
        || translated.contains("<<END_SOURCE_JP>>")
        || translated.contains("<<TRANSLATION_TARGET>>")
        || translated.contains("<<TRANSLATION_TH>>")
        || translated.contains("<<TRANSLATION_EN>>")
        || translated.contains("<<TRANSLATION_DE>>")
        || translated.contains("<<REFERENCE")
        || translated.contains("<<CONTINUITY")
        || translated.contains("<<REVIEWER_FEEDBACK")
    {
        findings.push("remove prompt delimiter text from translated_text".to_string());
    }

    if TRANSLATION_LABEL.is_match(translated) {
        findings.push(format!(
            "remove translation labels or assistant prefaces; translated_text must contain only the final {} Markdown",
            target_language.label()
        ));
    }

    if let Some(gloss) = japanese_parenthetical_gloss(translated) {
        findings.push(format!(
            "remove Japanese parenthetical gloss `{gloss}` from translated_text; render ordinary names/terms in {} only, and mention source Japanese only when it is plot-critical",
            target_language.label()
        ));
    }

    if let Some(residue) = hard_japanese_punctuation_residue(translated) {
        findings.push(format!(
            "replace Japanese punctuation/brackets `{residue}` in translated_text with natural {} punctuation, unless the source explicitly requires visible Japanese story text",
            target_language.label()
        ));
    }

    compare_count(
        &mut findings,
        "scene divider `---`",
        count_scene_dividers(source),
        count_scene_dividers(translated),
        "keep every source scene divider as its own `---` line",
    );

    compare_count(
        &mut findings,
        "Markdown image tag",
        MARKDOWN_IMAGE.find_iter(source).count(),
        MARKDOWN_IMAGE.find_iter(translated).count(),
        "preserve illustration links exactly once and in order",
    );

    compare_count(
        &mut findings,
        "bold marker `**`",
        source.matches("**").count(),
        translated.matches("**").count(),
        "preserve bold Markdown markers around the corresponding translated text",
    );

    compare_count(
        &mut findings,
        "fenced-code marker ```",
        source.matches("```").count(),
        translated.matches("```").count(),
        "preserve fenced code blocks without adding or dropping fences",
    );

    let source_jp_chars = japanese_char_count(source);
    let target_chars = target_script_char_count(target_language, translated);
    if source_jp_chars > 0 && target_chars == 0 {
        findings.push(match target_language {
            TargetLanguage::Thai => {
                "translated_text contains no Thai characters; translate the Japanese prose into Thai"
                    .to_string()
            }
            TargetLanguage::English => {
                "translated_text contains no English text; translate the Japanese prose into English"
                    .to_string()
            }
            TargetLanguage::German => {
                "translated_text contains no German text; translate the Japanese prose into German"
                    .to_string()
            }
            _ => format!(
                "translated_text contains no {} text; translate the Japanese prose into {}",
                target_language.label(),
                target_language.label()
            ),
        });
    }

    let translated_jp_chars = japanese_char_count(translated);
    let translated_chars = translated.chars().filter(|ch| !ch.is_whitespace()).count();
    // Residual JP above ~1/6 of output usually means a half-translated chunk.
    // The floor avoids tripping on one retained name or term.
    if translated_jp_chars >= 24 && translated_jp_chars * 6 >= translated_chars {
        findings.push(
            "translated_text still contains substantial untranslated Japanese; translate remaining Japanese prose while preserving locked names/terms"
                .to_string(),
        );
    }

    // German has no Thai-script rules; its characteristic corruption is UTF-8
    // read as Latin-1 (ä → Ã¤), which never occurs in clean German text.
    if target_language == TargetLanguage::German {
        if let Some(sample) = mojibake_sample(translated) {
            findings.push(format!(
                "translated_text contains mojibake `{sample}` (UTF-8 decoded as Latin-1); re-emit the chunk as clean UTF-8 German with ä/ö/ü/ß"
            ));
        }
        if let Some(garbage) = glyphs_absent_from_source(source, translated, is_non_cjk_alien) {
            findings.push(format!(
                "translated_text contains corrupted non-German glyphs ({garbage}) that are not in the source; these are decoding artifacts — re-translate the chunk into clean German without them"
            ));
        }
    }

    audit_terminology(target_language, &mut findings, source, translated, terms);

    findings
}

/// The advisory tier minus its judgement-shaped checks; see
/// [`audit_translation_mechanical`].
pub fn advisory_findings_mechanical(
    target_language: TargetLanguage,
    source_jp: &str,
    translated_text: &str,
) -> Vec<String> {
    let source = source_jp.trim();
    let translated = translated_text.trim();
    let mut findings = Vec::new();
    if translated.is_empty() {
        return findings;
    }

    if let Some(residue) = japanese_punctuation_residue(translated) {
        findings.push(format!(
            "translated_text contains Japanese punctuation/brackets `{residue}`; verify it is intentional story text, otherwise replace it with natural {} punctuation or remove the leftover source markers",
            target_language.label()
        ));
    }

    // Multi-digit source numbers should survive; single digits are often spelled out.
    let translated_numbers = digit_runs(translated);
    let mut reported: Vec<String> = Vec::new();
    for num in digit_runs(source) {
        if num.chars().count() < 2 {
            continue;
        }
        if !translated_numbers.contains(&num) && !reported.contains(&num) {
            findings.push(format!(
                "source number `{num}` does not appear in the translation; confirm it was not dropped or altered (it may be spelled out in {})",
                target_language.label()
            ));
            reported.push(num);
        }
    }

    let jp = japanese_char_count(source);
    let target_chars = target_script_char_count(target_language, translated);
    let looks_too_short = match target_language {
        TargetLanguage::Thai => target_chars * 4 < jp * 3,
        TargetLanguage::English => target_chars * 2 < jp,
        // German runs 15–30% longer than English for the same content, so the
        // short-flag threshold is looser than the English one.
        TargetLanguage::German => target_chars * 5 < jp * 2,
        _ => target_chars * 2 < jp,
    };
    if jp >= 80 && looks_too_short {
        findings.push(format!(
            "translation looks much shorter than the source ({target_chars} {} letters vs {jp} Japanese chars); verify no sentences or details were omitted",
            target_language.label()
        ));
    }

    // Advisory only: the Reviewer decides whether stray Han is a name or corruption.
    if let Some(glyphs) = glyphs_absent_from_source(source, translated, is_cjk_ideograph) {
        findings.push(format!(
            "translated_text contains Han/CJK characters ({glyphs}) not present in this source chunk; if they are a deliberately retained name/term keep them, otherwise they are stray corruption — verify against the source and re-render in {}",
            target_language.label()
        ));
    }

    // German-only: a chunk that is nearly all ASCII-English with no German
    // markers was likely never translated. Advisory, not hard: proper nouns
    // and Protected:yes terms legitimately stay foreign.
    if target_language == TargetLanguage::German
        && let Some(note) = untranslated_english_chunk(translated)
    {
        findings.push(note);
    }

    findings
}

/// As above, but starting from a caller-supplied advisory base — the hook the
/// pipeline uses to substitute judged semantic findings for heuristic ones.
pub fn advisory_findings_with_references_mechanical(
    _target_language: TargetLanguage,
    source_jp: &str,
    translated: &str,
    characters: &[Character],
    mut findings: Vec<String>,
) -> Vec<String> {
    if translated.trim().is_empty() {
        return findings;
    }
    audit_character_names(
        &mut findings,
        source_jp.trim(),
        translated.trim(),
        characters,
    );
    findings
}

#[cfg(test)]
mod tests;
