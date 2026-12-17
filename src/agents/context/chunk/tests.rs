//! Chunking unit tests (moved verbatim from `chunk.rs`; behavior unchanged).

use super::*;
use crate::model::{LanguageCode, profile_for};

/// A paragraph with no terminal punctuation must still be broken so no chunk exceeds the hard cap.
#[test]
fn wall_of_text_without_terminators_is_capped() {
    // ~630 tokens per paragraph with zero 。！？ — one giant "sentence"
    // each. Seven paragraphs keep the chapter above the short-chapter
    // rule (≤2200 tokens or ≤6 paragraphs stay whole) so cap-splitting
    // applies.
    let para = "あ".repeat(600);
    let md = [para.as_str(); 7].join("\n\n");
    let target = 100;
    let hard_cap = 120;
    let chunks = chunk_chapter(&md, target, hard_cap);

    assert!(chunks.len() > 1, "must split into multiple chunks");
    for c in &chunks {
        assert!(
            c.est_tokens <= hard_cap,
            "chunk {} over cap: {} > {}",
            c.index,
            c.est_tokens,
            hard_cap
        );
    }
    let rejoined: String = chunks
        .iter()
        .map(|c| c.text.chars().filter(|ch| *ch != '\n').collect::<String>())
        .collect();
    assert_eq!(rejoined, para.repeat(7));
}

/// A scene divider opens a fresh chunk so a POV switch never shares a chunk with
/// the previous perspective, even when both halves would fit under `target`.
#[test]
fn scene_divider_starts_a_new_chunk() {
    // Eight prose paragraphs (~320 tokens each) plus a divider: above the
    // short-chapter rule, so the break logic applies despite the tiny `target`.
    let scene_a = "ひかりの場面。".repeat(40);
    let scene_b = "ゆずきの場面。".repeat(40);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n---\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = scene_a,
        b = scene_b
    );
    let chunks = chunk_chapter(&md, 10, 100_000);
    assert!(chunks.len() > 1, "divider must split the chapter");
    assert!(!chunks[0].text.contains("---"));
    assert!(chunks[0].text.contains("ひかり"));
    assert!(!chunks[0].text.contains("ゆずき"));
    assert!(
        chunks
            .iter()
            .any(|c| c.text.starts_with("---") && c.text.contains("ゆずき")),
        "divider must head the next chunk"
    );
    assert!(
        !chunks
            .iter()
            .any(|c| c.text.contains("ひかり") && c.text.contains("ゆずき")),
        "no chunk may mix both perspectives"
    );
}

/// REPRO (5.7/C2): a POV switch with no explicit divider currently packs into
/// the previous narrator's chunk, so the new perspective inherits the old
/// POV's continuity anchors. Sizes are aligned so the first B paragraph fits
/// the packing target next to the last A paragraph when no signal fires.
#[test]
fn pov_change_without_divider_splits() {
    let a = "俺は校庭を歩いた。".repeat(32);
    let b = "私は図書館で本を読んだ。".repeat(32);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 1000, 1000);
    assert!(chunks.len() > 1, "chapter must pack into several chunks");
    assert!(
        !chunks
            .iter()
            .any(|c| c.text.contains("校庭") && c.text.contains("図書館")),
        "POV change must not share a chunk: {chunks:?}"
    );
}

/// Regression (review C2): a paragraph that exactly size-flushes the chunk
/// before it leaves `current` empty with `Continuation`; a POV-change
/// paragraph landing in that state must still open as a narrative break,
/// or the previous POV's `prev_tail` leaks across the break (C12).
#[test]
fn pov_change_after_exact_size_flush_keeps_narrative_start() {
    // Each paragraph exceeds `target` on its own, so every paragraph is
    // flushed by the !has_prose size path — the first B paragraph arrives
    // with an empty current chunk.
    let a = "俺は校庭を歩いた。".repeat(75);
    let b = "私は図書館で本を読んだ。".repeat(56);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 600, 1000);
    assert_eq!(
        chunks.len(),
        10,
        "one oversized paragraph per chunk: {chunks:?}"
    );
    assert_eq!(
        chunks[6].start,
        ChunkStart::NarrativeBreak(NarrativeSignal::PovChange),
        "POV change after an exact size flush must not degrade to Continuation"
    );
    assert!(chunks[6].text.starts_with("私"));
    assert!(
        chunks[..6]
            .iter()
            .all(|c| c.start == ChunkStart::Continuation),
        "same-POV paragraphs stay continuations: {chunks:?}"
    );
}

/// The POV-signal chunk carries its start kind; packing and indices are
/// otherwise the plain size-driven ones (no re-indexing, C2).
#[test]
fn pov_change_chunk_start_is_narrative_break() {
    let a = "俺は校庭を歩いた。".repeat(32);
    let b = "私は図書館で本を読んだ。".repeat(32);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 1000, 1000);
    assert_eq!(chunks[0].start, ChunkStart::Continuation);
    assert!(
        chunks.iter().any(
            |c| c.start == ChunkStart::NarrativeBreak(NarrativeSignal::PovChange)
                && c.text.starts_with("私")
        ),
        "a pov_change chunk must head with the new narrator: {chunks:?}"
    );
    assert!(
        chunks.iter().all(|c| c.est_tokens <= 1000),
        "hard cap stays binding under narrative signals: {chunks:?}"
    );
    let indices: Vec<usize> = chunks.iter().map(|c| c.index).collect();
    assert_eq!(indices, (0..chunks.len()).collect::<Vec<_>>());
}

/// First-person pronouns inside quotes belong to the quoted speaker: a
/// dialogue paragraph must not read as a narrator change.
#[test]
fn quoted_first_person_is_not_a_pov_change() {
    let a = "俺は校庭を歩いた。".repeat(32);
    let b = "「私は行く」と彼女は笑った。俺は頷いた。".repeat(24);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 1000, 1000);
    assert!(
        !chunks
            .iter()
            .any(|c| c.start == ChunkStart::NarrativeBreak(NarrativeSignal::PovChange)),
        "quoted 私 must not split as POV change: {chunks:?}"
    );
}

/// Anti-fragmentation wins over narrative signals in a short chapter, just
/// like scene dividers (existing shape rule unchanged).
#[test]
fn short_chapter_pov_change_stays_one_chunk() {
    let md = "俺は校庭を歩いた。\n\n私は図書館で本を読んだ。";
    let chunks = chunk_chapter(md, 1000, 1000);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].start, ChunkStart::Continuation);
}

/// Explicit attribution to a new speaker after narration opens a fresh chunk.
#[test]
fn speaker_change_starts_a_new_chunk() {
    let a = "ユズキは言った。「行こう。」庭の花が咲いていた。".repeat(12);
    let b = "「待って。」ヒカリは答えた。風が雲を運んでいた。".repeat(12);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 1000, 1000);
    assert!(
        chunks.iter().any(|c| c.start
            == ChunkStart::NarrativeBreak(NarrativeSignal::SpeakerChange)
            && c.text.starts_with("「待って。」ヒカリ")),
        "speaker change must head a new chunk: {chunks:?}"
    );
    assert!(
        !chunks
            .iter()
            .any(|c| c.text.contains("ユズキ") && c.text.contains("ヒカリ")),
        "attribution change must not share a chunk: {chunks:?}"
    );
}

/// A paragraph-initial time/place transition opener opens a fresh chunk.
#[test]
fn location_transition_starts_a_new_chunk() {
    let a = "校庭の花が咲いていた。".repeat(40);
    let b = "翌日、図書館で新しい本を開いた。".repeat(40);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 1000, 1000);
    assert!(
        chunks.iter().any(|c| {
            c.start == ChunkStart::NarrativeBreak(NarrativeSignal::LocationChange)
                && c.text.starts_with("翌日")
        }),
        "transition opener must head a new chunk: {chunks:?}"
    );
}

/// Structural breaks keep their existing semantics and now also report
/// themselves in `start`.
#[test]
fn structural_break_chunk_start_is_reported() {
    let a = "前の場面。".repeat(160);
    let b = "次の場面。".repeat(160);
    let md = format!(
        "{a}\n\n{a}\n\n{a}\n\n{a}\n\n---\n\n{b}\n\n{b}\n\n{b}\n\n{b}",
        a = a,
        b = b
    );
    let chunks = chunk_chapter(&md, 10, 100_000);
    assert_eq!(chunks[0].start, ChunkStart::Continuation);
    assert!(
        chunks
            .iter()
            .any(|c| c.start == ChunkStart::StructuralBreak && c.text.starts_with("---")),
        "divider chunk must report StructuralBreak: {chunks:?}"
    );
}

#[test]
fn divider_glyph_detection() {
    assert!(is_scene_divider("---"));
    assert!(is_scene_divider("＊"));
    assert!(is_scene_divider("* * *"));
    assert!(is_scene_divider("◇◇◇"));
    assert!(!is_scene_divider("*"), "lone asterisk is not a divider");
    assert!(!is_scene_divider("ひかり"));
}

/// The real-corpus scene break — a `＊` flanked by `---` spacers — is ONE
/// boundary: the markers ride at the head of the next chunk, never forming
/// their own marker-only chunks.
#[test]
fn run_of_dividers_is_a_single_boundary() {
    // Four prose paragraphs (~960 tokens each) around a divider run: above
    // the short-chapter rule, so the divider run still acts as a boundary.
    let a = "前の場面。".repeat(160);
    let b = "次の場面。".repeat(160);
    let c = "続きの場面。".repeat(160);
    let d = "最後の場面。".repeat(160);
    let md = format!("{a}\n\n---\n\n＊\n\n---\n\n{b}\n\n{c}\n\n{d}");
    let chunks = chunk_chapter(&md, 10, 100_000);
    assert_eq!(chunks.len(), 4, "expected [a][markers+b][c][d]");
    assert_eq!(chunks[0].text, a);
    // All three markers lead the second chunk, ahead of its prose.
    assert!(chunks[1].text.starts_with("---\n\n＊\n\n---"));
    assert!(chunks[1].text.contains(&b));
}

/// A standalone illustration is a section boundary too — and isn't emitted as a
/// prose-less chunk of its own.
#[test]
fn standalone_image_starts_a_new_chunk() {
    // Seven paragraphs (~960 tokens of prose each) around an illustration:
    // above the short-chapter rule, so it still acts as a boundary.
    let a1 = "前の場面。".repeat(160);
    let a2 = "後の場面。".repeat(160);
    let b = "次の場面。".repeat(160);
    let md = format!(
        "{a1}\n\n{a2}\n\n![Illustration](../../images/i-021.jpg)\n\n{b}\n\n{b}\n\n{b}\n\n{b}"
    );
    let chunks = chunk_chapter(&md, 10, 100_000);
    assert!(chunks.len() > 1);
    assert_eq!(chunks[0].text, a1);
    assert!(chunks[1].text.contains(&a2));
    let img_chunk = chunks
        .iter()
        .find(|c| c.text.contains("![Illustration]"))
        .expect("image chunk");
    assert!(img_chunk.text.starts_with("![Illustration]"));
    assert!(img_chunk.text.contains(&b));
    assert!(is_standalone_image("![x](a.jpg)"));
    assert!(!is_standalone_image("text ![x](a.jpg) more"));
}

/// A chapter ending on a divider keeps the marker (attached to the last chunk),
/// never a trailing prose-less chunk.
#[test]
fn trailing_divider_attaches_to_last_chunk() {
    let md = "最後の場面。\n\n---";
    let chunks = chunk_chapter(md, 1000, 2000);
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].text.contains("最後の場面。"));
    assert!(chunks[0].text.trim_end().ends_with("---"));
}

/// Normal punctuated prose chunks on sentence boundaries and stays within the cap.
#[test]
fn punctuated_prose_stays_within_cap() {
    // One paragraph is ~720 tokens; seven of them keep the chapter above
    // the short-chapter rule (≤2200 tokens or ≤6 paragraphs stay whole)
    // so sentence splitting applies.
    let para = "これは文です。".repeat(80);
    let md = [para.as_str(); 7].join("\n\n");
    let chunks = chunk_chapter(&md, 100, 120);
    assert!(!chunks.is_empty());
    for c in &chunks {
        assert!(c.est_tokens <= 120, "chunk over cap: {}", c.est_tokens);
    }
}

/// Anti-fragmentation: three short paragraphs (~200 tokens, no dividers) are
/// one API roundtrip, not three.
#[test]
fn short_chapter_without_dividers_is_one_chunk() {
    let para = "これは短い段落です。".repeat(6);
    let md = format!("{para}\n\n{para}\n\n{para}");
    let chunks = chunk_chapter(&md, 1800, 2500);
    assert_eq!(chunks.len(), 1, "short chapter must stay whole");
}

/// Scene markers ride along inside the single chunk while the whole chapter
/// fits within `target`.
#[test]
fn short_chapter_with_dividers_stays_one_chunk() {
    let md = "最初の場面。\n\n＊\n\n真ん中の場面。\n\n＊\n\n最後の場面。";
    let chunks = chunk_chapter(md, 1800, 2500);
    assert_eq!(chunks.len(), 1, "mini chapter must not become 3 roundtrips");
    assert!(chunks[0].text.contains("＊"));
    assert!(chunks[0].text.contains("最初の場面。"));
    assert!(chunks[0].text.contains("最後の場面。"));
}

/// Without any structural break even a chapter between `target` and
/// `hard_cap` stays whole.
#[test]
fn chapter_between_target_and_cap_without_breaks_is_one_chunk() {
    let para = "これは文です。".repeat(50);
    let md = [para.as_str(); 7].join("\n\n");
    let total: usize = md
        .split("\n\n")
        .map(crate::agents::tokenize::estimate_tokens)
        .sum();
    assert!(total > 2500 && total <= 3400, "fixture sanity: {total}");
    let chunks = chunk_chapter(&md, 2500, 3400);
    assert_eq!(chunks.len(), 1);
}

/// Pass-1 shape rule: ≤2200 estimated tokens (capped by `hard_cap`) or ≤6
/// paragraphs within the cap always yield exactly one chunk — dividers and
/// tiny `target` values must not split a short chapter into extra API
/// roundtrips. Above the cap the shape rule stops applying: the chapter
/// packs under `hard_cap` instead of riding out as one oversized chunk.
#[test]
fn short_chapter_never_splits() {
    // Token arm: 9 paragraphs but ~64 tokens with a divider in the middle.
    // The fixture's cap (50) sits below its total, so the ≤2200 arm is
    // capped by it and the chapter packs into several chunks, none over.
    let tiny = ["短い文です。"; 4].join("\n\n");
    let md = format!("{tiny}\n\n---\n\n{tiny}");
    let total: usize = md
        .split("\n\n")
        .map(crate::agents::tokenize::estimate_tokens)
        .sum();
    assert!(total <= 2200, "fixture sanity: {total}");
    assert!(total > 50, "fixture sanity: total must exceed the cap");
    let chunks = chunk_chapter(&md, 10, 50);
    assert!(chunks.len() > 1, "over-cap chapter must pack, got 1 chunk");
    assert!(
        chunks.iter().all(|c| c.est_tokens <= 50),
        "no chunk may exceed hard_cap: {:?}",
        chunks.iter().map(|c| c.est_tokens).collect::<Vec<_>>()
    );
    assert!(chunks.iter().any(|c| c.text.contains("---")));

    // Paragraph arm: 3 paragraphs over 2200 tokens with a divider, but the
    // whole chapter is under a generous cap, so it stays one chunk.
    let big = "あ".repeat(1200);
    let md = format!("{big}\n\n---\n\n{big}");
    let total: usize = md
        .split("\n\n")
        .map(crate::agents::tokenize::estimate_tokens)
        .sum();
    assert!(total > 2200, "fixture sanity: {total}");
    let chunks = chunk_chapter(&md, 10, 100_000);
    assert_eq!(
        chunks.len(),
        1,
        "≤6 paragraphs under the cap stay one chunk"
    );
}

/// The wall-of-text case the shape rule used to wave through: 5 paragraphs
/// (~1,500 tokens each) are ≤6 paragraphs, but at ~7,500 tokens total they
/// far exceed the default hard_cap (3400) — they must pack into several
/// chunks, none over the cap, instead of one oversized roundtrip.
#[test]
fn giant_paragraphs_over_cap_pack_under_cap() {
    let big = "あ".repeat(1500);
    let md = [big.as_str(); 5].join("\n\n");
    let chunks = chunk_chapter(&md, 2500, 3400);
    assert!(chunks.len() > 1, "over-cap chapter must split: {chunks:?}");
    assert!(
        chunks.iter().all(|c| c.est_tokens <= 3400),
        "no chunk may exceed hard_cap: {:?}",
        chunks.iter().map(|c| c.est_tokens).collect::<Vec<_>>()
    );
}

/// ASCII '.' inside decimals and abbreviations must not end a sentence;
/// a real sentence-final '.' still does.
#[test]
fn decimal_and_abbreviation_dots_do_not_split_sentences() {
    let got: Vec<String> = split_into_sentences(
        "Mr. Smith paid 3.5 dollars. He left.",
        &profile_for(&LanguageCode::EN),
    )
    .iter()
    .map(|s| s.trim().to_string())
    .collect();
    assert_eq!(got, ["Mr. Smith paid 3.5 dollars.", "He left."]);
}

/// U10/S1: German profile terminators/closers split German prose and keep
/// „…“ dialogue (with nested ‚…‘) intact as sentence spans.
#[test]
fn de_profile_splits_on_german_ends_and_keeps_quotes() {
    let de = profile_for(&LanguageCode::DE);
    let got: Vec<String> = split_into_sentences(
        "Er sagte: „Komm her!“ Sie lächelte. ‚Genau so.‘ nickte er.",
        &de,
    )
    .iter()
    .map(|s| s.trim().to_string())
    .collect();
    assert_eq!(
        got,
        [
            "Er sagte: „Komm her!“",
            "Sie lächelte.",
            "‚Genau so.‘",
            "nickte er."
        ]
    );
}

/// U10/S1: EN abbreviations come from the EN profile data (`dr`), so a
/// `Dr.` title never ends a sentence under the English profile.
#[test]
fn en_profile_dr_abbreviation_does_not_split() {
    let got: Vec<String> = split_into_sentences(
        "Dr. Weber paid 3.5 dollars. He left.",
        &profile_for(&LanguageCode::EN),
    )
    .iter()
    .map(|s| s.trim().to_string())
    .collect();
    assert_eq!(got, ["Dr. Weber paid 3.5 dollars.", "He left."]);
}

/// U10/S1: the Japanese profile keeps the former global JP terminator
/// behaviour (。！？… all end sentences).
#[test]
fn ja_profile_splits_on_japanese_terminators() {
    let got: Vec<String> = split_into_sentences(
        "これは文です。次の文です！大丈夫？はい…",
        &profile_for(&LanguageCode::JA),
    )
    .iter()
    .map(|s| s.trim().to_string())
    .collect();
    assert_eq!(got, ["これは文です。", "次の文です！", "大丈夫？", "はい…"]);
}

/// U10/S1: chunking a German chapter under the DE profile keeps quoted
/// dialogue whole inside a chunk while packing to the cap.
#[test]
fn de_profile_chunk_keeps_dialogue_intact() {
    let para = "Er sagte: „Komm her, schnell!“ und sie lächelte freundlich. ".repeat(30);
    let md = [para.as_str(); 7].join("\n\n");
    let chunks = chunk_chapter_with_profile(&md, 100, 120, &profile_for(&LanguageCode::DE));
    assert!(chunks.len() > 1, "must pack into several chunks");
    assert!(
        chunks
            .iter()
            .any(|c| c.text.contains("„Komm her, schnell!“")),
        "dialogue span must stay intact: {chunks:?}"
    );
    assert!(
        chunks.iter().all(|c| c.est_tokens <= 120),
        "hard cap stays binding: {chunks:?}"
    );
}

/// U10/S2: a Korean chapter under the KO profile weighs Hangul at the
/// corrected 0.65 tok/char (100 syllables = 65 tokens, not the former
/// flat 0.30 = 31), while JP/EN/DE budgets stay unchanged.
#[test]
fn ko_profile_weighs_hangul_at_corrected_weight() {
    let text = "가".repeat(100);
    let chunks = chunk_chapter_with_profile(&text, 1000, 1000, &profile_for(&LanguageCode::KO));
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].est_tokens, 65);
    let ja = chunk_chapter_with_profile("あ", 1000, 1000, &profile_for(&LanguageCode::JA));
    assert_eq!(ja[0].est_tokens, 2); // ceil(1.05): CJK weight unchanged
}

/// U10/S3: a German long compound word is never cut mid-word by the
/// hard fallback, even when the word alone exceeds the cap — the whole
/// word rides over the cap (like a protected atom) instead.
#[test]
fn de_long_compound_is_never_split_mid_word() {
    let compound = "Donaudampfschifffahrtsgesellschaftskapitän";
    let s = format!("{compound} und einige weitere Worte folgen hier ganz ohne Satzzeichen");
    let pieces = break_plain_capped(&s, 10, &profile_for(&LanguageCode::DE));
    assert!(
        pieces.iter().any(|p| p.contains(compound)),
        "compound must stay intact: {pieces:?}"
    );
    assert!(pieces.len() > 1, "text must still be broken up: {pieces:?}");
    let words: Vec<&str> = s.split_whitespace().collect();
    for piece in &pieces {
        for tok in piece.split_whitespace() {
            assert!(
                words.contains(&tok),
                "piece token is a word fragment: {tok}"
            );
        }
    }
}

/// U10/S3: Thai (no inter-word spaces) splits at phrase spaces and at
/// profile terminators only — never inside a phrase; an over-cap phrase
/// rides whole.
#[test]
fn th_splits_at_phrase_spaces_and_terminators_only() {
    let th = profile_for(&LanguageCode::TH);
    let got: Vec<String> = split_into_sentences("สวัสดีชาวโลก. นี่คือประโยค. จบแล้ว", &th)
        .iter()
        .map(|s| s.trim().to_string())
        .collect();
    assert_eq!(got, ["สวัสดีชาวโลก.", "นี่คือประโยค.", "จบแล้ว"]);

    let s = "สวัสดีชาวโลก นี่คือประโยคทดสอบที่ยาวมาก จบแล้ว";
    let pieces = break_plain_capped(s, 10, &th);
    assert!(pieces.len() > 1, "must break at phrase spaces: {pieces:?}");
    for phrase in ["สวัสดีชาวโลก", "นี่คือประโยคทดสอบที่ยาวมาก", "จบแล้ว"]
    {
        assert!(
            pieces.iter().any(|p| p.contains(phrase)),
            "phrase split mid-word: {phrase} in {pieces:?}"
        );
    }
}

/// U10/S3: Korean hard fallback splits at spaces between eojeol, never
/// inside a word.
#[test]
fn ko_hard_split_never_cuts_a_word() {
    let s = "안녕하세요 세상입니다 감사합니다 잘 부탁드립니다";
    let pieces = break_plain_capped(s, 4, &profile_for(&LanguageCode::KO));
    let words: Vec<&str> = s.split_whitespace().collect();
    assert!(pieces.len() > 1, "must break at spaces: {pieces:?}");
    for piece in &pieces {
        for tok in piece.split_whitespace() {
            assert!(
                words.contains(&tok),
                "piece token is a word fragment: {tok}"
            );
        }
    }
}

/// U10/S4: a paragraph-initial transition opener from the EN profile
/// (`Meanwhile,`) opens a fresh chunk under the English profile.
#[test]
fn en_profile_transition_starts_a_new_chunk() {
    let a = "The courtyard flowers were blooming in the sun. ".repeat(30);
    let b = "Meanwhile, the library opened its doors for the day. ".repeat(30);
    let md = format!("{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}");
    let chunks = chunk_chapter_with_profile(&md, 1000, 1000, &profile_for(&LanguageCode::EN));
    assert!(
        chunks.iter().any(|c| c.start
            == ChunkStart::NarrativeBreak(NarrativeSignal::LocationChange)
            && c.text.starts_with("Meanwhile")),
        "transition opener must head a new chunk: {chunks:?}"
    );
}

/// U10/S4: EN speech attribution (`X said`) from the profile's verb list
/// opens a fresh chunk when the subject changes.
#[test]
fn en_profile_speaker_change_starts_a_new_chunk() {
    let a = "Mara said the gate was open. Birds sang outside. ".repeat(20);
    let b = "The gate closed loudly. Jonas said nothing at first. ".repeat(20);
    let md = format!("{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}");
    let chunks = chunk_chapter_with_profile(&md, 1000, 1000, &profile_for(&LanguageCode::EN));
    assert!(
        chunks
            .iter()
            .any(|c| c.start == ChunkStart::NarrativeBreak(NarrativeSignal::SpeakerChange)),
        "speaker change must head a new chunk: {chunks:?}"
    );
}

/// U10/S4: the generic (Arabic) profile carries no lexical signal lists,
/// so even transition-style openers and quote-led turns stay plain
/// continuations — neutral behaviour, no crash.
#[test]
fn generic_ar_profile_has_no_lexical_signals() {
    let ar = profile_for(&LanguageCode::new("ar").unwrap());
    assert!(!ar.has_dedicated);
    let a = "كانت الحديقة هادئة في ضوء الصباح. ".repeat(30);
    let b = "«وفي تلك الأثناء» فتحت المكتبة أبوابها لليوم. ".repeat(30);
    let md = format!("{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}");
    let chunks = chunk_chapter_with_profile(&md, 1000, 1000, &ar);
    assert!(chunks.len() > 1, "must pack by size: {chunks:?}");
    assert!(
        chunks.iter().all(|c| c.start == ChunkStart::Continuation),
        "generic profile must not fire lexical signals: {chunks:?}"
    );
}

/// U10/S4: the DE profile's lexical signal lists are empty, so German
/// transition-style openers and quoted first person stay continuations
/// (JP/EN pattern behaviour is unchanged — see the JP/EN tests above).
#[test]
fn de_profile_has_no_lexical_signals() {
    let a = "Er lächelte. „Ich komme gleich nach Hause“, sagte er. ".repeat(25);
    let b = "Am nächsten Morgen öffnete der Laden seine Türen. ".repeat(25);
    let md = format!("{a}\n\n{a}\n\n{a}\n\n{a}\n\n{a}\n\n{b}\n\n{b}\n\n{b}\n\n{b}\n\n{b}");
    let chunks = chunk_chapter_with_profile(&md, 1000, 1000, &profile_for(&LanguageCode::DE));
    assert!(chunks.len() > 1, "must pack by size: {chunks:?}");
    assert!(
        chunks.iter().all(|c| c.start == ChunkStart::Continuation),
        "DE profile must not fire lexical signals: {chunks:?}"
    );
}
