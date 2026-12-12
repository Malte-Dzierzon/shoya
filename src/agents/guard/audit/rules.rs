//! Terminologie-/Register-/Glyphen-Regeln des Audit-Gates (aus `audit.rs` ausgelagert; Verhalten unveraendert).

use super::span::{
    contains_word_case_sensitive, contains_word_lowercased, context_around, copied_continuity,
    extract_dialogue_spans, japanese_char_count,
};

use crate::model::{Character, GlossaryTerm, TargetLanguage, TermPolicy};
use crate::ui::text::excerpt;
use crate::workspace::characters::{text_claims_formal, text_claims_informal};
use crate::workspace::glossary;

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
pub(super) fn german_register_findings(translated: &str, characters: &[Character]) -> Vec<String> {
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
    if dialogue.is_empty() {
        return Vec::new();
    }
    // Scan spans in place: no joined `String`, and lowering runs per span with
    // early exit. Equivalent to scanning `join("\n")` — `\n` is a word boundary
    // exactly like a span edge, and no pronoun contains `\n`.
    let has_formal = dialogue.iter().any(|span| {
        contains_word_case_sensitive(
            span,
            &[
                "Sie", "Ihnen", "Ihrer", "Ihren", "Ihrem", "Ihre", "Ihres", "Ihr",
            ],
        )
    });
    let has_informal = dialogue.iter().any(|span| {
        contains_word_lowercased(
            &span.to_lowercase(),
            &[
                "du", "dich", "dir", "dein", "deine", "deinem", "deinen", "deiner", "deines",
                "deinem",
            ],
        )
    });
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

pub(super) fn japanese_punctuation_residue(text: &str) -> Option<String> {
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

pub(super) fn hard_japanese_punctuation_residue(text: &str) -> Option<String> {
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
    super::normalize::normalize_inner(text, true, false)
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
pub(super) fn untranslated_english_chunk(text: &str) -> Option<String> {
    if japanese_char_count(text) >= 24 {
        return None;
    }
    let mut words = 0usize;
    let mut ascii_words = 0usize;
    let mut german_hits = 0usize;
    // Reused buffer: one alphabetic-filter + lowercase pass per word instead of
    // `collect` + `count` + `all` + `to_lowercase` + `any`. Per-char lowering
    // equals `str::to_lowercase` here except Greek final sigma (σ/ς), which
    // affects neither the umlaut check nor ASCII stopword equality.
    let mut lower = String::new();
    for raw in text.split_whitespace() {
        lower.clear();
        let mut len = 0usize;
        let mut all_ascii = true;
        for c in raw.chars() {
            if !c.is_alphabetic() {
                continue;
            }
            len += 1;
            if !c.is_ascii_alphabetic() {
                all_ascii = false;
            }
            lower.extend(c.to_lowercase());
        }
        if len < 2 {
            continue;
        }
        words += 1;
        if all_ascii {
            ascii_words += 1;
        }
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

pub(super) fn audit_character_names(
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
pub(super) fn digit_runs(text: &str) -> Vec<String> {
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

pub(super) fn audit_terminology(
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

pub(super) fn japanese_parenthetical_gloss(translated: &str) -> Option<String> {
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

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

    fn de_char(id: &str, speech_style: &str) -> Character {
        Character {
            id: id.to_string(),
            jp_name: "テスト".to_string(),
            translated_name: "Test".to_string(),
            romaji: None,
            gender: None,
            honorific: None,
            speech_style: Some(speech_style.to_string()),
            relationships: Vec::new(),
            aliases: Vec::new(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
        }
    }

    fn term(jp: &str, translated: &str, policy: TermPolicy) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.to_string(),
            translated_term: translated.to_string(),
            policy: Some(policy),
            ..Default::default()
        }
    }

    #[test]
    fn residue_mapping_matches_normalizer_contract() {
        assert_eq!(
            normalize_japanese_punctuation_residue("「Hallo」、Welt。"),
            "\"Hallo\",Welt."
        );
    }

    #[test]
    fn residue_detectors_agree_on_scope() {
        assert!(japanese_punctuation_residue("Text、mit Rest").is_some());
        assert!(hard_japanese_punctuation_residue("Text、mit Rest").is_some());
        // Soft-only marks (？！) are residue but not hard residue.
        assert!(japanese_punctuation_residue("Was？！").is_some());
        assert_eq!(hard_japanese_punctuation_residue("Was？！"), None);
        assert_eq!(japanese_punctuation_residue("Sauberer Text."), None);
    }

    #[test]
    fn formal_register_flags_du_in_dialogue() {
        let chars = vec![de_char("a", "Ansprache: Sie (siezt, formal)")];
        let out = german_register_findings("„Du musst gehen.“", &chars);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].contains("Sie"));
    }

    #[test]
    fn informal_register_flags_sie_in_dialogue() {
        let chars = vec![de_char("a", "Ansprache: Du (duzt, informal)")];
        let out = german_register_findings("„Kommen Sie bitte herein.“", &chars);
        assert_eq!(out.len(), 1, "{out:?}");
    }

    #[test]
    fn register_guard_quiet_without_rules_or_dialogue() {
        let chars = vec![de_char("a", "Ansprache: Sie (siezt)")];
        assert!(
            german_register_findings("Erzähltext ohne Dialog mit du darin.", &chars).is_empty()
        );
        assert!(german_register_findings("„Du musst gehen.“", &[]).is_empty());
        let neutral = de_char("b", "spricht gern");
        assert!(german_register_findings("„Du musst gehen.“", &[neutral]).is_empty());
    }

    #[test]
    fn untranslated_english_chunk_flags_english_prose() {
        let english = "The morning sun rose over the mountains and the traveler walked slowly along the quiet river valley toward the distant village";
        assert!(untranslated_english_chunk(english).is_some());
        let german = "Die Morgensonne ging über den Bergen auf und der Reisende wanderte langsam durch das Tal";
        assert_eq!(untranslated_english_chunk(german), None);
        assert_eq!(untranslated_english_chunk("Kurz."), None);
        assert_eq!(untranslated_english_chunk("彼女は静かに笑った。四月の風が桜の花びらを運んでいた。とても美しい日だった。the tail is english but the source is clearly japanese prose"), None);
    }

    #[test]
    fn digit_runs_normalize_fullwidth_and_dedup() {
        assert_eq!(
            digit_runs("２０２４ und 2024, dann 7"),
            vec!["2024".to_string(), "7".to_string()]
        );
        assert!(digit_runs("keine Zahlen").is_empty());
    }

    #[test]
    fn terminology_flags_missing_hard_lock_and_forbidden_use() {
        let locked = term("魔法", "Magie", TermPolicy::HardLocked);
        let mut out = Vec::new();
        audit_terminology(&mut out, "魔法を使った", "Er nutzte Zauber.", &[locked]);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].contains("Magie"));

        let mut forbidden = term("竜", "Drache", TermPolicy::Forbidden);
        forbidden.forbidden_translations = vec!["Wurm".to_string()];
        let mut out = Vec::new();
        audit_terminology(&mut out, "竜が来た", "Ein Wurm kam.", &[forbidden]);
        assert!(out.iter().any(|f| f.contains("Wurm")), "{out:?}");
    }

    #[test]
    fn character_names_flag_missing_rendering_once() {
        let mut c = de_char("y", "spricht ruhig");
        c.jp_name = "勇".to_string();
        c.translated_name = "Yuu".to_string();
        let mut out = Vec::new();
        audit_character_names(
            &mut out,
            "勇が走った。勇は強い。",
            "Er rannte. Er war stark.",
            &[c],
        );
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].contains("Yuu"));
    }

    #[test]
    fn gloss_parenthetical_detects_japanese_only_content() {
        assert_eq!(
            japanese_parenthetical_gloss("Er ging (たなか) nach Hause.").as_deref(),
            Some("(たなか)")
        );
        assert_eq!(
            japanese_parenthetical_gloss("Er ging (schnell) nach Hause."),
            None
        );
        assert_eq!(japanese_parenthetical_gloss("Kein Einschub."), None);
    }

    #[test]
    fn semantic_candidates_cap_and_findings_shape() {
        let text = "Held (たなか) trifft Magier (すずき) im Dorf.";
        let cands = semantic_candidates(TargetLanguage::German, text, &[]);
        assert!(cands.len() >= 2, "{cands:?}");
        assert!(cands.iter().all(|c| c.check == SemanticCheck::Gloss));
        assert!(cands.len() <= 12);
        let findings = semantic_findings(&cands, |_, _| true);
        assert_eq!(findings.len(), 1, "one finding per check");
        assert!(findings[0].message.contains("たなか"));
        assert!(!findings[0].advisory);

        let empty = semantic_candidates(TargetLanguage::German, "   ", &["Vorlauf".to_string()]);
        assert!(empty.is_empty());
    }

    #[test]
    fn semantic_continuity_candidate_uses_heuristic_path() {
        let prev =
            vec!["Der lange vorübersetzte Absatz über den Fluss und das Tal damals".to_string()];
        let cands =
            semantic_candidates(TargetLanguage::German, "Neuer Text zum Übersetzen.", &prev);
        assert!(
            cands
                .iter()
                .any(|c| c.check == SemanticCheck::ContinuityEcho),
            "{cands:?}"
        );
        // Deduplicated: one continuity finding even when confirmed twice over.
        let doubled = [cands.clone(), cands.clone()].concat();
        let findings = semantic_findings(&doubled, |_, _| true);
        assert_eq!(
            findings
                .iter()
                .filter(|f| f.message.contains("continuity"))
                .count(),
            1
        );
    }
}
