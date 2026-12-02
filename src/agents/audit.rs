//! Deterministic translation-quality checks that run between Translator and
//! Reviewer. These are intentionally narrow mechanical gates: the LLM Reviewer
//! still judges meaning, tone, glossary, and pronouns.

use once_cell::sync::Lazy;
use regex::Regex;

use crate::model::{Character, GlossaryTerm, TargetLanguage, TermPolicy};
use crate::workspace::characters::{
    PersonaRegister, expected_register, text_claims_formal, text_claims_informal,
};
use crate::workspace::glossary;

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

/// A blank-line run — two or more newlines with any surrounding spaces/tabs —
/// left behind after excising a copied span. Collapsed to a single blank line so
/// removing a copy from the middle of a chunk doesn't leave a gap.
static BLANK_RUN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[ \t]*\n[ \t\n]*\n[ \t]*").expect("blank-run regex is valid"));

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

    audit_terminology(&mut findings, source, translated, terms);

    findings
}

/// Pronoun checks stay with the Reviewer unless there is a global hard ban.
/// `俺` rendered as `ฉัน` is allowed; only `กู` is prohibited deterministically.
pub fn audit_character_pronoun_rules(
    _source_jp: &str,
    translated: &str,
    _current_pov: Option<&str>,
    characters: &[Character],
) -> Vec<String> {
    german_register_findings(translated, characters)
}

/// Deterministic German register guard: when CHARACTERS.md carries an explicit
/// Sie/Du rule, dialogue spans (`„…"`, `"…"`) must not mix the other register.
/// Word-boundary scan, no regex, early exit — well under 1 ms on chunk sizes.
fn german_register_findings(translated: &str, characters: &[Character]) -> Vec<String> {
    let mut formal = false;
    let mut informal = false;
    for c in characters {
        let mut combined = String::new();
        for part in [
            c.speech_style.as_deref(),
            c.honorific.as_deref(),
            c.notes.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !combined.is_empty() {
                combined.push(' ');
            }
            combined.push_str(part);
        }
        if combined.trim().is_empty() {
            continue;
        }
        // Marker sets live in `workspace::characters` (single source); the
        // blob is still checked per character so mixed-roster semantics below
        // do not change.
        let formal_hit = text_claims_formal(&combined);
        let informal_hit = text_claims_informal(&combined);
        if formal_hit {
            formal = true;
        }
        if informal_hit {
            informal = true;
        }
    }
    if !formal && !informal {
        return Vec::new();
    }
    let dialogue = extract_dialogue_spans(translated);
    let hay = if dialogue.is_empty() {
        return Vec::new();
    } else {
        dialogue.join("\n")
    };
    let has_formal = contains_word_case_sensitive(
        &hay,
        &["Sie", "Ihnen", "Ihrer", "Ihren", "Ihrem", "Ihre", "Ihres", "Ihr"],
    );
    let lower = hay.to_lowercase();
    let has_informal = contains_word_lowercased(
        &lower,
        &[
            "du", "dich", "dir", "dein", "deine", "deinem", "deinen", "deiner", "deines", "deinem",
        ],
    );
    let mut out = Vec::new();
    if formal && !informal && has_informal {
        out.push(
            "register mismatch in dialogue: character rule expects formal Sie, found informal du/dich/dir/dein — switch to Sie/Ihnen/Ihr"
                .to_string(),
        );
    } else if informal && !formal && has_formal {
        out.push(
            "register mismatch in dialogue: character rule expects informal du, found formal Sie/Ihnen/Ihr — switch to du/dich/dir/dein"
                .to_string(),
        );
    } else if formal && informal && (has_formal && has_informal) {
        out.push(
            "register mismatch in dialogue: mixed Sie/du pronouns in one register-guarded span — keep one address form"
                .to_string(),
        );
    }
    out
}

/// Paragraph-scoped audit finding (TEIL 2 contract for the reconciler lane).
/// Findings that refer to a specific paragraph MUST be this type and carry
/// the offending paragraph index in [`SpanViolation::p_idx`]: full path
/// `crate::agents::audit::SpanViolation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanViolation {
    /// 0-based paragraph index (blank-line separated) of the offending
    /// paragraph. Always concrete — findings are only built per paragraph, so
    /// there is no unknown case.
    pub p_idx: usize,
    pub message: String,
}

/// Split into blank-line-separated paragraphs, dropping empty runs.
fn split_paragraphs(text: &str) -> Vec<&str> {
    BLANK_RUN
        .split(text.trim())
        .filter(|p| !p.trim().is_empty())
        .collect()
}

/// Persona-sensitive Sie/Du guard for [`TargetLanguage::German`] (TEIL 2).
/// The expected register comes from the active speaker/addressee pair via
/// [`expected_register`]: the speaker's directed relationship entry first,
/// then the speaker's persona default, then the addressee's persona default.
/// Dialogue spans (`„…"`, `"…"`) of each paragraph are scanned for
/// du/dich/dir/dein vs Sie/Ihnen/Ihr mismatches; narrative prose stays quiet.
/// Non-German targets and rule-less pairs yield no findings. Word-boundary
/// scan, no regex, early exit — well under 1 ms on chunk sizes.
pub fn audit_dialogue_register(
    target_language: TargetLanguage,
    translated: &str,
    speaker: Option<&Character>,
    addressee: Option<&Character>,
) -> Vec<SpanViolation> {
    if target_language != TargetLanguage::German {
        return Vec::new();
    }
    let Some(expected) = expected_register(speaker, addressee) else {
        return Vec::new();
    };
    let (want, have_label, switch_to) = match expected {
        PersonaRegister::Sie => ("formal Sie", "informal du/dich/dir/dein", "Sie/Ihnen/Ihr"),
        PersonaRegister::Du => ("informal du", "formal Sie/Ihnen/Ihr", "du/dich/dir/dein"),
    };
    let mut out = Vec::new();
    for (p_idx, para) in split_paragraphs(translated).iter().enumerate() {
        let spans = extract_dialogue_spans(para);
        if spans.is_empty() {
            continue;
        }
        let hay = spans.join("\n");
        let has_formal = contains_word_case_sensitive(
            &hay,
            &["Sie", "Ihnen", "Ihrer", "Ihren", "Ihrem", "Ihre", "Ihres", "Ihr"],
        );
        let has_informal = contains_word_lowercased(
            &hay.to_lowercase(),
            &[
                "du", "dich", "dir", "dein", "deine", "deinem", "deinen", "deiner", "deines",
                "deinem",
            ],
        );
        let mismatch = match expected {
            PersonaRegister::Sie => has_informal,
            PersonaRegister::Du => has_formal,
        };
        if mismatch {
            out.push(SpanViolation {
                p_idx,
                message: format!(
                    "register mismatch in dialogue paragraph {p_idx}: speaker rule expects {want} ({} register), found {have_label} — switch to {switch_to}",
                    expected.as_str()
                ),
            });
        }
    }
    out
}
fn extract_dialogue_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut cur = String::new();
    let mut open: Option<char> = None;
    for ch in text.chars() {
        if open.is_none() {
            if ch == '„' || ch == '"' || ch == '“' {
                open = Some(ch);
                cur.clear();
            }
            continue;
        }
        if ch == '“' || ch == '"' || ch == '”' {
            if !cur.trim().is_empty() {
                spans.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            open = None;
            continue;
        }
        cur.push(ch);
    }
    spans
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn contains_word_case_sensitive(hay: &str, words: &[&str]) -> bool {
    for w in words {
        let mut start = 0;
        while let Some(pos) = hay[start..].find(w) {
            let s = start + pos;
            let e = s + w.len();
            let before = hay[..s].chars().next_back().map(is_word_char).unwrap_or(false);
            let after = hay[e..].chars().next().map(is_word_char).unwrap_or(false);
            if !before && !after {
                return true;
            }
            start = e;
        }
    }
    false
}

fn contains_word_lowercased(hay_lower: &str, words: &[&str]) -> bool {
    contains_word_case_sensitive(hay_lower, words)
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

fn japanese_punctuation_residue(text: &str) -> Option<String> {
    let mut found = Vec::new();
    for ch in text.chars().filter(|ch| is_japanese_residue_punct(*ch)) {
        if !found.contains(&ch) {
            found.push(ch);
        }
        if found.len() >= 8 {
            break;
        }
    }
    (!found.is_empty()).then(|| found.into_iter().collect())
}

fn hard_japanese_punctuation_residue(text: &str) -> Option<String> {
    let mut found = Vec::new();
    for ch in text
        .chars()
        .filter(|ch| matches!(ch, '。' | '、' | '「' | '」' | '『' | '』' | '（' | '）'))
    {
        if !found.contains(&ch) {
            found.push(ch);
        }
        if found.len() >= 8 {
            break;
        }
    }
    (!found.is_empty()).then(|| found.into_iter().collect())
}

pub fn normalize_japanese_punctuation_residue(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '。' => '.',
            '、' => ',',
            '？' => '?',
            '！' => '!',
            '（' => '(',
            '）' => ')',
            '「' | '」' => '"',
            '『' | '』' => '\'',
            _ => ch,
        })
        .collect()
}

fn is_japanese_residue_punct(ch: char) -> bool {
    matches!(
        ch,
        '。' | '、' | '？' | '！' | '「' | '」' | '『' | '』' | '（' | '）'
    )
}

/// German function words and markers. A chunk with none of these and almost
/// no non-ASCII letters is suspiciously English — see
/// [`untranslated_english_chunk`].
const GERMAN_STOPWORDS: &[&str] = &[
    "der", "die", "das", "und", "ist", "sind", "war", "waren", "nicht", "ein", "eine", "einem",
    "einen", "einer", "eines", "den", "dem", "des", "mit", "von", "zu", "zum", "zur", "vom", "im",
    "am", "beim", "sich", "dass", "als", "auch", "nur", "schon", "sehr", "doch", "aber", "oder",
    "wenn", "dann", "durch", "für", "auf", "aus", "bei", "nach", "über", "unter", "man", "wir",
    "er", "es", "ich",
];

/// Advisory-only: flag a German-target chunk that reads as untranslated
/// English. Conservative by design — needs a dozen words, no substantial
/// Japanese (that is the hard CJK finding's job), no umlaut/ß, no German
/// function word, and an ASCII-word ratio of ~85% — so names, Protected
/// terms, and short dialogue never trip it.
fn untranslated_english_chunk(text: &str) -> Option<String> {
    if japanese_char_count(text) >= 24 {
        return None;
    }
    let mut words = 0usize;
    let mut ascii_words = 0usize;
    let mut german_hits = 0usize;
    for raw in text.split_whitespace() {
        let core: String = raw.chars().filter(|c| c.is_alphabetic()).collect();
        if core.chars().count() < 2 {
            continue;
        }
        words += 1;
        if core.chars().all(|c| c.is_ascii_alphabetic()) {
            ascii_words += 1;
        }
        let lower = core.to_lowercase();
        if lower.chars().any(|c| matches!(c, 'ä' | 'ö' | 'ü' | 'ß'))
            || GERMAN_STOPWORDS.contains(&lower.as_str())
        {
            german_hits += 1;
        }
    }
    if words >= 12 && german_hits == 0 && ascii_words * 20 >= words * 17 {
        return Some("translated_text reads as almost entirely English with no German markers (no ä/ö/ü/ß, no German function words); verify the chunk was actually translated into German — proper nouns and Protected:yes terms may legitimately stay foreign, but running prose must be German".to_string());
    }
    None
}

fn audit_character_names(
    findings: &mut Vec<String>,
    source: &str,
    translated: &str,
    characters: &[Character],
) {
    let mut reported: Vec<(String, String)> = Vec::new();
    for c in characters {
        let canonical = c.translated_name.trim();
        audit_character_surface(
            findings,
            &mut reported,
            source,
            translated,
            c.jp_name.trim(),
            canonical,
        );
        for alt in &c.also_called {
            let expected = if alt.translated_name.trim().is_empty() {
                canonical
            } else {
                alt.translated_name.trim()
            };
            audit_character_surface(
                findings,
                &mut reported,
                source,
                translated,
                alt.jp.trim(),
                expected,
            );
        }
    }
}

fn audit_character_surface(
    findings: &mut Vec<String>,
    reported: &mut Vec<(String, String)>,
    source: &str,
    translated: &str,
    surface: &str,
    expected: &str,
) {
    if surface.is_empty()
        || expected.is_empty()
        || !contains_japanese_text(surface)
        || !source.contains(surface)
        || translated.contains(expected)
    {
        return;
    }
    let key = (surface.to_string(), expected.to_string());
    if reported.contains(&key) {
        return;
    }
    reported.push(key);
    findings.push(format!(
        "character/name surface `{surface}` appears in SOURCE_JP but translated_text does not contain required rendering `{expected}` from CHARACTERS.md"
    ));
}

/// Distinct numeric tokens written with ASCII or fullwidth digits, normalized to
/// ASCII so `２０２４` and `2024` compare equal.
fn digit_runs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, out: &mut Vec<String>| {
        if !current.is_empty() {
            if !out.contains(current) {
                out.push(current.clone());
            }
            current.clear();
        }
    };
    for ch in text.chars() {
        let ascii = match ch {
            '0'..='9' => Some(ch),
            '０'..='９' => char::from_u32(ch as u32 - '０' as u32 + '0' as u32),
            _ => None,
        };
        match ascii {
            Some(d) => current.push(d),
            None => flush(&mut current, &mut out),
        }
    }
    flush(&mut current, &mut out);
    out
}

fn audit_terminology(
    findings: &mut Vec<String>,
    source: &str,
    translated: &str,
    terms: &[GlossaryTerm],
) {
    for term in terms {
        let jp = term.jp_term.trim();
        if jp.is_empty() || !source.contains(jp) {
            continue;
        }

        match glossary::effective_policy(term) {
            TermPolicy::HardLocked => {
                let expected = expected_hard_locked_rendering(term);
                if !expected.is_empty() && !translated.contains(expected) {
                    findings.push(format!(
                        "hard-locked glossary term `{jp}` must use exact rendering `{expected}` in translated_text"
                    ));
                }
            }
            TermPolicy::Forbidden => {}
            TermPolicy::Preferred | TermPolicy::ContextDependent => {}
        }

        for forbidden in glossary::forbidden_renderings(term) {
            if !forbidden.is_empty() && translated.contains(&forbidden) {
                findings.push(format!(
                    "forbidden glossary rendering `{forbidden}` was used for `{jp}`; choose an allowed/contextual rendering instead"
                ));
            }
        }
    }
}

fn expected_hard_locked_rendering(term: &GlossaryTerm) -> &str {
    let translated = term.translated_term.trim();
    if !translated.is_empty() {
        translated
    } else if matches!(term.do_not_translate, Some(true)) {
        term.jp_term.trim()
    } else {
        ""
    }
}

fn japanese_parenthetical_gloss(translated: &str) -> Option<String> {
    let mut iter = translated.char_indices().peekable();
    while let Some((open_idx, open)) = iter.next() {
        if !matches!(open, '(' | '（') {
            continue;
        }
        let close = if open == '(' { ')' } else { '）' };
        let content_start = open_idx + open.len_utf8();
        let mut content_end = None;
        while let Some(&(idx, ch)) = iter.peek() {
            iter.next();
            if ch == close {
                content_end = Some(idx);
                break;
            }
            if ch == '\n' || idx.saturating_sub(content_start) > 96 {
                break;
            }
        }
        let Some(end) = content_end else {
            continue;
        };
        let content = translated[content_start..end].trim();
        if is_japanese_only_parenthetical(content) {
            return Some(format!("{open}{content}{close}"));
        }
    }
    None
}

fn is_japanese_only_parenthetical(content: &str) -> bool {
    let mut has_japanese = false;
    let mut count = 0usize;
    for ch in content.chars() {
        if ch.is_whitespace() {
            continue;
        }
        count += 1;
        if is_japanese_text_char(ch) {
            has_japanese = true;
            continue;
        }
        if is_japanese_parenthetical_punct(ch) || ch.is_ascii_digit() || matches!(ch, '０'..='９')
        {
            continue;
        }
        return false;
    }
    has_japanese && count <= 40
}

fn contains_japanese_text(text: &str) -> bool {
    text.chars().any(is_japanese_text_char)
}

fn is_japanese_text_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x309F // Hiragana
            | 0x30A0..=0x30FF // Katakana
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
    )
}

fn is_japanese_parenthetical_punct(ch: char) -> bool {
    matches!(
        ch,
        '々' | '〆'
            | 'ヶ'
            | 'ー'
            | '・'
            | '＝'
            | '、'
            | '。'
            | '「'
            | '」'
            | '『'
            | '』'
            | '〜'
            | '～'
            | '-'
            | '/'
    )
}

/// The audit checks whose verdict is a judgement about meaning rather than a
/// mechanical property of the text. Each is found by an over-inclusive scan in
/// code and then decided — by System One when it is on (`agents::audit_judge`),
/// otherwise by the hand-tuned predicate that has always decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticCheck {
    /// A parenthetical repeating a name/term in another script or spelling
    /// rather than adding meaning.
    Gloss,
    /// The translation restating the continuity tail instead of translating new
    /// source. Unlike the others this spans the whole chunk, so its candidate
    /// carries no span.
    ContinuityEcho,
}

/// Most candidates are decided the same way every time; a chunk carrying more
/// than this is pathological, and the cap bounds the request either way.
const MAX_SEMANTIC_CANDIDATES: usize = 12;
/// Characters of surrounding text handed to the judge with each candidate. The
/// frame is what decides `กู`, so a bare span would not be answerable.
const CANDIDATE_CONTEXT_CHARS: usize = 60;

/// One span the scan found, with everything needed to decide it either way.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticCandidate {
    pub check: SemanticCheck,
    /// Target-language label, for the findings that name it.
    target_label: &'static str,
    /// The exact text found, quoted back in the finding.
    pub span: String,
    /// Surrounding text; for `SelfPronoun` and `CasualParticle` the frame *is*
    /// the evidence.
    pub context: String,
    /// What the hand-tuned predicate says. Used verbatim whenever the judgement
    /// is off, unavailable, or too close to call.
    pub heuristic: bool,
}

/// A decided semantic check, ready for the pipeline to file.
#[derive(Debug, Clone, PartialEq)]
pub struct SemanticFinding {
    /// Advisory findings go to the Reviewer as context; the rest force a retry.
    pub advisory: bool,
    pub message: String,
}

impl SemanticCheck {
    fn advisory(self) -> bool {
        false
    }
}

impl SemanticCandidate {
    fn finding(&self) -> SemanticFinding {
        let span = &self.span;
        SemanticFinding {
            advisory: self.check.advisory(),
            message: match self.check {
                SemanticCheck::Gloss => format!(
                    "remove reading/original gloss `{span}` from translated_text; choose the natural {} wording only unless the original sound/spelling is plot-critical",
                    self.target_label
                ),
                SemanticCheck::ContinuityEcho => format!(
                    "translated_text appears to restate prior continuity context; remove \
                     already-translated {} and translate only the current SOURCE_JP chunk",
                    self.target_label
                ),
            },
        }
    }
}

/// Every span a semantic check could plausibly apply to, deliberately
/// over-found: the judgement can reject a candidate, but it can never see one
/// the scan omitted. The narrow predicates that used to *be* the checks survive
/// as each candidate's `heuristic` fallback.
pub fn semantic_candidates(
    target_language: TargetLanguage,
    translated: &str,
    previous: &[String],
) -> Vec<SemanticCandidate> {
    let mut out = Vec::new();
    let text = translated.trim();
    if text.is_empty() {
        return out;
    }
    // The continuity echo is language-agnostic, and a Japanese-script gloss in
    // the output is leftover source in every target language.
    if !previous.is_empty() {
        out.push(SemanticCandidate {
            check: SemanticCheck::ContinuityEcho,
            target_label: target_language.label(),
            span: String::new(),
            context: excerpt(&previous.join("\n"), CONTINUITY_CONTEXT_CHARS),
            heuristic: copied_continuity(target_language, previous, text),
        });
    }
    collect_gloss_candidates(target_language, text, &mut out);
    out.truncate(MAX_SEMANTIC_CANDIDATES);
    out
}

/// Characters of the continuity tail handed to the judge. Long enough to cover
/// the tail the translator was actually shown.
const CONTINUITY_CONTEXT_CHARS: usize = 1_200;

fn excerpt(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        t.chars().take(max).collect::<String>() + "…"
    }
}

/// Turn decided candidates into findings, at most one per check — the same
/// volume the single-shot predicates produced.
pub fn semantic_findings(
    candidates: &[SemanticCandidate],
    confirmed: impl Fn(usize, &SemanticCandidate) -> bool,
) -> Vec<SemanticFinding> {
    let mut seen: Vec<SemanticCheck> = Vec::new();
    let mut out = Vec::new();
    for (_, c) in candidates
        .iter()
        .enumerate()
        .filter(|(i, c)| confirmed(*i, c))
    {
        if seen.contains(&c.check) {
            continue;
        }
        seen.push(c.check);
        out.push(c.finding());
    }
    out
}

fn context_around(text: &str, start: usize, end: usize) -> String {
    let lead = floor_char_boundary_back(text, start, CANDIDATE_CONTEXT_CHARS);
    let trail = ceil_char_boundary_fwd(text, end, CANDIDATE_CONTEXT_CHARS);
    text[lead..trail].trim().to_string()
}

fn floor_char_boundary_back(text: &str, from: usize, chars: usize) -> usize {
    text[..from]
        .char_indices()
        .rev()
        .take(chars)
        .last()
        .map(|(i, _)| i)
        .unwrap_or(from)
}

fn ceil_char_boundary_fwd(text: &str, from: usize, chars: usize) -> usize {
    text[from..]
        .char_indices()
        .take(chars + 1)
        .last()
        .map(|(i, _)| from + i)
        .unwrap_or(text.len())
}

/// Every Japanese-script parenthetical short enough to be a gloss left over from
/// the source. Target-agnostic: leftover source script is corruption in every
/// target language. The shape check that used to gate this becomes the
/// `heuristic` verdict only.
fn collect_gloss_candidates(
    target_language: TargetLanguage,
    translated: &str,
    out: &mut Vec<SemanticCandidate>,
) {
    let mut iter = translated.char_indices().peekable();
    while let Some((open_idx, open)) = iter.next() {
        if !matches!(open, '(' | '（') {
            continue;
        }
        let close = if open == '(' { ')' } else { '）' };
        let content_start = open_idx + open.len_utf8();
        let mut content_end = None;
        while let Some(&(idx, ch)) = iter.peek() {
            iter.next();
            if ch == close {
                content_end = Some(idx);
                break;
            }
            if ch == '\n' || idx.saturating_sub(content_start) > 96 {
                break;
            }
        }
        let Some(end) = content_end else {
            continue;
        };
        let content = translated[content_start..end].trim();
        if !is_japanese_only_parenthetical(content) {
            continue;
        }
        out.push(SemanticCandidate {
            check: SemanticCheck::Gloss,
            target_label: target_language.label(),
            span: format!("{open}{content}{close}"),
            context: context_around(translated, open_idx, end + close.len_utf8()),
            heuristic: true,
        });
    }
}

pub fn strip_copied_continuity_for_language(
    target_language: TargetLanguage,
    previous: &[String],
    translated: &str,
) -> String {
    if previous.is_empty() {
        return translated.to_string();
    }

    // The continuity lines the audit recognizes as a "substantial copy" if
    // echoed back, as char vectors for exact matching.
    let mut continuity: Vec<Vec<char>> = previous
        .iter()
        .filter(|line| target_script_char_count(target_language, line) >= 24)
        .map(|line| {
            normalize_for_duplicate_check(line)
                .chars()
                .collect::<Vec<char>>()
        })
        .filter(|norm| norm.len() >= 32)
        .collect();
    if continuity.is_empty() {
        return translated.to_string();
    }
    // Longest first, so a copied run is consumed maximally per match.
    continuity.sort_by_key(|c| std::cmp::Reverse(c.len()));

    // Non-whitespace chars of the output tagged with their byte span, so a
    // normalized match maps cleanly back to a byte range in the original.
    let norm: Vec<(usize, usize, char)> = translated
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace())
        .map(|(i, c)| (i, i + c.len_utf8(), c))
        .collect();

    // Greedily find every non-overlapping continuity copy, recording the original
    // byte range each one spans (its internal whitespace included).
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    while pos < norm.len() {
        let remaining = norm.len() - pos;
        let matched = continuity.iter().find(|c| {
            c.len() <= remaining && c.iter().enumerate().all(|(k, ch)| norm[pos + k].2 == *ch)
        });
        match matched {
            Some(c) => {
                cuts.push((norm[pos].0, norm[pos + c.len() - 1].1));
                pos += c.len();
            }
            None => pos += 1,
        }
    }
    if cuts.is_empty() {
        return translated.to_string();
    }

    // Rebuild the output minus the copied spans.
    let mut kept = String::with_capacity(translated.len());
    let mut last = 0usize;
    for (start, end) in cuts {
        kept.push_str(&translated[last..start]);
        last = end;
    }
    kept.push_str(&translated[last..]);

    // Excising a span can leave a blank-line run (or stray spaces) where the copy
    // used to be; collapse them so the committed chunk reads cleanly.
    let cleaned = BLANK_RUN.replace_all(&kept, "\n\n");
    let cleaned = cleaned.trim();

    // The whole output was the copy: leave the original for the audit/Reviewer to
    // flag rather than committing an empty chunk.
    if cleaned.is_empty() {
        translated.to_string()
    } else {
        cleaned.to_string()
    }
}

fn copied_continuity(
    target_language: TargetLanguage,
    previous: &[String],
    translated: &str,
) -> bool {
    let translated_norm = normalize_for_duplicate_check(translated);
    if translated_norm.is_empty() {
        return false;
    }

    previous.iter().any(|line| {
        let line_norm = normalize_for_duplicate_check(line);
        let target_chars = target_script_char_count(target_language, line);
        // Short dialogue beats repeat naturally, so only flag substantial exact
        // copies of the injected continuity tail.
        target_chars >= 24
            && line_norm.chars().count() >= 32
            && translated_norm.contains(&line_norm)
    })
}

fn normalize_for_duplicate_check(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
}

fn compare_count(
    findings: &mut Vec<String>,
    label: &str,
    source_count: usize,
    translated_count: usize,
    instruction: &str,
) {
    if source_count != translated_count {
        findings.push(format!(
            "{label} count changed: source has {source_count}, translation has {translated_count}; {instruction}"
        ));
    }
}

fn count_scene_dividers(text: &str) -> usize {
    text.lines().filter(|line| line.trim() == "---").count()
}

fn thai_char_count(text: &str) -> usize {
    text.chars()
        .filter(|ch| matches!(*ch as u32, 0x0E00..=0x0E7F))
        .count()
}

fn target_script_char_count(target_language: TargetLanguage, text: &str) -> usize {
    match target_language {
        TargetLanguage::Thai => thai_char_count(text),
        TargetLanguage::English => text.chars().filter(char::is_ascii_alphabetic).count(),
        TargetLanguage::German => text
            .chars()
            .filter(|ch| ch.is_alphabetic() && !is_cjk_ideograph(*ch))
            .count(),
    }
}

/// Non-CJK scripts that never legitimately appear in Thai prose translated from
/// Japanese: Hangul, Cyrillic, and Vietnamese-marked Latin. If the Japanese
/// source genuinely contained any of these, the characters would be present in
/// the source itself (caught by the absent-from-source filter), so seeing one in
/// the output that is *not* in the source is a decoding artifact with near
/// certainty — safe to gate on. CJK is deliberately excluded here: kanji is
/// Japanese, so a stray ideograph might be a retained name (handled as an
/// advisory instead).
///
/// Vietnamese is restricted to its high-signal markers — the precomposed vowels
/// in Latin Extended Additional and the đ/ơ/ư letters — and deliberately omits
/// the Latin-1 accents (à é ê ô …) shared with romanized names and European
/// loanwords, which would false-positive.
fn is_non_cjk_alien(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0400..=0x052F          // Cyrillic + Cyrillic Supplement
            | 0x0110..=0x0111    // Đ đ (Vietnamese)
            | 0x01A0..=0x01B0    // Ơ ơ Ư ư (Vietnamese)
            | 0x1100..=0x11FF    // Hangul Jamo
            | 0x1EA0..=0x1EFF    // Latin Extended Additional (Vietnamese vowels)
            | 0x3130..=0x318F    // Hangul Compatibility Jamo
            | 0xA960..=0xA97F    // Hangul Jamo Extended-A
            | 0xAC00..=0xD7A3    // Hangul Syllables
            | 0xD7B0..=0xD7FF    // Hangul Jamo Extended-B
    )
}

fn is_cjk_ideograph(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF          // CJK Extension A
            | 0x4E00..=0x9FFF    // CJK Unified Ideographs
            | 0xF900..=0xFAFF    // CJK Compatibility Ideographs
    )
}

/// First mojibake run (`Ã`/`Â` from UTF-8 decoded as Latin-1) with context.
/// Clean German never contains these letters, so any hit is corruption.
fn mojibake_sample(text: &str) -> Option<String> {
    let idx = text.find(['Ã', 'Â'])?;
    let start = floor_char_boundary_back(text, idx, 24);
    let end = ceil_char_boundary_fwd(text, idx, 24);
    Some(text[start..end].trim().to_string())
}

/// Collect distinct glyphs matching `pred` that appear in the Thai output but are
/// absent from the source. The absent-from-source filter is what keeps this from
/// flagging deliberately-retained Japanese — a name kept verbatim from the source
/// appears in the source, so it passes; a hallucinated token never does. Returns
/// a short, quoted sample of the offending glyphs, or `None` if there are none.
fn glyphs_absent_from_source(
    source: &str,
    translated: &str,
    pred: fn(char) -> bool,
) -> Option<String> {
    use std::collections::HashSet;
    let source_chars: HashSet<char> = source.chars().collect();
    let mut seen: HashSet<char> = HashSet::new();
    let mut sample: Vec<char> = Vec::new();
    for ch in translated.chars() {
        if pred(ch) && !source_chars.contains(&ch) && seen.insert(ch) {
            sample.push(ch);
        }
    }
    if sample.is_empty() {
        return None;
    }
    let shown: String = sample
        .iter()
        .take(8)
        .map(|c| format!("`{c}`"))
        .collect::<Vec<_>>()
        .join(" ");
    let suffix = if sample.len() > 8 { ", …" } else { "" };
    Some(format!("{shown}{suffix}"))
}

fn japanese_char_count(text: &str) -> usize {
    text.chars()
        .filter(|ch| {
            matches!(
                *ch as u32,
                0x3040..=0x309F // Hiragana
                    | 0x30A0..=0x30FF // Katakana
                    | 0x3400..=0x4DBF // CJK Extension A
                    | 0x4E00..=0x9FFF // CJK Unified Ideographs
                    | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            )
        })
        .count()
}

#[cfg(test)]
mod tests;
