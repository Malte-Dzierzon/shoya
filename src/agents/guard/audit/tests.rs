//! Audit unit tests (moved verbatim from `audit.rs`; behavior unchanged).

/// Return concise, actionable findings with deterministic terminology checks for
/// scoped glossary terms that appear in this source chunk.
pub fn audit_translation_with_terms(
    source_jp: &str,
    translated: &str,
    previous_translation: &[String],
    terms: &[GlossaryTerm],
) -> Vec<String> {
    audit_translation_for_language(
        TargetLanguage::Thai,
        source_jp,
        translated,
        previous_translation,
        terms,
    )
}

/// Mechanical checks plus the semantic tier decided by the hand-tuned
/// predicates: the whole audit as it stood before the tiers were split. The
/// pipeline composes the two halves itself so System One can decide the second
/// one; this keeps the original composition pinned by the test suite.
pub fn audit_translation_for_language(
    target_language: TargetLanguage,
    source_jp: &str,
    translated_text: &str,
    previous: &[String],
    terms: &[GlossaryTerm],
) -> Vec<String> {
    let mut findings =
        audit_translation_mechanical(target_language, source_jp, translated_text, terms);
    findings.extend(heuristic_semantic_messages(
        target_language,
        translated_text.trim(),
        previous,
        false,
    ));
    findings
}
/// Soft Reviewer signals, not hard gates; false positives must never force reject.
/// Catches dropped multi-digit numbers and severe length shortfalls.
pub fn advisory_findings(source_jp: &str, translated: &str) -> Vec<String> {
    advisory_findings_for_language(TargetLanguage::Thai, source_jp, translated)
}
/// Target-parameterized audit entry for tests.
pub fn audit_translation_with_terms_for_language(
    target_language: TargetLanguage,
    source_jp: &str,
    translated: &str,
    previous_translation: &[String],
    terms: &[GlossaryTerm],
) -> Vec<String> {
    audit_translation_for_language(
        target_language,
        source_jp,
        translated,
        previous_translation,
        terms,
    )
}
pub fn advisory_findings_for_language(
    target_language: TargetLanguage,
    source_jp: &str,
    translated_text: &str,
) -> Vec<String> {
    let mut findings = advisory_findings_mechanical(target_language, source_jp, translated_text);
    findings.extend(heuristic_semantic_messages(
        target_language,
        translated_text.trim(),
        &[],
        true,
    ));
    findings
}
/// Advisory signals with scoped character surfaces from the roster injected into
/// this chunk. Character metadata is useful but not deterministic enough to force
/// local retries: aliases and address forms can be contextual, and the Reviewer
/// should make the final call.
pub fn advisory_findings_with_references(
    source_jp: &str,
    translated: &str,
    characters: &[Character],
) -> Vec<String> {
    advisory_findings_with_references_for_language(
        TargetLanguage::Thai,
        source_jp,
        translated,
        characters,
    )
}
pub fn advisory_findings_with_references_for_language(
    target_language: TargetLanguage,
    source_jp: &str,
    translated: &str,
    characters: &[Character],
) -> Vec<String> {
    advisory_findings_with_references_mechanical(
        target_language,
        source_jp,
        translated,
        characters,
        advisory_findings_for_language(target_language, source_jp, translated),
    )
}
/// The semantic tier decided the way it always was, split by tier so the
/// mechanical audit and the advisory list each take their own.
fn heuristic_semantic_messages(
    target_language: TargetLanguage,
    translated: &str,
    previous: &[String],
    advisory: bool,
) -> Vec<String> {
    let candidates = semantic_candidates(target_language, translated, previous);
    semantic_findings(&candidates, |_, c| c.heuristic)
        .into_iter()
        .filter(|f| f.advisory == advisory)
        .map(|f| f.message)
        .collect()
}
/// The Translator receives the previous chunk's last Thai sentences as
/// `<<CONTINUITY>>` context and is told to use them only for flow, never to
/// repeat them. When the surrounding context is sparse (early chapters, before
/// the glossary/character/recap files fill in) it disobeys most often, echoing
/// that tail back into `translated_text`. Deterministically strip those copies so
/// only the current chunk's translation is committed — sparing a retry the
/// Reviewer/audit would otherwise spend rejecting it.
///
/// Removes copies **anywhere** in the output — leading, trailing, merged onto one
/// line, reflowed across lines, or preceded by a preserved scene divider / image
/// / lead-in sentence (the chapter-1 case that otherwise re-flags the audit every
/// attempt). This mirrors [`copied_continuity`]'s "appears anywhere" detection, so
/// once stripped the audit can no longer flag the same copy. Matching is on the
/// whitespace-stripped character stream and consumes only continuity lines the
/// audit itself would flag (see [`copied_continuity`]'s thresholds). If stripping
/// would leave nothing (the whole output was the copy) the original is returned
/// untouched so the audit/Reviewer can still flag it rather than committing empty.
pub fn strip_copied_continuity(previous_translation: &[String], translated: &str) -> String {
    strip_copied_continuity_for_language(TargetLanguage::Thai, previous_translation, translated)
}

use super::*;
use crate::model::{GlossaryTerm, Relationship, TermPolicy};

fn term(jp: &str, translated: &str, policy: TermPolicy) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: jp.to_string(),
        translated_term: translated.to_string(),
        romaji: None,
        category: None,
        gloss: None,
        policy: Some(policy),
        forbidden_translations: Vec::new(),
        context_rule: None,
        protected: matches!(
            policy,
            TermPolicy::HardLocked | TermPolicy::Forbidden | TermPolicy::ContextDependent
        )
        .then_some(true),
        do_not_translate: None,
        first_seen_chapter: None,
        ..Default::default()
    }
}

fn character_with_voice(id: &str, style: &str) -> Character {
    character_with_named_voice(id, "上原祐", "อุเอฮาระ ทาสุคุ", style)
}

fn character_with_named_voice(
    id: &str,
    jp_name: &str,
    translated_name: &str,
    style: &str,
) -> Character {
    Character {
        id: id.to_string(),
        jp_name: jp_name.to_string(),
        translated_name: translated_name.to_string(),
        romaji: None,
        gender: Some("male".to_string()),
        honorific: None,
        speech_style: Some(style.to_string()),
        relationships: Vec::new(),
        aliases: if jp_name == "上原祐" {
            vec!["上原".to_string()]
        } else {
            Vec::new()
        },
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    }
}

#[test]
fn audit_accepts_clean_thai_markdown() {
    let source =
        "彼女は笑った。\n\n---\n\n![Illustration](../images/a.webp)\n\n**強い光**が差した。";
    let translated =
        "เธอหัวเราะ\n\n---\n\n![Illustration](../images/a.webp)\n\n**แสงแรงกล้า**สาดเข้ามา";

    assert_eq!(
        audit_translation_with_terms(source, translated, &[], &[]),
        Vec::<String>::new()
    );
}

#[test]
fn audit_flags_structural_and_language_failures() {
    let source = "一文目。\n\n---\n\n![Illustration](../images/a.webp)\n\n**二文目。**";
    let translated = "<div>一文目。</div>\n\n**二文目。** &nbsp;";

    let findings = audit_translation_with_terms(source, translated, &[], &[]);
    assert!(findings.iter().any(|f| f.contains("HTML tag")));
    assert!(findings.iter().any(|f| f.contains("&nbsp;")));
    assert!(findings.iter().any(|f| f.contains("scene divider")));
    assert!(findings.iter().any(|f| f.contains("Markdown image")));
    assert!(findings.iter().any(|f| f.contains("no Thai characters")));
}

#[test]
fn audit_flags_copied_continuity() {
    let source = "彼女は振り返った。";
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let translated = "เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย\n\nเธอหันกลับไป";

    let findings = audit_translation_with_terms(source, translated, &prev, &[]);

    assert!(findings.iter().any(|f| f.contains("continuity context")));
}

#[test]
fn strip_removes_leading_copied_continuity_and_clears_audit() {
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let source = "彼女は振り返った。";
    let raw = "เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย\n\nเธอหันกลับไป";

    let cleaned = strip_copied_continuity(&prev, raw);
    assert_eq!(cleaned, "เธอหันกลับไป");

    // After stripping, the deterministic audit no longer flags continuity.
    let findings = audit_translation_with_terms(source, &cleaned, &prev, &[]);
    assert!(!findings.iter().any(|f| f.contains("continuity context")));
}

#[test]
fn strip_removes_non_leading_copied_continuity_and_clears_audit() {
    // The chapter-1 case that used to re-flag the audit every attempt: the
    // model wrote a genuine lead-in sentence, THEN echoed the continuity tail
    // before continuing. The copy isn't leading, so the old leading-only strip
    // left it and the audit flagged it. It must now be removed regardless of
    // position, and the deterministic audit must come back clean.
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let source = "彼女は振り返った。";
    let raw = format!("เขาเดินเข้ามาในห้องอย่างเงียบงัน\n\n{}\n\nเธอหันกลับไป", prev[0]);

    let cleaned = strip_copied_continuity(&prev, &raw);
    assert!(!cleaned.contains(prev[0].as_str()));
    assert!(cleaned.contains("เขาเดินเข้ามาในห้องอย่างเงียบงัน"));
    assert!(cleaned.contains("เธอหันกลับไป"));

    let findings = audit_translation_with_terms(source, &cleaned, &prev, &[]);
    assert!(!findings.iter().any(|f| f.contains("continuity context")));
}

#[test]
fn strip_collapses_merged_continuity_block() {
    // The model dumped the whole tail concatenated onto one line, then the
    // real translation on the next.
    let prev = vec![
        "เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string(),
        "ก่อนจะก้าวเดินออกไปจากห้องนั้นอย่างเงียบงัน".to_string(),
    ];
    let raw = format!("{} {}\n\nเขาเปิดประตู", prev[0], prev[1]);

    assert_eq!(strip_copied_continuity(&prev, &raw), "เขาเปิดประตู");
}

#[test]
fn strip_handles_copy_sharing_a_line_with_real_text() {
    // The tail runs straight into the first real sentence on one line.
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let raw = format!("{} เขาเปิดประตูแล้วเดินจากไป", prev[0]);

    assert_eq!(
        strip_copied_continuity(&prev, &raw),
        "เขาเปิดประตูแล้วเดินจากไป"
    );
}

#[test]
fn strip_handles_continuity_reflowed_across_lines() {
    // The model re-broke one continuity sentence over two lines before the
    // real text — whitespace-insensitive matching still removes it.
    let line = "เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย";
    let prev = vec![line.to_string()];
    let half = line.chars().count() / 2;
    let (a, b): (String, String) = (
        line.chars().take(half).collect(),
        line.chars().skip(half).collect(),
    );
    let raw = format!("{a}\n{b}\n\nเขาเปิดประตู");

    assert_eq!(strip_copied_continuity(&prev, &raw), "เขาเปิดประตู");
}

#[test]
fn strip_preserves_clean_translation() {
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let clean = "เธอหันกลับไปแล้วเดินจากไป\n\nเขายืนนิ่งอยู่ตรงนั้น";

    assert_eq!(strip_copied_continuity(&prev, clean), clean);
}

#[test]
fn strip_keeps_original_when_only_the_copy_is_present() {
    // Nothing new to keep — leave it for the audit/Reviewer to flag rather
    // than committing an empty translation.
    let prev = vec!["เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย".to_string()];
    let raw = "เธอกำมือแน่นพลางฝืนยิ้มทั้งที่เสียงยังสั่นอยู่เล็กน้อย";

    assert_eq!(strip_copied_continuity(&prev, raw), raw);
}

#[test]
fn audit_flags_translation_label() {
    for translated in [
        "Translation: She laughed",
        "Übersetzung: Sie lachte",
        "Translated text: She laughed",
    ] {
        let findings = audit_translation_with_terms_for_language(
            TargetLanguage::German,
            "彼女は笑った。",
            translated,
            &[],
            &[],
        );
        assert!(
            findings.iter().any(|f| f.contains("translation labels")),
            "label should be flagged: {translated:?}"
        );
    }
}

#[test]
fn audit_flags_japanese_parenthetical_glosses() {
    let source = "坂田 (さかた)は幼馴染 (おさななじみ)で、同好会と部に入った。";
    let translated = "ซึ่ง ซากาตะ (さかた) เป็นเพื่อนสมัยเด็ก (おさななじみ) ที่ตั้งชมรม (同好会) กับแผนก (部)";

    let findings = audit_translation_with_terms(source, translated, &[], &[]);

    assert!(
        findings
            .iter()
            .any(|f| f.contains("Japanese parenthetical gloss")),
        "Japanese gloss parenthetical flagged: {findings:?}"
    );
}

#[test]
fn audit_allows_plot_critical_quoted_japanese() {
    let source = "看板には「部」と書いてあった。";
    let translated = "บนป้ายเขียนตัวอักษร \"部\" เอาไว้";

    let findings = audit_translation_with_terms(source, translated, &[], &[]);

    assert!(
        !findings
            .iter()
            .any(|f| f.contains("Japanese parenthetical gloss")),
        "quoted plot-critical Japanese is not a parenthetical gloss: {findings:?}"
    );
}

#[test]
fn normalize_rewrites_japanese_punctuation_residue() {
    let raw = "เธอพึมพำว่า「ใช่（เบามาก）！」";

    let normalized = normalize_japanese_punctuation_residue(raw);

    assert_eq!(normalized, "เธอพึมพำว่า\"ใช่(เบามาก)!\"");
    assert!(
        audit_translation_with_terms("彼女は小さく頷いた。", &normalized, &[], &[])
            .iter()
            .all(|f| !f.contains("Japanese punctuation")),
        "normalization should remove mechanical Japanese punctuation residue"
    );
}

#[test]
fn normalize_inner_matches_legacy_audit_residue_mapping() {
    // S5 pin: the unified entry point must stay byte-identical to the legacy
    // audit mapping — including 『』 → '\'' (not '"').
    let legacy_cases = [
        "彼女は「はい」『うん』。",
        "こんにちは、世界？本当！（注）",
        "เธอพึมพำว่า「ใช่（เบามาก）！」",
        "สวัสดี ครับ　テスト",
    ];
    for raw in legacy_cases {
        assert_eq!(
            normalize_inner(raw, true, false),
            normalize_japanese_punctuation_residue(raw),
            "S5 unified mapping diverged for {raw:?}"
        );
    }
    assert_eq!(
        normalize_inner("「はい」『うん』。、？！（）", true, false),
        "\"はい\"'うん'.,?!()",
    );
    // `(false, false)` is the identity mapping: span keeps strip-only
    // semantics and sanitize keeps its own corner→curly presentation step.
    assert_eq!(
        normalize_inner("สวัสดี ครับ「Hi」　end", false, false),
        "สวัสดี ครับ「Hi」　end",
    );
    // fold_case seam: ASCII folds, CJK/Thai/punctuation pass through.
    assert_eq!(normalize_inner("ABC。X", true, true), "abc.x");
    assert_eq!(normalize_inner("ABCกขคง。", false, true), "abcกขคง。",);
}

#[test]
fn normalize_inner_span_dedup_keeps_split_guard_semantics() {
    // S5 pin: duplicate detection stays whitespace-strip-only (ASCII space /
    // NBSP / U+3000 insensitive) and must NOT silently merge quote styles.
    let prev = vec!["สวัสดีครับผมทักทายคุณในวันนี้เลยครับผม".to_string()];
    let reflowed = "สวัสดีครับ ผมทักทายคุณในวันนี้　เลยครับผม";
    assert!(
        super::span::copied_continuity(TargetLanguage::Thai, &prev, reflowed),
        "whitespace variants (incl. U+3000) must still match"
    );
    let quoted = "สวัสดีครับผมทักทายคุณในวันนี้เลยครับ「ผม」";
    assert!(
        !super::span::copied_continuity(TargetLanguage::Thai, &prev, quoted),
        "corner quotes must not silently match plain text (no mapping in span path)"
    );
}

#[test]
fn advisory_flags_dropped_multidigit_number_but_not_single_digit() {
    // 2024 vanishes → flagged; the single digit 3 spelled out as สาม → not flagged.
    let source = "2024年、3人の少女がいた。";
    let translated = "ในปีนั้น มีเด็กสาวสามคน";
    let findings = advisory_findings(source, translated);
    assert!(
        findings.iter().any(|f| f.contains("2024")),
        "multi-digit number drop flagged: {findings:?}"
    );
    assert!(
        !findings
            .iter()
            .any(|f| f.contains('3') && f.contains("`3`")),
        "single digit must not be flagged: {findings:?}"
    );
}

#[test]
fn advisory_accepts_preserved_fullwidth_number() {
    // Fullwidth ２０２４ in source, ASCII 2024 in translation — normalized equal.
    let findings = advisory_findings("２０２４年。", "ปี 2024");
    assert!(
        findings.is_empty(),
        "normalized number match should not flag: {findings:?}"
    );
}

#[test]
fn advisory_flags_severe_length_shortfall() {
    let source = "あ".repeat(100);
    let translated = "สั้น";
    assert!(
        advisory_findings(&source, translated)
            .iter()
            .any(|f| f.contains("shorter")),
        "a translation far shorter than the source is flagged"
    );
}

#[test]
fn german_length_check_tolerates_compact_but_complete_text() {
    // 100 JP chars: English is already fine at ~half, German may run even
    // shorter (compounds, no particles) without being flagged.
    let source = "あ".repeat(100);
    let compact_de = "x".repeat(45);
    assert!(
        advisory_findings_for_language(TargetLanguage::German, &source, &compact_de)
            .iter()
            .all(|f| !f.contains("shorter")),
        "compact German must not trip the length check"
    );
    let gutted_de = "x".repeat(20);
    assert!(
        advisory_findings_for_language(TargetLanguage::German, &source, &gutted_de)
            .iter()
            .any(|f| f.contains("shorter")),
        "gutted German is still flagged"
    );
}

#[test]
fn advisory_does_not_flag_normal_length() {
    let source = "彼女は静かに笑って、窓の外を見つめていた。".to_string();
    let translated = "เธอยิ้มอย่างเงียบ ๆ แล้วมองออกไปนอกหน้าต่างอย่างเหม่อลอย".to_string();
    let findings = advisory_findings(&source, &translated);
    assert!(
        findings.is_empty(),
        "ordinary translation should produce no advisory findings: {findings:?}"
    );
}

#[test]
fn advisory_allows_preferred_particles_fuwa_name_and_tho_woei() {
    let source = "不破さんは叫んだ。";
    let translated = "คุณฟูวะตะโกนว่า “นี่มันอะไรกันฟะ เฟ้ย! โธ่เว้ย!” จากนั้นพูดถึงจิโกกุ มิ○วะ";
    let findings = advisory_findings(source, translated);
    assert!(
        !findings.iter().any(|f| f.contains("casual Thai particle")),
        "preferred particles, Fuwa name, masked titles, and โธ่เว้ย are not flagged: {findings:?}"
    );
}

#[test]
fn advisory_allows_hwa_realization_and_mild_discourse_endings() {
    let source = "そうだったのか。何だったっけ。";
    let allowed = [
        "นี่หว่า",
        "นี่หวา",
        "อะไรหว่า",
        "ทำไมหว่า",
        "ยังไงหว่า",
        "ไหนหว่า",
        "ใครหว่า",
        "เมื่อไหร่หว่า",
        "เท่าไหร่หว่า",
        "ใช่ไหมหว่า",
        "ใช่มั้ยหว่า",
        "งั้นเหรอหว่า",
        "แฮะ",
        "นี่นา",
        "สินะ",
        "ล่ะมั้ง",
    ];

    for ending in allowed {
        let translated = format!("เรื่องนั้นคงเป็นแบบนี้{ending}");
        let findings = advisory_findings(source, &translated);
        assert!(
            !findings.iter().any(|f| f.contains("casual Thai particle")),
            "{ending} should not be treated as banned วะ/ว่ะ: {findings:?}"
        );
    }
}

#[test]
fn advisory_allows_ore_narration_rendered_with_chan() {
    let source = "俺は、あの二人を見てそう思わずにはいられなかった。";
    let translated = "ฉันกลับอดคิดแบบนี้ไม่ได้เมื่อมองสองคนนั้น";
    let findings = advisory_findings(source, translated);
    assert!(
        !findings
            .iter()
            .any(|f| f.contains("`俺`") && f.contains("`ฉัน`")),
        "`俺` rendered with ฉัน should not be surfaced as a review issue: {findings:?}"
    );
}

#[test]
fn advisory_ignores_chan_inside_non_ore_dialogue() {
    let source = "“……えとえと、それに、あの様子では、たとえ本人達に直接訊ねたところで、普通に否定するだけだったと思います……”\n\nだが、しかし。今の俺達三人が知りたいのは……そういうことでは、ないわけで。\n\n“ところで、上原君と亜玖璃さんがお付き合いなさっているというのは私も把握しておりますので”";
    let translated = "“……เอ่อ คือว่า แล้วก็ ดูจากท่าทางแบบนั้นแล้ว ต่อให้ไปถามเจ้าตัวโดยตรง ฉันคิดว่าพวกเขาก็คงแค่ปฏิเสธตามปกติค่ะ……”\n\nแต่ว่า สิ่งที่พวกผมทั้งสามคนในตอนนี้อยากรู้……มันไม่ใช่เรื่องแบบนั้นนี่นา\n\n“จะว่าไป เรื่องที่อุเอฮาระคุงกับอากุริคบกันอยู่ฉันเองก็รับทราบแล้ว”";

    let findings = advisory_findings(source, translated);

    assert!(
        !findings
            .iter()
            .any(|f| f.contains("`俺`") && f.contains("`ฉัน`")),
        "female/polite dialogue `ฉัน` should not be treated as the `俺` narrator: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_allows_chan_against_older_roster_voice() {
    let character = character_with_voice(
        "uehara",
        "ผู้บรรยาย/ตัวละครชายวัยรุ่น ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' เป็นสรรพนามบุรุษที่ 1 ทั้งในบทบรรยาย/พูดกับตัวเอง น้ำเสียงจริงจังและเป็นผู้ชาย ไม่ใช้ 'ฉัน'",
    );
    let source = "俺は大きくため息をついた。";
    let translated = "ฉันถอนหายใจเฮือกใหญ่";

    let findings =
        audit_character_pronoun_rules(TargetLanguage::Thai, source, translated, None, &[character]);

    assert!(
        findings.is_empty(),
        "`俺` rendered with ฉัน should not be a hard audit finding: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_ignores_chan_inside_non_ore_dialogue() {
    let character = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );
    let source = "“……えとえと、それに、あの様子では、たとえ本人達に直接訊ねたところで、普通に否定するだけだったと思います……”\n\nだが、しかし。今の俺達三人が知りたいのは……そういうことでは、ないわけで。\n\n“ところで、上原君と亜玖璃さんがお付き合いなさっているというのは私も把握しておりますので”";
    let translated = "“……เอ่อ คือว่า แล้วก็ ดูจากท่าทางแบบนั้นแล้ว ต่อให้ไปถามเจ้าตัวโดยตรง ฉันคิดว่าพวกเขาก็คงแค่ปฏิเสธตามปกติค่ะ……”\n\nแต่ว่า สิ่งที่พวกผมทั้งสามคนในตอนนี้อยากรู้……มันไม่ใช่เรื่องแบบนั้นนี่นา\n\n“จะว่าไป เรื่องที่อุเอฮาระคุงกับอากุริคบกันอยู่ฉันเองก็รับทราบแล้ว”";

    let findings =
        audit_character_pronoun_rules(TargetLanguage::Thai, source, translated, None, &[character]);

    assert!(
        findings.is_empty(),
        "hard audit must not attach female/polite dialogue `ฉัน` to Uehara's narration: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_allows_chan_in_ore_dialogue() {
    let character = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "“んなの、俺じゃなく当人達に──”",
        "“เรื่องแบบนั้น แทนที่จะมาถามฉัน ไปถามเจ้าตัวเขาเอง—”",
        None,
        &[character],
    );

    assert!(
        findings.is_empty(),
        "own `俺` dialogue rendered as `ฉัน` should not be a hard audit finding: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_allows_explicit_chan_voice() {
    let character = character_with_voice(
        "male_chan",
        "ตัวละครชาย ใช้สรรพนาม 俺 ในญี่ปุ่น แต่ฉบับไทยให้ใช้ 'ฉัน' ตามเสียงประจำตัว",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "俺は首をかしげた。",
        "ฉันเอียงคอ",
        None,
        &[character],
    );

    assert!(
        findings.is_empty(),
        "`俺` rendered with ฉัน should remain allowed: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_ignores_non_ore_source() {
    let character = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "彼は首をかしげた。",
        "ฉันเอียงคอ",
        None,
        &[character],
    );

    assert!(
        findings.is_empty(),
        "without source `俺`, this roster rule should not infer a first-person mismatch: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_ignores_anchor_when_multiple_roster_rules_match() {
    let uehara = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );
    let other = character_with_named_voice(
        "other",
        "佐藤一郎",
        "ซาโต้ อิจิโร่",
        "ตัวละครชาย ใช้สรรพนาม 俺; ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "佐藤一郎は言った。\n“俺は帰る。”",
        "ซาโต้ อิจิโร่พูดขึ้น\n“ฉันจะกลับ”",
        None,
        &[uehara, other],
    );

    assert!(
        findings.is_empty(),
        "multi-character roster notes must not hard-reject `俺` rendered with ฉัน: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_skips_unanchored_multiple_matches() {
    let uehara = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );
    let other = character_with_named_voice(
        "other",
        "佐藤一郎",
        "ซาโต้ อิจิโร่",
        "ตัวละครชาย ใช้สรรพนาม 俺; ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "俺は帰る。",
        "ฉันจะกลับ",
        Some("POV: บุคคลไม่ชัดเจน"),
        &[uehara, other],
    );

    assert!(
        findings.is_empty(),
        "multiple possible roster rules without an anchor should stay out of hard audit: {findings:?}"
    );
}

#[test]
fn audit_character_pronoun_rule_ignores_current_pov_anchor() {
    let uehara = character_with_voice(
        "uehara",
        "ผู้บรรยายชาย ใช้สรรพนาม 俺 (Ore); ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );
    let other = character_with_named_voice(
        "other",
        "佐藤一郎",
        "ซาโต้ อิจิโร่",
        "ตัวละครชาย ใช้สรรพนาม 俺; ในไทยให้ใช้ 'ผม' ไม่ใช้ 'ฉัน'",
    );

    let findings = audit_character_pronoun_rules(
        TargetLanguage::Thai,
        "俺は大きくため息をついた。",
        "ฉันถอนหายใจเฮือกใหญ่",
        Some("อุเอฮาระ ทาสุคุ / self-pronoun: ผม"),
        &[uehara, other],
    );

    assert!(
        findings.is_empty(),
        "current POV should not hard-reject `俺` rendered with ฉัน: {findings:?}"
    );
}

#[test]
fn advisory_flags_japanese_punctuation_residue() {
    let source = "彼女は笑った。";
    let translated = "เธอยิ้ม。";
    let hard = audit_translation_with_terms(source, translated, &[], &[]);
    assert!(
        hard.iter().any(|f| f.contains("Japanese punctuation")),
        "Japanese punctuation residue is a hard mechanical gate: {hard:?}"
    );

    let findings = advisory_findings(source, translated);
    assert!(
        findings
            .iter()
            .any(|f| f.contains("Japanese punctuation") && f.contains("。")),
        "Japanese punctuation residue is surfaced to the reviewer: {findings:?}"
    );
}

#[test]
fn advisory_flags_mapped_character_surface_drift() {
    let character = Character {
        id: "amano".to_string(),
        jp_name: "雨野景太".to_string(),
        translated_name: "อามาโนะ เคย์ตะ".to_string(),
        romaji: Some("Amano Keita".to_string()),
        gender: Some("male".to_string()),
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: vec!["ケータ".to_string()],
        also_called: vec![crate::model::AltName {
            jp: "雨野君".to_string(),
            translated_name: "อามาโนะคุง".to_string(),
            by: None,
        }],
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    };

    let hard = audit_translation_with_terms("雨野君は慌てた。", "คุณอามาโนะลนลาน", &[], &[]);
    assert!(
        !hard.iter().any(|f| f.contains("character/name surface")),
        "character names must not be hard local-audit gates: {hard:?}"
    );

    let findings =
        advisory_findings_with_references("雨野君は慌てた。", "คุณอามาโนะลนลาน", &[character]);

    assert!(
        findings
            .iter()
            .any(|f| f.contains("雨野君") && f.contains("อามาโนะคุง")),
        "mapped alt-name rendering drift should be flagged: {findings:?}"
    );
}

#[test]
fn audit_does_not_retry_on_alias_inside_honorific() {
    let character = Character {
        id: "amano".to_string(),
        jp_name: "雨野景太".to_string(),
        translated_name: "อามาโนะ เคย์ตะ".to_string(),
        romaji: Some("Amano Keita".to_string()),
        gender: Some("male".to_string()),
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: vec!["雨野".to_string()],
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    };

    let source = "失礼します。雨野君はいらっしゃいますか？";
    let translated = "ขออนุญาตค่ะ อามาโนะคุงอยู่ไหมคะ?";

    let hard = audit_translation_with_terms(source, translated, &[], &[]);
    assert!(
        !hard.iter().any(|f| f.contains("character/name surface")),
        "short aliases are context hints, not exact hard-gate surfaces: {hard:?}"
    );

    let advisory = advisory_findings_with_references(source, translated, &[character]);
    assert!(
        !advisory.iter().any(|f| f.contains("雨野")),
        "alias inside an honorific should not demand the canonical full name: {advisory:?}"
    );
}

#[test]
fn audit_flags_corrupted_korean_and_cyrillic_glyphs() {
    // A handful of stray Hangul/Cyrillic glyphs bleeding into otherwise-clean
    // Thai — below the mass-untranslated-Japanese threshold, so only the
    // corruption gate catches them.
    let source = "彼女は黙って立ち上がった。";
    let translated = "Sie stand schweigend auf 그리고 und ging langsam davon";
    let findings = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        source,
        translated,
        &[],
        &[],
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "Korean corruption flagged: {findings:?}"
    );

    let german_cyr = "Sie stand schweigend auf und ging leise davon привет";
    let findings = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        source,
        german_cyr,
        &[],
        &[],
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "Cyrillic corruption flagged: {findings:?}"
    );
}

#[test]
fn stray_hanzi_is_advisory_not_a_hard_gate() {
    // A CJK glyph absent from the source is surfaced to the Reviewer as an
    // advisory (kanji may be a retained name) — never as a hard gate that
    // force-rejects, since that risks killing a legitimate translation.
    let source = "彼女は笑った。";
    let translated = "เธอหัวเราะ东";

    let hard = audit_translation_with_terms(source, translated, &[], &[]);
    assert!(
        !hard
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "stray CJK must not be a hard gate: {hard:?}"
    );

    let advisory = advisory_findings(source, translated);
    assert!(
        advisory.iter().any(|f| f.contains("Han/CJK characters")),
        "stray CJK surfaced as advisory: {advisory:?}"
    );
}

#[test]
fn audit_flags_stray_vietnamese_but_not_plain_latin() {
    // Vietnamese-accented vowels bleeding into Thai are flagged...
    let source = "彼女は静かに頷いた。";
    let translated = "Sie nickte still rồi bước đi";
    let findings = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        source,
        translated,
        &[],
        &[],
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "Vietnamese corruption flagged: {findings:?}"
    );

    // ...but a plain-ASCII romanized name is not.
    let german_ok = "Akira drehte sich zu ihr um";
    let findings = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        source,
        german_ok,
        &[],
        &[],
    );
    assert!(
        !findings
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "plain Latin name must not be flagged: {findings:?}"
    );
}

#[test]
fn audit_allows_retained_kanji_present_in_source() {
    // A do-not-translate name kept verbatim from the source must trip neither
    // the hard gate nor the advisory — the same kanji appear in the source.
    let source = "田中は剣を抜いた。";
    let translated = "田中ชักดาบออกมา";
    let hard = audit_translation_with_terms(source, translated, &[], &[]);
    assert!(
        !hard
            .iter()
            .any(|f| f.contains("corrupted non-German glyphs")),
        "retained source kanji must not be a hard gate: {hard:?}"
    );
    let advisory = advisory_findings(source, translated);
    assert!(
        !advisory.iter().any(|f| f.contains("Han/CJK characters")),
        "retained source kanji must not be an advisory: {advisory:?}"
    );
}

#[test]
fn audit_enforces_hard_locked_and_forbidden_terms() {
    let mut forbidden = term("黒炎", "ไฟดำ", TermPolicy::Forbidden);
    forbidden
        .forbidden_translations
        .push("เปลวไฟทมิฬ".to_string());
    let terms = vec![term("聖剣", "ดาบศักดิ์สิทธิ์", TermPolicy::HardLocked), forbidden];

    let findings =
        audit_translation_with_terms("聖剣が黒炎を切った。", "ดาบเทพตัดเปลวไฟทมิฬ", &[], &terms);

    assert!(findings.iter().any(|f| f.contains("hard-locked")));
    assert!(findings.iter().any(|f| f.contains("forbidden glossary")));
}

#[test]
fn preferred_term_miss_is_advisory_not_hard() {
    let terms = vec![term("聖剣", "ดาบศักดิ์สิทธิ์", TermPolicy::Preferred)];
    let source = "聖剣が光った。";
    let translated = "ดาบเทพส่องแสง";

    let flagged = preferred_term_findings(TargetLanguage::Thai, source, translated, &terms);
    assert_eq!(flagged.len(), 1, "{flagged:?}");
    assert!(flagged[0].contains("聖剣") && flagged[0].contains("ดาบศักดิ์สิทธิ์"));
    assert!(flagged[0].contains("confidence=high"), "{flagged:?}");

    let hard = audit_translation_with_terms(source, translated, &[], &terms);
    assert!(
        !hard.iter().any(|f| f.contains("preferred glossary term")),
        "preferred misses must never enter the hard tier: {hard:?}"
    );

    let ok = preferred_term_findings(TargetLanguage::Thai, source, "ดาบศักดิ์สิทธิ์ส่องแสง", &terms);
    assert!(ok.is_empty(), "rendering present must not flag: {ok:?}");
}

#[test]
fn context_dependent_miss_is_advisory_with_rule() {
    let mut miss_term = term("魔法", "เวทมนตร์", TermPolicy::ContextDependent);
    miss_term.context_rule = Some("戦闘では攻撃魔法、日常では奇跡と訳し分ける".to_string());
    let miss = preferred_term_findings(
        TargetLanguage::Thai,
        "魔法を使った。",
        "ร่ายคาถาแล้ว",
        &[miss_term],
    );
    assert_eq!(miss.len(), 1, "{miss:?}");
    assert!(miss[0].contains("context-dependent"), "{miss:?}");
    assert!(miss[0].contains("奇跡と訳し分ける"), "{miss:?}");
}

#[test]
fn preferred_german_inflection_satisfies_stem() {
    let terms = vec![term("魔法", "Magie", TermPolicy::Preferred)];
    let source = "魔法を使った。";
    let inflected = preferred_term_findings(
        TargetLanguage::German,
        source,
        "Er nutzte Magien der Nacht.",
        &terms,
    );
    assert!(
        inflected.is_empty(),
        "inflected stem must not flag: {inflected:?}"
    );
    let missing =
        preferred_term_findings(TargetLanguage::German, source, "Er nutzte Zauber.", &terms);
    assert_eq!(missing.len(), 1, "{missing:?}");
}

#[test]
fn token_gate_substring_only_source_never_flags_but_token_does() {
    // W8: the source side is token-gated. A preferred term that occurs only
    // as a substring inside a foreign word (`art` in `partly`) must not flag;
    // the same term as a whole token (also inflected: `arts`) must flag when
    // the rendering is absent, and pass when it is present.
    let terms = vec![term("art", "Kunst", TermPolicy::Preferred)];
    let absent = "Er stimmte teils zu.";
    let substring_only =
        preferred_term_findings(TargetLanguage::German, "He partly agreed.", absent, &terms);
    assert!(
        substring_only.is_empty(),
        "substring-only source term must not flag: {substring_only:?}"
    );
    let token_miss =
        preferred_term_findings(TargetLanguage::German, "The art of war.", absent, &terms);
    assert_eq!(token_miss.len(), 1, "{token_miss:?}");
    let inflected_miss =
        preferred_term_findings(TargetLanguage::German, "The arts of war.", absent, &terms);
    assert_eq!(inflected_miss.len(), 1, "{inflected_miss:?}");
    let present = preferred_term_findings(
        TargetLanguage::German,
        "The art of war.",
        "Die Kunst zählt.",
        &terms,
    );
    assert!(
        present.is_empty(),
        "rendering present must not flag: {present:?}"
    );
}

#[test]
fn preferred_non_german_exact_morphology_requires_exact_substring() {
    // Exact profiles (EN here): the exact substring decides — a variant
    // the German morphology matcher would accept (Haus→Häuser) counts as
    // missing, while the exact rendering passes.
    let terms = vec![term("家", "Haus", TermPolicy::Preferred)];
    let source = "家を見た。";
    let exact = preferred_term_findings(
        TargetLanguage::English,
        source,
        "The Haus stood on the hill.",
        &terms,
    );
    assert!(exact.is_empty(), "exact substring must pass: {exact:?}");
    let stem_variant = preferred_term_findings(
        TargetLanguage::English,
        source,
        "Die Häuser standen am Hang.",
        &terms,
    );
    assert_eq!(
        stem_variant.len(),
        1,
        "stem variant without exact match must flag under Exact morphology: {stem_variant:?}"
    );
}

#[test]
fn preferred_german_umlaut_flexion_multiword_and_compound_satisfy() {
    // (a) Umlaut plural/singular, transliteration, multi-word inflection and
    // Fugen-s compounds must satisfy the DE presence check (currently only
    // ß-normalized stem substring, so every case below flags today).
    let cases: &[(&str, &str, &str)] = &[
        ("家", "Haus", "Die Häuser standen am Hang."),
        ("木", "Baum", "Die Bäume brannten lichterloh."),
        ("町", "Stadt", "Die Städte lagen fern."),
        ("家々", "Häuser", "Das Haus am Hang war leer."),
        ("霊気", "Äther", "Der Aether wirkte."),
        (
            "聖剣",
            "Heiliges Schwert",
            "Mit dem Heiligen Schwertes Glanz.",
        ),
        ("助け", "Hilfe", "Er war hilfsbereit."),
    ];
    for (jp, rendering, translated) in cases {
        let terms = vec![term(jp, rendering, TermPolicy::Preferred)];
        let flagged = preferred_term_findings(
            TargetLanguage::German,
            &format!("{jp}を見た。"),
            translated,
            &terms,
        );
        assert!(
            flagged.is_empty(),
            "inflected/umlaut rendering {rendering:?} in {translated:?} must not flag: {flagged:?}"
        );
    }
    // False friends stay flagged: a mere lookalike token is not the stem.
    for (jp, rendering, translated) in [
        ("夜鷹", "Nachtfalke", "Der Nachtfalter flog vorbei."),
        ("状況", "Lage", "Die Lagune war still."),
        ("家", "Haus", "Die Hütte stand am Hang."),
    ] {
        let terms = vec![term(jp, rendering, TermPolicy::Preferred)];
        let flagged = preferred_term_findings(
            TargetLanguage::German,
            &format!("{jp}を見た。"),
            translated,
            &terms,
        );
        assert_eq!(
            flagged.len(),
            1,
            "lookalike must flag {rendering:?}: {flagged:?}"
        );
    }
}

#[test]
fn context_dependent_branch_is_machine_checked() {
    // (c)+(b): an explicit `marker => rendering` branch whose marker occurs
    // in the source is a deterministic requirement. Triggered + branch
    // rendering present (even inflected) passes both tiers; triggered +
    // absent is a hard finding (not advisory); untriggered/unparseable
    // rules keep the advisory fallback.
    let mut cd = term("呪文", "Spruch", TermPolicy::ContextDependent);
    cd.context_rule = Some("戦闘 => Angriffsfluch; 日常 => Segenswort".to_string());
    let terms = vec![cd];
    let combat = "戦闘で呪文を使った。";

    let present = preferred_term_findings(
        TargetLanguage::German,
        combat,
        "Der Angriffsfluch traf ihn.",
        &terms,
    );
    assert!(
        present.is_empty(),
        "triggered branch present must not flag: {present:?}"
    );
    let hard_ok = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        combat,
        "Der Angriffsfluch traf ihn.",
        &[],
        &terms,
    );
    assert!(
        !hard_ok
            .iter()
            .any(|f| f.contains("context-dependent glossary term")),
        "triggered branch present must not hard-fail: {hard_ok:?}"
    );

    let hard_miss = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        combat,
        "Er sprach einen Spruch.",
        &[],
        &terms,
    );
    assert!(
        hard_miss
            .iter()
            .any(|f| f.contains("context-dependent glossary term") && f.contains("Angriffsfluch")),
        "triggered branch absent must hard-fail naming the branch rendering: {hard_miss:?}"
    );
    let advisory_miss = preferred_term_findings(
        TargetLanguage::German,
        combat,
        "Er sprach einen Spruch.",
        &terms,
    );
    assert!(
        advisory_miss.is_empty(),
        "hard tier owns the triggered branch; advisory must not duplicate: {advisory_miss:?}"
    );

    // No branch marker in source: advisory fallback on the default rendering.
    let untriggered = preferred_term_findings(
        TargetLanguage::German,
        "呪文を使った。",
        "Er lächelte nur.",
        &terms,
    );
    assert_eq!(
        untriggered.len(),
        1,
        "untriggered keeps advisory fallback: {untriggered:?}"
    );
    assert!(untriggered[0].contains("context_rule"), "{untriggered:?}");
    let hard_untriggered = audit_translation_with_terms_for_language(
        TargetLanguage::German,
        "呪文を使った。",
        "Er lächelte nur.",
        &[],
        &terms,
    );
    assert!(
        !hard_untriggered
            .iter()
            .any(|f| f.contains("context-dependent glossary term")),
        "untriggered must never hard-fail: {hard_untriggered:?}"
    );
}

#[test]
fn canonical_character_name_is_hard_and_present_rendering_passes() {
    let character = Character {
        id: "amano".to_string(),
        jp_name: "雨野景太".to_string(),
        translated_name: "อามาโนะ เคย์ตะ".to_string(),
        romaji: None,
        gender: Some("male".to_string()),
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: Vec::new(),
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    };
    let missing = hard_character_name_findings(
        "雨野景太は慌てた。",
        "เขาลนลาน",
        std::slice::from_ref(&character),
    );
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("canonical") && missing[0].contains("อามาโนะ เคย์ตะ"));
    let ok = hard_character_name_findings("雨野景太は慌てた。", "อามาโนะ เคย์ตะลนลาน", &[character]);
    assert!(ok.is_empty(), "canonical present must pass: {ok:?}");
}

#[test]
fn alias_character_name_is_advisory_with_confidence() {
    let character = Character {
        id: "amano".to_string(),
        jp_name: "雨野景太".to_string(),
        translated_name: "อามาโนะ เคย์ตะ".to_string(),
        romaji: None,
        gender: Some("male".to_string()),
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: vec!["ケータ".to_string()],
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    };
    let findings = advisory_findings_with_references("ケータは慌てた。", "เขาลนลาน", &[character]);
    assert!(
        findings
            .iter()
            .any(|f| f.contains("ケータ") && f.contains("confidence=")),
        "uncovered alias occurrence must flag with confidence: {findings:?}"
    );
}

#[test]
fn english_audit_accepts_clean_english_and_skips_thai_only_rules() {
    let findings = audit_translation_for_language(
        TargetLanguage::English,
        "俺は静かに笑った。",
        "I gave a quiet laugh (mostly to myself). กู",
        &[],
        &[],
    );

    assert!(!findings.iter().any(|f| f.contains("no Thai")));
    assert!(
        !findings
            .iter()
            .any(|f| f.contains("forbidden Thai self-pronoun"))
    );
    assert!(
        !findings
            .iter()
            .any(|f| f.contains("reading/original gloss"))
    );
}

#[test]
fn english_audit_rejects_output_without_english_text() {
    let findings = audit_translation_for_language(
        TargetLanguage::English,
        "彼女は笑った。",
        "เธอหัวเราะ",
        &[],
        &[],
    );
    assert!(findings.iter().any(|f| f.contains("no English text")));
}

#[test]
fn english_continuity_copy_is_detected_and_stripped() {
    let previous = vec![
        "She tightened her grip and forced a smile even though her voice still trembled."
            .to_string(),
    ];
    let raw = format!("{}\n\nHe opened the door.", previous[0]);
    let cleaned = strip_copied_continuity_for_language(TargetLanguage::English, &previous, &raw);
    assert_eq!(cleaned, "He opened the door.");
}

#[test]
fn german_audit_accepts_clean_german_and_skips_thai_rules() {
    let findings = audit_translation_for_language(
        TargetLanguage::German,
        "彼女は静かに笑った。",
        "„Still“, sagte sie leise, und die graue Nebelstadt Meridia lag schweigend vor ihnen.",
        &[],
        &[],
    );
    assert!(findings.is_empty(), "unexpected findings: {findings:?}");
}

#[test]
fn german_mojibake_is_a_hard_finding() {
    let findings = audit_translation_for_language(
        TargetLanguage::German,
        "彼女は笑った。",
        "Sie lÃ¤chelte leise in der grauen Hafenstadt Meridia.",
        &[],
        &[],
    );
    assert!(findings.iter().any(|f| f.contains("mojibake")));
}

/// U21: the corruption scan is profile-based — EN/FR get the same
/// hard mechanical gate German had (Cyrillic in EN, kana and the
/// replacement char in FR).
#[test]
fn english_and_french_alien_glyphs_are_hard_findings() {
    let en = audit_translation_mechanical(
        TargetLanguage::ENGLISH,
        "彼女は笑った。",
        "She smiled softly привет and walked home through the quiet town.",
        &[],
    );
    assert!(
        en.iter()
            .any(|f| f.contains("corrupted non-English glyphs")),
        "{en:?}"
    );

    let fr = audit_translation_mechanical(
        TargetLanguage::FRENCH,
        "彼女は笑った。",
        "Elle sourit あ doucement dans la cour tranquille.",
        &[],
    );
    assert!(
        fr.iter().any(|f| f.contains("corrupted non-French glyphs")),
        "{fr:?}"
    );

    let fr_lossy = audit_translation_mechanical(
        TargetLanguage::FRENCH,
        "彼女は笑った。",
        "Elle sourit doucement\u{FFFD} dans la cour.",
        &[],
    );
    assert!(
        fr_lossy.iter().any(|f| f.contains("mojibake")),
        "{fr_lossy:?}"
    );
}

/// U21: clean EN/FR prose (including a legitimate French Â) must not
/// trip the alien-glyph gate.
#[test]
fn clean_english_and_french_texts_have_no_alien_finding() {
    let en = audit_translation_mechanical(
        TargetLanguage::ENGLISH,
        "彼女は笑った。",
        "She smiled softly and walked home through the quiet town.",
        &[],
    );
    assert!(!en.iter().any(|f| f.contains("glyphs")), "{en:?}");
    let fr = audit_translation_mechanical(
        TargetLanguage::FRENCH,
        "彼女は笑った。",
        "Âge tendre, elle souriait doucement dans la cour tranquille.",
        &[],
    );
    assert!(!fr.iter().any(|f| f.contains("glyphs")), "{fr:?}");
}

#[test]
fn german_cjk_block_is_a_hard_finding() {
    let findings = audit_translation_mechanical(
        TargetLanguage::German,
        "長い日本語の文章がここに続く物語の本文です。",
        "Er ging durch die Hafenstadt Meridia und dachte an die Wache 陽菜は静かに笑いながら旧市街の石畳を歩いた彼女は静かに微笑んだ",
        &[],
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("substantial untranslated Japanese"))
    );
}

#[test]
fn german_untranslated_english_chunk_is_advisory_only() {
    let translated = "He walked slowly through the quiet city streets while thinking about his friends and the long road ahead of them.";
    let mechanical = audit_translation_mechanical(
        TargetLanguage::German,
        "彼は静かな街を歩いた。",
        translated,
        &[],
    );
    assert!(
        !mechanical
            .iter()
            .any(|f| f.contains("almost entirely English")),
        "english-chunk note must stay advisory: {mechanical:?}"
    );
    let advisory = advisory_findings_for_language(
        TargetLanguage::German,
        "彼は静かな街を歩いた。",
        translated,
    );
    assert!(
        advisory
            .iter()
            .any(|f| f.contains("almost entirely English"))
    );
}

#[test]
fn german_short_dialogue_and_protected_names_never_trip_english_advisory() {
    for translated in [
        "„Elena!“",
        "Hafenwache. Grauer Dunst. Kartensaal.",
        "Er nickte. „Meridia.“",
    ] {
        let advisory =
            advisory_findings_for_language(TargetLanguage::German, "彼は頷いた。", translated);
        assert!(
            !advisory
                .iter()
                .any(|f| f.contains("almost entirely English")),
            "false positive on {translated:?}: {advisory:?}"
        );
    }
}

#[test]
fn german_protected_locks_still_apply() {
    let terms = [term("エレナ", "Elena Marsh", TermPolicy::HardLocked)];
    let findings = audit_translation_for_language(
        TargetLanguage::German,
        "エレナは笑った。",
        "Elena lächelte leise.",
        &[],
        &terms,
    );
    assert!(findings.iter().any(|f| f.contains("hard-locked")));
}

#[test]
fn german_chunks_raise_no_thai_or_jp_candidates() {
    assert!(
        semantic_candidates(TargetLanguage::German, "Er sagte leise กู.", &[]).is_empty(),
        "Thai/JP checks are Thai-only, so German must never call out"
    );
    let previous = vec!["Er hatte lange geschwiegen, bevor er antwortete.".to_string()];
    let candidates = semantic_candidates(TargetLanguage::German, "Er schwieg lange.", &previous);
    assert!(
        candidates
            .iter()
            .all(|c| c.check == SemanticCheck::ContinuityEcho),
        "German keeps only the language-agnostic continuity echo"
    );
}

/// Splitting the audit into a mechanical tier plus a decided semantic tier
/// must not change what the audit reports when nothing decides the second
/// one — the path every run without System One still takes.
#[test]
fn mechanical_plus_heuristic_semantic_equals_the_original_audit() {
    let cases = [
        ("俺が行く。", "กูจะไปเอง"),
        ("彼はマーケティングの達人だ。", "เขาเป็นกูรูด้านการตลาด"),
        ("お嬢様は微笑んだ。", "ยัยคุณหนู (โอโจซามะ) ยิ้มให้"),
        ("陽菜が笑った。", "ฮินะ (Hina) หัวเราะ"),
        ("うるさいな。", "เสียงดังชะมัดว่ะ"),
        ("猫が窓辺で眠っている。", "แมวกำลังนอนอยู่ริมหน้าต่าง"),
    ];
    for (source, translated) in cases {
        // Non-empty continuity keeps the echo check in play too.
        let previous = vec!["แมวตัวนั้นเดินผ่านสวนไปอย่างเงียบเชียบในยามเช้า".to_string()];
        let mut split = audit_translation_mechanical(TargetLanguage::Thai, source, translated, &[]);
        let candidates = semantic_candidates(TargetLanguage::Thai, translated, &previous);
        split.extend(
            semantic_findings(&candidates, |_, c| c.heuristic)
                .into_iter()
                .filter(|f| !f.advisory)
                .map(|f| f.message),
        );
        assert_eq!(
            split,
            audit_translation_for_language(
                TargetLanguage::Thai,
                source,
                translated,
                &previous,
                &[]
            ),
            "gating tier drifted for {translated:?}"
        );

        let mut split_advisory =
            advisory_findings_mechanical(TargetLanguage::Thai, source, translated);
        split_advisory.extend(
            semantic_findings(&candidates, |_, c| c.heuristic)
                .into_iter()
                .filter(|f| f.advisory)
                .map(|f| f.message),
        );
        assert_eq!(
            split_advisory,
            advisory_findings_for_language(TargetLanguage::Thai, source, translated),
            "advisory tier drifted for {translated:?}"
        );
    }
}

/// The scan must be strictly wider than a single shape: any Japanese-script
/// parenthetical is offered, with the heuristic always true.
#[test]
fn the_scan_finds_japanese_script_glosses() {
    let found = semantic_candidates(TargetLanguage::German, "田中 (たなか) lächelte.", &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].check, SemanticCheck::Gloss);
    assert!(found[0].heuristic);
}

/// U15: local scan candidates are heuristic-semantic; the default decider
/// stamps findings heuristic, an LLM judge stamps them LLM-semantic.
#[test]
fn semantic_layer_kinds_stamp_candidates_and_deciders() {
    let candidates = semantic_candidates(TargetLanguage::German, "田中 (たなか) lächelte.", &[]);
    assert_eq!(candidates.len(), 1);
    assert!(
        candidates
            .iter()
            .all(|c| c.kind == FindingKind::HeuristicSemantic),
        "every local candidate is heuristic-semantic: {candidates:?}"
    );
    let heuristic = semantic_findings(&candidates, |_, c| c.heuristic);
    assert_eq!(heuristic.len(), 1);
    assert_eq!(heuristic[0].kind, FindingKind::HeuristicSemantic);
    let judged = semantic_findings_decided_by(&candidates, FindingKind::LlmSemantic, |_, _| true);
    assert_eq!(judged.len(), 1);
    assert_eq!(judged[0].kind, FindingKind::LlmSemantic);
    assert_eq!(
        judged[0].message, heuristic[0].message,
        "only the layer differs"
    );
}

#[test]
fn latin_parentheses_raise_no_gloss_candidates() {
    assert!(
        semantic_candidates(TargetLanguage::English, "He said (Hina) quietly.", &[]).is_empty(),
        "a Latin parenthetical adds meaning, so it is never a gloss candidate"
    );
}

#[test]
fn at_most_one_finding_per_check() {
    let text = "田中 (たなか) und 鈴木 (すずき) kamen.";
    let candidates = semantic_candidates(TargetLanguage::German, text, &[]);
    assert!(candidates.len() >= 2, "every occurrence is a candidate");
    assert_eq!(
        semantic_findings(&candidates, |_, _| true).len(),
        1,
        "findings stay at one per check"
    );
}

fn de_character(id: &str, speech_style: &str) -> Character {
    Character {
        id: id.into(),
        jp_name: "テスト".into(),
        translated_name: "Test".into(),
        romaji: None,
        gender: None,
        honorific: None,
        speech_style: Some(speech_style.into()),
        relationships: Vec::new(),
        aliases: Vec::new(),
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    }
}

#[test]
fn de_register_guard_flags_du_in_sie_dialogue() {
    let chars = vec![de_character("a", "Ansprache: Sie (formal, siezt)")];
    let findings = audit_character_pronoun_rules(
        TargetLanguage::German,
        "",
        "„Kommen Sie bitte?“ fragte er. „Du musst gehen.“",
        None,
        &chars,
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("Sie") && f.contains("du")),
        "formal Sie register must flag du in dialogue: {findings:?}"
    );
}

#[test]
fn de_register_guard_flags_sie_in_du_dialogue() {
    let chars = vec![de_character("a", "Ansprache: du (informal, duzt)")];
    let findings = audit_character_pronoun_rules(
        TargetLanguage::German,
        "",
        "„Kommst du mit?“ „Sie müssen bleiben.“",
        None,
        &chars,
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("du") && f.contains("Sie")),
        "informal du register must flag Sie in dialogue: {findings:?}"
    );
}

#[test]
fn de_register_guard_quiet_without_markers_or_dialogue() {
    let chars = vec![de_character("a", "freundlich, ruhig")];
    assert!(
        audit_character_pronoun_rules(TargetLanguage::German, "", "„Kommst du mit?“", None, &chars)
            .is_empty()
    );
    let sie = vec![de_character("a", "siezt (formal)")];
    assert!(
        audit_character_pronoun_rules(
            TargetLanguage::German,
            "",
            "Erzähltext ohne Dialog mit du darin.",
            None,
            &sie
        )
        .is_empty(),
        "narrative prose without dialogue must stay quiet"
    );
}

#[test]
fn de_register_guard_runs_fast() {
    let chars = vec![de_character("a", "Ansprache: Sie, siezt formal")];
    let text = "„".to_owned() + &"Kommen Sie bitte mit, es ist wichtig. ".repeat(50) + "“";
    let start = std::time::Instant::now();
    let _ = audit_character_pronoun_rules(TargetLanguage::German, "", &text, None, &chars);
    assert!(
        start.elapsed().as_millis() < 100,
        "dialogue scan must stay far below 1ms-scale budgets"
    );
}

fn sie_speaker_toward(addressee_id: &str) -> (Character, Character) {
    let mut speaker = de_character("klein", "distanziert (Register: Sie)");
    speaker.relationships.push(Relationship {
        target_id: addressee_id.into(),
        relation: "Bekannter (Register: Sie)".into(),
    });
    (speaker, de_character(addressee_id, "freundlich"))
}

/// TEIL 2: a Sie rule flags du inside dialogue, and the finding points at
/// the offending paragraph via `p_idx`.
#[test]
fn dialogue_register_flags_du_in_sie_dialogue_with_p_idx() {
    let (speaker, addressee) = sie_speaker_toward("morio");
    let translated = "Er nickte knapp.\n\n„Kommen Sie bitte?“ fragte er. „Du musst gehen.“";
    let findings = audit_dialogue_register(
        TargetLanguage::German,
        translated,
        Some(&speaker),
        Some(&addressee),
    );
    assert_eq!(findings.len(), 1, "one offending paragraph: {findings:?}");
    assert_eq!(findings[0].p_idx, 1, "points at the dialogue paragraph");
    assert!(findings[0].message.contains("Sie"));
    assert_eq!(
        findings[0].kind,
        FindingKind::Mechanical,
        "U15: the deterministic dialogue scan is mechanical, never semantic"
    );
}

/// TEIL 2: correct usage stays quiet, and narrative-prose du outside
/// dialogue never counts.
#[test]
fn dialogue_register_passes_correct_usage() {
    let (speaker, addressee) = sie_speaker_toward("morio");
    let clean = "Er nickte knapp.\n\n„Kommen Sie bitte mit?“";
    assert!(
        audit_dialogue_register(
            TargetLanguage::German,
            clean,
            Some(&speaker),
            Some(&addressee)
        )
        .is_empty()
    );

    let narrative_du = "Er dachte, du wärst längst fort.\n\n„Kommen Sie!“";
    assert!(
        audit_dialogue_register(
            TargetLanguage::German,
            narrative_du,
            Some(&speaker),
            Some(&addressee)
        )
        .is_empty(),
        "narrative du outside spans must stay quiet"
    );
}

/// TEIL 2: a Du rule (directed relationship entry) flags Sie, and
/// non-German targets plus rule-less pairs stay quiet.
#[test]
fn dialogue_register_flags_sie_in_du_dialogue() {
    let mut speaker = de_character("klein", "distanziert (Register: Sie)");
    speaker.relationships.push(Relationship {
        target_id: "morio".into(),
        relation: "Kindheitsfreund (Register: Du)".into(),
    });
    let addressee = de_character("morio", "freundlich");
    let findings = audit_dialogue_register(
        TargetLanguage::German,
        "„Kommst du mit?“ „Sie müssen bleiben.“",
        Some(&speaker),
        Some(&addressee),
    );
    assert_eq!(findings.len(), 1, "Sie in du dialogue: {findings:?}");
    assert_eq!(findings[0].p_idx, 0);

    assert!(
        audit_dialogue_register(
            TargetLanguage::English,
            "„Sie müssen bleiben.“",
            Some(&speaker),
            Some(&addressee)
        )
        .is_empty(),
        "register guard is German-only"
    );

    let plain = de_character("x", "freundlich, ruhig");
    assert!(
        audit_dialogue_register(
            TargetLanguage::German,
            "„Du musst gehen.“",
            Some(&plain),
            None
        )
        .is_empty(),
        "no rule means no findings"
    );
}
