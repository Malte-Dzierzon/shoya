//! Absatz-/Struktur-/Skript-Pruefungen des Audit-Gates (aus `audit.rs` ausgelagert; Verhalten unveraendert).

use once_cell::sync::Lazy;
use regex::Regex;

use crate::model::{Character, ScriptClass, TargetLanguage, profile_for};
use crate::workspace::characters::{PersonaRegister, expected_register};

/// A blank-line run — two or more newlines with any surrounding spaces/tabs —
/// left behind after excising a copied span. Collapsed to a single blank line so
/// removing a copy from the middle of a chunk doesn't leave a gap.
static BLANK_RUN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[ \t]*\n[ \t\n]*\n[ \t]*").expect("blank-run regex is valid"));

/// Characters of surrounding text handed to the judge with each candidate. The
/// frame is what decides `กู`, so a bare span would not be answerable.
const CANDIDATE_CONTEXT_CHARS: usize = 60;

/// QA layer that produced a finding (U15). A guard PASS is only ever a
/// `Mechanical` result — it is not a semantic judgement. Plain-string
/// findings from the mechanical audits (`audit_translation_mechanical`,
/// the advisory tiers, the terminology/register helpers) are `Mechanical`
/// by definition of those functions; the typed findings carry the field
/// explicitly because their producing function serves more than one layer.
/// `Default` is `Mechanical`: the large majority of findings are local
/// deterministic checks, so an unclassified typed finding must never be
/// silently upgraded to a semantic claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FindingKind {
    /// Deterministic local check: counts, markers, scripts, word lists.
    #[default]
    Mechanical,
    /// Local heuristic scan decided by its hand-tuned predicate; no LLM ran.
    HeuristicSemantic,
    /// An LLM reviewer/judge produced the finding.
    LlmSemantic,
}

impl FindingKind {
    /// Stable machine-readable label (telemetry fields, banner markers).
    pub fn as_str(self) -> &'static str {
        match self {
            FindingKind::Mechanical => "mechanical",
            FindingKind::HeuristicSemantic => "heuristic_semantic",
            FindingKind::LlmSemantic => "llm_semantic",
        }
    }

    /// Every kind, in stable report order.
    pub const ALL: [FindingKind; 3] = [
        FindingKind::Mechanical,
        FindingKind::HeuristicSemantic,
        FindingKind::LlmSemantic,
    ];
}

/// Per-kind finding tally for one assessment (telemetry input, U15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FindingCounts {
    pub mechanical: u32,
    pub heuristic_semantic: u32,
    pub llm_semantic: u32,
}

impl FindingCounts {
    pub fn add(&mut self, kind: FindingKind, n: u32) {
        match kind {
            FindingKind::Mechanical => self.mechanical = self.mechanical.saturating_add(n),
            FindingKind::HeuristicSemantic => {
                self.heuristic_semantic = self.heuristic_semantic.saturating_add(n)
            }
            FindingKind::LlmSemantic => self.llm_semantic = self.llm_semantic.saturating_add(n),
        }
    }

    pub fn add_finding(&mut self, kind: FindingKind) {
        self.add(kind, 1);
    }

    pub fn count(&self, kind: FindingKind) -> u32 {
        match kind {
            FindingKind::Mechanical => self.mechanical,
            FindingKind::HeuristicSemantic => self.heuristic_semantic,
            FindingKind::LlmSemantic => self.llm_semantic,
        }
    }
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
    /// QA layer that produced this finding. The dialogue-register scan is a
    /// deterministic word scan, so its findings are `Mechanical`.
    pub kind: FindingKind,
}

/// Split into blank-line-separated paragraphs, dropping empty runs.
fn split_paragraphs(text: &str) -> Vec<&str> {
    BLANK_RUN
        .split(text.trim())
        .filter(|p| !p.trim().is_empty())
        .collect()
}

/// Persona-sensitive register guard (U20: profile-driven). The word
/// lists come from the target profile's register data
/// ([`RegisterTerms`](crate::model::RegisterTerms): DE Sie/Du, FR
/// tu/vous, ES tú/usted) instead of a German hardcode; the expected
/// side still comes from the active speaker/addressee pair via
/// [`expected_register`]: the speaker's directed relationship entry
/// first, then the speaker's persona default, then the addressee's
/// persona default. Dialogue spans (`„…"`, `"…"`, `«…»`) of each
/// paragraph are scanned for the other register's words; narrative
/// prose stays quiet. Profiles without register data and rule-less
/// pairs yield no findings. Word-boundary scan, no regex, early
/// exit — well under 1 ms on chunk sizes.
pub fn audit_dialogue_register(
    target_language: TargetLanguage,
    translated: &str,
    speaker: Option<&Character>,
    addressee: Option<&Character>,
) -> Vec<SpanViolation> {
    let profile = profile_for(target_language.code());
    let Some(terms) = profile.register else {
        return Vec::new();
    };
    let Some(expected) = expected_register(speaker, addressee) else {
        return Vec::new();
    };
    // German labels reproduce the pre-U20 literals byte-for-byte from
    // the DE profile's switch lists; other profiles speak their own
    // register words.
    let (want, have_label, switch_to, register_name) = match expected {
        PersonaRegister::Sie => (
            format!(
                "formal {}",
                terms.formal.first().copied().unwrap_or_default()
            ),
            format!("informal {}", terms.informal_switch),
            terms.formal_switch,
            capitalize_first(terms.formal.first().copied().unwrap_or_default()),
        ),
        PersonaRegister::Du => (
            format!(
                "informal {}",
                terms.informal.first().copied().unwrap_or_default()
            ),
            format!("formal {}", terms.formal_switch),
            terms.informal_switch,
            capitalize_first(terms.informal.first().copied().unwrap_or_default()),
        ),
    };
    let mut out = Vec::new();
    for (p_idx, para) in split_paragraphs(translated).iter().enumerate() {
        let spans = extract_dialogue_spans(para);
        if spans.is_empty() {
            continue;
        }
        let hay = spans.join("\n");
        let has_formal = contains_word_case_sensitive(&hay, terms.formal);
        let has_informal = contains_word_lowercased(&hay.to_lowercase(), terms.informal);
        let mismatch = match expected {
            PersonaRegister::Sie => has_informal,
            PersonaRegister::Du => has_formal,
        };
        if mismatch {
            out.push(SpanViolation {
                p_idx,
                message: format!(
                    "register mismatch in dialogue paragraph {p_idx}: speaker rule expects {want} ({register_name} register), found {have_label} — switch to {switch_to}"
                ),
                kind: FindingKind::Mechanical,
            });
        }
    }
    out
}

fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub(super) fn extract_dialogue_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut cur = String::new();
    let mut open: Option<char> = None;
    for ch in text.chars() {
        if open.is_none() {
            if ch == '„' || ch == '"' || ch == '“' || ch == '«' {
                open = Some(ch);
                cur.clear();
            }
            continue;
        }
        if ch == '“' || ch == '"' || ch == '”' || ch == '»' {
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

pub(super) fn contains_word_case_sensitive(hay: &str, words: &[&str]) -> bool {
    for w in words {
        let mut start = 0;
        while let Some(pos) = hay[start..].find(w) {
            let s = start + pos;
            let e = s + w.len();
            let before = hay[..s]
                .chars()
                .next_back()
                .map(is_word_char)
                .unwrap_or(false);
            let after = hay[e..].chars().next().map(is_word_char).unwrap_or(false);
            if !before && !after {
                return true;
            }
            start = e;
        }
    }
    false
}

pub(super) fn contains_word_lowercased(hay_lower: &str, words: &[&str]) -> bool {
    contains_word_case_sensitive(hay_lower, words)
}

pub(super) fn context_around(text: &str, start: usize, end: usize) -> String {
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

pub(super) fn copied_continuity(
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
    // S5: mapping core is shared (`false, false` = identity); the
    // whitespace strip that defines this check stays composed here.
    super::normalize::normalize_inner(text, false, false)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
}

pub(super) fn compare_count(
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

pub(super) fn count_scene_dividers(text: &str) -> usize {
    text.lines().filter(|line| line.trim() == "---").count()
}

fn thai_char_count(text: &str) -> usize {
    text.chars()
        .filter(|ch| matches!(*ch as u32, 0x0E00..=0x0E7F))
        .count()
}

pub(super) fn target_script_char_count(target_language: TargetLanguage, text: &str) -> usize {
    let profile = profile_for(target_language.code());
    match profile.script {
        ScriptClass::Thai => thai_char_count(text),
        // English historically counts ASCII letters only; the other Latin
        // profiles (German today) count non-CJK alphabetic characters.
        ScriptClass::Latin if target_language.code().primary_subtag() == "en" => {
            text.chars().filter(char::is_ascii_alphabetic).count()
        }
        _ => text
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
pub(super) fn is_non_cjk_alien(ch: char) -> bool {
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

pub(super) fn is_cjk_ideograph(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF          // CJK Extension A
            | 0x4E00..=0x9FFF    // CJK Unified Ideographs
            | 0xF900..=0xFAFF    // CJK Compatibility Ideographs
    )
}

fn is_kana(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF)
}

fn is_thai_script_char(ch: char) -> bool {
    matches!(ch as u32, 0x0E00..=0x0E7F)
}

fn is_hangul_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xD7B0..=0xD7FF
    )
}

/// True when `ch` sits outside the script classes the target profile
/// expects (U21): kana in a Latin/Thai/Hangul output, Thai script in a
/// Latin output, the high-signal alien sets of [`is_non_cjk_alien`],
/// plus the universal corruption markers — U+FFFD (lossy decode) and
/// the UTF-8-as-Latin-1 mojibake leads `Ã`/`Â` (`Â` stays legal in
/// French, where it is the capital of `â`). CJK ideographs are
/// deliberately excluded: a stray ideograph might be a retained name,
/// so they stay with the advisory Han/CJK tier instead of hard-gating.
fn is_alien_glyph(script: ScriptClass, primary: &str, ch: char) -> bool {
    if ch == '\u{FFFD}' || ch == 'Ã' {
        return true;
    }
    if ch == 'Â' && primary != "fr" {
        return true;
    }
    if is_cjk_ideograph(ch) {
        return false;
    }
    let kana_alien = script != ScriptClass::CjkKana && is_kana(ch);
    let thai_alien = script != ScriptClass::Thai && is_thai_script_char(ch);
    let alien_set = is_non_cjk_alien(ch) || kana_alien || thai_alien;
    alien_set && !(script == ScriptClass::Hangul && is_hangul_char(ch))
}

/// Profile-based mojibake/alien-glyph scan (U21; formerly the
/// German-only block in `audit_translation_mechanical`): one
/// `Mechanical` violation per paragraph whose glyphs fall outside
/// the target profile's expected script classes without appearing
/// in the source. The absent-from-source filter is the retained-name
/// exception: a name/term kept verbatim from the source appears in
/// the source, so it passes; hallucinated or lossy-decoded glyphs
/// never do.
pub fn alien_glyph_violations(
    target_language: TargetLanguage,
    source: &str,
    translated: &str,
) -> Vec<SpanViolation> {
    use std::collections::HashSet;
    let profile = profile_for(target_language.code());
    let primary = profile.code.primary_subtag();
    let source_chars: HashSet<char> = source.chars().collect();
    let mut out = Vec::new();
    for (p_idx, para) in split_paragraphs(translated).iter().enumerate() {
        let mut seen: HashSet<char> = HashSet::new();
        let mut sample: Vec<char> = Vec::new();
        for ch in para.chars() {
            if is_alien_glyph(profile.script, primary, ch)
                && !source_chars.contains(&ch)
                && seen.insert(ch)
            {
                sample.push(ch);
            }
        }
        if sample.is_empty() {
            continue;
        }
        let shown = sample
            .iter()
            .take(8)
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join(" ");
        let suffix = if sample.len() > 8 { ", …" } else { "" };
        let label = profile.label_en.as_ref();
        let mut message = format!(
            "translated_text contains corrupted non-{label} glyphs ({shown}{suffix}) that are not in the source; these are decoding artifacts — re-translate the chunk into clean {label} without them"
        );
        if sample.iter().any(|c| matches!(c, 'Ã' | 'Â' | '\u{FFFD}')) {
            message.push_str(&format!(
                "; mojibake/replacement corruption (UTF-8 decoded as Latin-1 or lossy-decoded) — re-emit the chunk as clean UTF-8 {label}"
            ));
        }
        out.push(SpanViolation {
            p_idx,
            message,
            kind: FindingKind::Mechanical,
        });
    }
    out
}

/// Collect distinct glyphs matching `pred` that appear in the Thai output but are
/// absent from the source. The absent-from-source filter is what keeps this from
/// flagging deliberately-retained Japanese — a name kept verbatim from the source
/// appears in the source, so it passes; a hallucinated token never does. Returns
/// a short, quoted sample of the offending glyphs, or `None` if there are none.
pub(super) fn glyphs_absent_from_source(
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

pub(super) fn japanese_char_count(text: &str) -> usize {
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
mod tranche_one_tests {
    use super::*;

    fn sie_speaker() -> Character {
        Character {
            id: "a".to_string(),
            jp_name: "A".to_string(),
            translated_name: "A".to_string(),
            speech_style: Some("Register: Sie".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn dialogue_spans_extract_quoted_runs() {
        assert_eq!(
            extract_dialogue_spans("„Hallo“, sagte er."),
            vec!["Hallo".to_string()]
        );
        assert_eq!(
            extract_dialogue_spans("„Eins“ und \"Zwei\" Ende."),
            vec!["Eins".to_string(), "Zwei".to_string()]
        );
        assert!(extract_dialogue_spans("Kein Dialog.").is_empty());
        assert!(extract_dialogue_spans("„ “").is_empty());
    }

    #[test]
    fn word_matchers_respect_boundaries() {
        assert!(contains_word_case_sensitive("Kommen Sie bitte", &["Sie"]));
        assert!(!contains_word_case_sensitive("Siebzehn", &["Sie"]));
        assert!(contains_word_lowercased("du musst", &["du"]));
        assert!(!contains_word_lowercased("dudelsack", &["du"]));
    }

    #[test]
    fn dialogue_register_flags_expected_violations() {
        let speaker = sie_speaker();
        let bad = "Erste Zeile.\n\n„Du musst gehen“, sagte sie.";
        let out = audit_dialogue_register(TargetLanguage::German, bad, Some(&speaker), None);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].p_idx, 1);
        assert!(out[0].message.contains("Sie"));

        let good = "„Kommen Sie bitte“, sagte sie.";
        assert!(
            audit_dialogue_register(TargetLanguage::German, good, Some(&speaker), None).is_empty()
        );
        // Non-German targets and rule-less pairs stay quiet.
        assert!(
            audit_dialogue_register(TargetLanguage::English, bad, Some(&speaker), None).is_empty()
        );
        assert!(audit_dialogue_register(TargetLanguage::German, bad, None, None).is_empty());
    }

    #[test]
    fn context_window_clips_around_span() {
        let text = "abcdefghij KLMNOP qrstuvwxyz";
        let ctx = context_around(text, 11, 17);
        assert!(ctx.contains("KLMNOP"), "{ctx}");
    }

    #[test]
    fn continuity_strip_removes_copied_tail() {
        let prev = vec!["Der lange bereits übersetzte Absatz über den Fluss damals".to_string()];
        let translated =
            "Der lange bereits übersetzte Absatz über den Fluss damals Neuer Satz danach.";
        assert!(copied_continuity(TargetLanguage::German, &prev, translated));
        let stripped =
            strip_copied_continuity_for_language(TargetLanguage::German, &prev, translated);
        assert!(!stripped.contains("lange bereits"), "{stripped}");
        assert!(stripped.contains("Neuer Satz"), "{stripped}");
        // Whole-output copies are kept for the audit to flag, not silently emptied.
        assert_eq!(
            strip_copied_continuity_for_language(TargetLanguage::German, &prev, &prev[0]),
            prev[0]
        );
        assert!(!copied_continuity(TargetLanguage::German, &[], translated));
    }

    #[test]
    fn counts_compare_and_scene_dividers() {
        let mut findings = Vec::new();
        compare_count(&mut findings, "dialogue", 2, 1, "fix it");
        assert_eq!(findings.len(), 1);
        compare_count(&mut findings, "dialogue", 1, 1, "fix it");
        assert_eq!(findings.len(), 1);
        assert_eq!(count_scene_dividers("a\n\n---\n\nb\n---\nc"), 2);
    }

    #[test]
    fn script_classifiers_cover_cjk_and_aliens() {
        assert!(is_cjk_ideograph('漢'));
        assert!(!is_cjk_ideograph('ä'));
        assert!(is_non_cjk_alien('Ж'));
        assert!(is_non_cjk_alien('한'));
        assert!(!is_non_cjk_alien('ä'));
        assert_eq!(japanese_char_count("あア漢a"), 3);
        assert!(target_script_char_count(TargetLanguage::Thai, "สวัสดี") >= 5);
        assert_eq!(
            target_script_char_count(TargetLanguage::English, "Hello, World!"),
            10
        );
        assert!(target_script_char_count(TargetLanguage::German, "Grüße") >= 5);
    }

    #[test]
    fn glyph_filter_reports_absent_alien_samples() {
        let sample = glyphs_absent_from_source("source", "текст Ж here", is_non_cjk_alien).unwrap();
        assert!(sample.contains('Ж'), "{sample}");
        assert_eq!(
            glyphs_absent_from_source("source текст Ж", "текст Ж", is_non_cjk_alien),
            None
        );
    }
    #[test]
    fn dialogue_register_fr_flags_tu_for_vous_speaker_and_accepts_consistent_address() {
        // U20: the expectation marker is language-neutral ("formal" /
        // "informal"); the scanned word lists come from the FR profile.
        let formal_speaker = Character {
            id: "a".to_string(),
            jp_name: "A".to_string(),
            translated_name: "A".to_string(),
            speech_style: Some("Register: formal".to_string()),
            ..Default::default()
        };
        let bad = "«Tu dois partir maintenant», dit-elle.";
        let out = audit_dialogue_register(TargetLanguage::French, bad, Some(&formal_speaker), None);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].kind, FindingKind::Mechanical);
        assert!(
            out[0].message.contains("tu") && out[0].message.contains("vous"),
            "{}",
            out[0].message
        );
        let good = "«Vous devez partir maintenant», dit-elle.";
        assert!(
            audit_dialogue_register(TargetLanguage::French, good, Some(&formal_speaker), None)
                .is_empty(),
            "consistent vous address must be accepted"
        );

        let informal_speaker = Character {
            speech_style: Some("Register: informal".to_string()),
            ..formal_speaker.clone()
        };
        assert!(
            audit_dialogue_register(TargetLanguage::French, bad, Some(&informal_speaker), None)
                .is_empty(),
            "consistent tu address must be accepted"
        );
        let formal_in_tu = "«Vous devez partir maintenant», dit-il.";
        let out = audit_dialogue_register(
            TargetLanguage::French,
            formal_in_tu,
            Some(&informal_speaker),
            None,
        );
        assert_eq!(out.len(), 1, "vous in a tu relationship must flag: {out:?}");
    }
    #[test]
    fn alien_glyph_violations_are_mechanical_and_profile_based() {
        // EN: Cyrillic absent from the source is a Mechanical finding.
        let out = alien_glyph_violations(
            TargetLanguage::ENGLISH,
            "彼女は静かに笑った。",
            "She smiled softly привет and walked home.",
        );
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].kind, FindingKind::Mechanical);
        assert!(
            out[0].message.contains("non-English glyphs"),
            "{}",
            out[0].message
        );

        // FR: kana absent from the source flags; a legal French Â does not.
        let out = alien_glyph_violations(
            TargetLanguage::FRENCH,
            "彼女は笑った。",
            "Elle sourit あ doucement dans la cour.",
        );
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(
            out[0].message.contains("non-French glyphs"),
            "{}",
            out[0].message
        );
        assert!(
            alien_glyph_violations(
                TargetLanguage::FRENCH,
                "彼女は笑った。",
                "Âge tendre, elle souriait doucement.",
            )
            .is_empty(),
            "French Â is legitimate text, not mojibake"
        );

        // DE mojibake and lossy replacement both surface, with the
        // mojibake clause naming the corruption shape.
        let out = alien_glyph_violations(
            TargetLanguage::GERMAN,
            "彼女は笑った。",
            "Sie lÃ¤chelte leise in der Hafenstadt.",
        );
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].message.contains("mojibake"), "{}", out[0].message);
        let out = alien_glyph_violations(
            TargetLanguage::ENGLISH,
            "彼女は笑った。",
            "She smiled \u{FFFD} softly.",
        );
        assert_eq!(out.len(), 1, "{out:?}");

        // Exceptions of the former German scan carry over: a glyph kept
        // verbatim from the source (retained name) passes, and stray CJK
        // ideographs stay advisory-tier (no hard violation here).
        assert!(
            alien_glyph_violations(
                TargetLanguage::ENGLISH,
                "あかりは笑った。",
                "Akari あかり smiled softly.",
            )
            .is_empty(),
            "retained source kana must pass"
        );
        assert!(
            alien_glyph_violations(
                TargetLanguage::ENGLISH,
                "彼女は笑った。",
                "She smiled 东 softly.",
            )
            .is_empty(),
            "stray CJK ideographs stay advisory, not hard"
        );

        // Clean text in each profile stays quiet.
        for (lang, text) in [
            (
                TargetLanguage::ENGLISH,
                "She smiled softly and walked home.",
            ),
            (
                TargetLanguage::FRENCH,
                "Elle souriait doucement dans la cour.",
            ),
            (
                TargetLanguage::GERMAN,
                "Sie lächelte leise und ging nach Hause.",
            ),
        ] {
            assert!(
                alien_glyph_violations(lang, "彼女は笑った。", text).is_empty(),
                "clean {lang:?} text must not flag"
            );
        }
    }
}
