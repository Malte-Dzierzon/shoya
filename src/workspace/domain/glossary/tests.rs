//! Glossary unit tests (moved verbatim from `glossary.rs`; behavior unchanged).

/// Render the terminology-control blurb for the Translator prompt: one bullet per
/// term with explicit policy semantics (hard lock / preferred / forbidden /
/// context-dependent); empty list → "".
pub fn render_context_blurb(terms: &[GlossaryTerm]) -> String {
    render_context_blurb_for_language(terms, TargetLanguage::Thai)
}

use super::*;
use crate::model::TargetLanguage;

fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "honya_glossary_{tag}_{}_{}",
        std::process::id(),
        stamp
    ));
    std::fs::create_dir_all(&base).unwrap();
    let ws = Workspace::new(base.clone(), 1);
    (base, ws)
}

/// The defect `replace` exists for: `upsert` merges, so clearing a field in
/// the edit form left the old value on disk. Deleting has to be possible.
#[test]
fn replace_clears_what_upsert_would_have_kept() {
    let (base, ws) = temp_ws("replace_clears");
    let seeded = GlossaryTerm {
        jp_term: "鬱ロック".into(),
        translated_term: "อุตสึร็อค".into(),
        gloss: Some("a genre".into()),
        forbidden_translations: vec!["ร็อคเศร้า".into()],
        ..GlossaryTerm::default()
    };
    upsert(&ws, seeded.clone()).unwrap();

    // Merging leaves both behind, however empty the incoming entry is.
    let cleared = GlossaryTerm {
        gloss: None,
        forbidden_translations: Vec::new(),
        ..seeded.clone()
    };
    upsert(&ws, cleared.clone()).unwrap();
    let kept = &load(&ws)[0];
    assert_eq!(kept.gloss.as_deref(), Some("a genre"));
    assert_eq!(kept.forbidden_translations.len(), 1);

    // Replacing means it.
    replace(&ws, cleared).unwrap();
    let after = &load(&ws)[0];
    assert_eq!(after.gloss, None, "a cleared gloss must actually clear");
    assert!(after.forbidden_translations.is_empty());
    assert_eq!(after.translated_term, "อุตสึร็อค", "the rest survives");

    let _ = std::fs::remove_dir_all(&base);
}

/// The metadata-loop guard: the Orchestrator writing the same term three
/// times in slightly different surface forms must update one entry, not
/// insert three.
#[test]
fn upsert_dedupes_case_genitive_plural_and_separators() {
    let (base, ws) = temp_ws("upsert_dedup");
    let entry = |jp: &str| GlossaryTerm {
        jp_term: jp.into(),
        translated_term: "Nachtschwinge".into(),
        ..GlossaryTerm::default()
    };
    for form in [
        "Nighthawk",
        "nighthawks",
        "Night-Hawk",
        "night hawk",
        "NIGHTHAWK",
    ] {
        upsert(&ws, entry(form)).unwrap();
    }
    let terms = load(&ws);
    assert_eq!(terms.len(), 1, "surface variants must merge: {terms:?}");

    let _ = std::fs::remove_dir_all(&base);
}

fn term(
    translated_term: &str,
    policy: Option<TermPolicy>,
    protected: Option<bool>,
) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: "鬱ロック".to_string(),
        translated_term: translated_term.to_string(),
        romaji: Some("Utsu-rokku".to_string()),
        category: Some("concept".to_string()),
        gloss: None,
        policy,
        forbidden_translations: Vec::new(),
        context_rule: None,
        protected,
        do_not_translate: None,
        first_seen_chapter: None,
    }
}

#[test]
fn generated_preferred_term_drops_trailing_original_gloss() {
    let mut generated = term("อุตสึร็อก (Utsu-Rock)", None, None);

    normalize_term_controls(&mut generated);

    assert_eq!(generated.translated_term, "อุตสึร็อก");
}

#[test]
fn legacy_glossary_block_loads_then_rewrites_neutral_keys() {
    let (base, ws) = temp_ws("legacy_block");
    std::fs::write(
        ws.glossary_md(),
        r#"# Glossary

<!-- honya:data
{"terms":[{"jp_term":"魔法","thai_term":"เวทมนตร์","forbidden_thai":["มายากล"]}]}
honya:data -->
"#,
    )
    .unwrap();

    let loaded = load(&ws);
    assert_eq!(loaded[0].translated_term, "เวทมนตร์");
    assert_eq!(loaded[0].forbidden_translations, ["มายากล"]);
    upsert(&ws, loaded[0].clone()).unwrap();

    let rewritten = std::fs::read_to_string(ws.glossary_md()).unwrap();
    assert!(rewritten.contains("\"translated_term\""));
    assert!(rewritten.contains("\"forbidden_translations\""));
    assert!(!rewritten.contains("\"thai_term\""));
    assert!(!rewritten.contains("\"forbidden_thai\""));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_preferred_gloss_is_not_injected_as_story_rendering() {
    let legacy = term("อุตสึร็อก (Utsu-Rock)", Some(TermPolicy::Preferred), None);

    let context = render_context_blurb(&[legacy]);

    assert!(context.contains("PREFERRED | 鬱ロック (Utsu-rokku) → อุตสึร็อก [concept]"));
    assert!(!context.contains("→ อุตสึร็อก (Utsu-Rock)"));
}

#[test]
fn controlled_exact_term_keeps_parenthetical_rendering() {
    let mut locked = term("อุตสึร็อก (Utsu-Rock)", Some(TermPolicy::HardLocked), None);

    normalize_term_controls(&mut locked);

    assert_eq!(locked.translated_term, "อุตสึร็อก (Utsu-Rock)");
    assert!(render_context_blurb(&[locked]).contains("→ อุตสึร็อก (Utsu-Rock)"));
}

#[test]
fn german_blurb_uses_german_wording_with_hard_locked_row() {
    let locked = term("Elena Marsh", Some(TermPolicy::HardLocked), Some(true));

    let blurb = render_context_blurb_for_language(&[locked], TargetLanguage::German);

    assert!(blurb.contains("Festgelegte Begriffe"));
    assert!(blurb.contains("HARD_LOCKED | 鬱ロック"));
    assert!(blurb.contains("→ Elena Marsh"));
    assert!(!blurb.contains("Controlled terminology"));
    assert!(!blurb.contains("use the saved form exactly"));
}

#[test]
fn german_blurb_empty_stays_empty() {
    assert!(render_context_blurb_for_language(&[], TargetLanguage::German).is_empty());
}

fn person_term(jp: &str, translated: &str, persona: &str) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: jp.into(),
        translated_term: translated.into(),
        category: Some(persona.into()),
        ..GlossaryTerm::default()
    }
}

/// TEIL 2: one source name shared by two identities keeps two entries and
/// neither register/description overwrites the other — on both the manual
/// (force) and the automatic path.
#[test]
fn compound_key_separates_personas_sharing_one_source() {
    let (base, ws) = temp_ws("compound_persona");
    upsert(&ws, person_term("愚者", "Der Narr", "Klein Moretti")).unwrap();
    upsert(&ws, person_term("愚者", "Der Tor", "Gehrman Sparrow")).unwrap();

    let terms = load(&ws);
    assert_eq!(terms.len(), 2, "same source, different persona: {terms:?}");
    let klein = terms
        .iter()
        .find(|t| t.category.as_deref() == Some("Klein Moretti"))
        .expect("klein entry survives");
    assert_eq!(klein.translated_term, "Der Narr");
    let gehrman = terms
        .iter()
        .find(|t| t.category.as_deref() == Some("Gehrman Sparrow"))
        .expect("gehrman entry survives");
    assert_eq!(gehrman.translated_term, "Der Tor");

    // Automatic path must not merge them either.
    let outcome = upsert_from_orchestrator(
        &ws,
        person_term("愚者", "Der Narr (Anwärter)", "Klein Moretti"),
    )
    .unwrap();
    assert!(
        matches!(
            outcome,
            GlossaryUpsertOutcome::Protected { conflict: true, .. }
        ),
        "renaming an established persona target needs force: {outcome:?}"
    );
    let terms = load(&ws);
    assert_eq!(terms.len(), 2, "conflict keeps both entries: {terms:?}");

    let _ = std::fs::remove_dir_all(&base);
}

/// TEIL 2: overwriting an established German target without force is
/// refused, the entry is kept, and the attempt lands in the sidecar.
#[test]
fn conflict_guard_keeps_established_target_and_logs() {
    let (base, ws) = temp_ws("conflict_overwrite");
    upsert(&ws, person_term("愚者", "Der Narr", "Klein Moretti")).unwrap();

    let outcome =
        upsert_from_orchestrator(&ws, person_term("愚者", "Der Seher", "Klein Moretti")).unwrap();
    let existing = match outcome {
        GlossaryUpsertOutcome::Protected {
            existing,
            conflict: true,
        } => existing,
        other => panic!("expected blocked conflict, got {other:?}"),
    };
    assert_eq!(existing.translated_term, "Der Narr");

    let terms = load(&ws);
    assert_eq!(terms.len(), 1);
    assert_eq!(terms[0].translated_term, "Der Narr", "established wins");

    let logged = conflicts(&ws);
    assert_eq!(logged.len(), 1, "one conflict logged: {logged:?}");
    assert_eq!(logged[0].kind, GlossaryConflictKind::TargetOverwrite);
    assert_eq!(logged[0].established, "Der Narr");
    assert_eq!(logged[0].attempted, "Der Seher");
    assert!(conflicts_path(&ws).exists(), "sidecar file written");

    // Explicit force renames (human/coherence override path).
    let forced =
        upsert_with_options(&ws, person_term("愚者", "Der Seher", "Klein Moretti"), true).unwrap();
    assert!(
        matches!(forced, GlossaryUpsertOutcome::Updated),
        "force overwrites: {forced:?}"
    );
    assert_eq!(load(&ws)[0].translated_term, "Der Seher");

    let _ = std::fs::remove_dir_all(&base);
}

/// TEIL 2: a new source name may not steal the German name of a different
/// figure/faction; the insert is blocked and logged.
#[test]
fn conflict_guard_blocks_new_source_stealing_german_name() {
    let (base, ws) = temp_ws("conflict_collision");
    upsert(
        &ws,
        person_term("シャーロック", "Sherlock Moriarty", "Moriarty"),
    )
    .unwrap();

    let outcome =
        upsert_from_orchestrator(&ws, person_term("探偵", "Sherlock Moriarty", "Detective"))
            .unwrap();
    match outcome {
        GlossaryUpsertOutcome::Protected { conflict: true, .. } => {}
        other => panic!("expected TargetCollision, got {other:?}"),
    }

    let terms = load(&ws);
    assert_eq!(terms.len(), 1, "thief insert blocked: {terms:?}");
    assert_eq!(terms[0].jp_term, "シャーロック");
    assert_eq!(conflicts(&ws).len(), 1);
    assert_eq!(
        conflicts(&ws)[0].kind,
        GlossaryConflictKind::TargetCollision
    );

    // Same German name on the SAME compound key is an update path, and a
    // genuinely new name still inserts.
    let fresh =
        upsert_from_orchestrator(&ws, person_term("怪盗", "Der Phantomdieb", "Detective")).unwrap();
    assert!(
        matches!(fresh, GlossaryUpsertOutcome::Inserted),
        "unrelated name still inserts: {fresh:?}"
    );
    assert_eq!(load(&ws).len(), 2);

    let _ = std::fs::remove_dir_all(&base);
}

/// Top-K blurb: only surface-form matches in the chunk reach the prompt,
/// longest source form first (stable for ties), capped at K. Pure filter —
/// stored terms are untouched, Protected or otherwise.
#[test]
fn top_k_blurb_scopes_to_surface_matches_longest_first() {
    let term = |jp: &str| GlossaryTerm {
        jp_term: jp.into(),
        translated_term: "x".into(),
        ..GlossaryTerm::default()
    };
    let roster = vec![
        term("剣"),
        term("聖剣"),
        term("聖剣エクスカリバー"),
        term("王都"), // absent from the chunk → dropped
    ];
    let top = top_k_terms_for_chunk(&roster, "聖剣エクスカリバーが輝く", 2);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].jp_term, "聖剣エクスカリバー");
    assert_eq!(top[1].jp_term, "聖剣");
    assert!(
        !top.iter().any(|t| t.jp_term == "王都"),
        "unmatched terms never reach the prompt"
    );
    // Empty query / empty needle never matches.
    assert!(top_k_terms_for_chunk(&roster, "", 10).is_empty());
    assert!(top_k_terms_for_chunk(&[term("   ")], "剣", 10).is_empty());
}

/// Top-K blurb: prompt-bytes sample — a 30-term roster matching one chunk
/// must shrink the injected blurb (speed) while keeping the matched row
/// (accuracy). Numbers are quoted in PLAN_UPGRADE as the measurable sample.
#[test]
fn top_k_blurb_shrinks_prompt_bytes_keeping_matched_rows() {
    let roster: Vec<GlossaryTerm> = (0..30)
        .map(|i| GlossaryTerm {
            jp_term: format!("用語{i:02}号"),
            translated_term: format!("term{i:02}"),
            ..GlossaryTerm::default()
        })
        .collect();
    let chunk = "用語07号が登場する場面";
    let full = render_context_blurb_for_language(&roster, TargetLanguage::Thai);
    let topk = render_context_blurb_for_language(
        &top_k_terms_for_chunk(&roster, chunk, TOP_K_GLOSSARY_BLURB),
        TargetLanguage::Thai,
    );
    assert!(topk.contains("用語07号"), "the matched row must survive");
    assert!(
        topk.len() < full.len(),
        "Top-K must shrink the blurb: full {}B vs top-k {}B",
        full.len(),
        topk.len()
    );
    println!(
        "prompt-bytes sample: full roster {}B → top-k {}B (30 terms, 1 matched)",
        full.len(),
        topk.len()
    );
}
