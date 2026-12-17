//! Reviewer user-message builders and the Orchestrator metadata message.

use crate::model::{GlossaryTerm, SourceLanguage, TargetLanguage, TermPolicy, TranslatorOut};
use crate::workspace::glossary;

use super::entity::source_note;

/// Build the Reviewer user message: the raw Japanese source paired with the
/// Translator's target-language output, clearly delimited so the model can diff them.
pub fn build_reviewer_user_for_language(
    target: TargetLanguage,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    match target {
        TargetLanguage::Thai => build_reviewer_user_thai(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
        TargetLanguage::English => build_reviewer_user_english(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
        TargetLanguage::German => build_reviewer_user_german(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
        _ => build_reviewer_user_english(
            source_jp,
            translated,
            reference_ctx,
            audit_findings,
            advisory_findings,
            previous,
        ),
    }
}

/// Source-aware Reviewer user message: the target-language builder plus the
/// source note for non-Japanese sources (see `orchestrator_system_for_source`).
#[allow(clippy::too_many_arguments)]
pub fn build_reviewer_user_for_source(
    target: TargetLanguage,
    source: SourceLanguage,
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = build_reviewer_user_for_language(
        target,
        source_jp,
        translated,
        reference_ctx,
        audit_findings,
        advisory_findings,
        previous,
    );
    if let Some(note) = source_note(source) {
        s.push('\n');
        s.push_str(&note);
    }
    s
}

fn build_reviewer_user_thai(
    source_jp: &str,
    translated: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous_translation: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str("<<REFERENCE: terminology policies / character pronouns / style to enforce>>\n");
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any item above is still true, status MUST be reject and feedback must include the required correction.\n");
        s.push_str("<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristic flags that MAY be false positives — verify each against the source>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("These are hints, not verdicts: a number may be legitimately spelled out in Thai, Thai length varies, and a name may contain the same syllables as a flagged particle. For exact `วะ/ว่ะ`, reject only when it is an ordinary casual particle; do not treat `หว่า/หวา` realization/self-question endings such as `นี่หว่า`, `อะไรหว่า`, `ทำไมหว่า`, `ยังไงหว่า`, or `งั้นเหรอหว่า` as banned `วะ/ว่ะ`. Do not reject `ฉัน` solely because SOURCE uses `俺`; for reciprocal-bond hints, reject only when Thai has actually made the relation one-way or gift-like.\n");
        s.push_str("<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous_translation.is_empty() {
        s.push_str("<<CONTINUITY_TARGET: previous approved Thai, for flow only; must not be repeated in the current translation>>\n");
        for line in previous_translation {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_TARGET>>\n\n");
    }
    s.push_str(&format!(
        "<<SOURCE_JP>>\n{source}\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_TARGET>>\n{translated}\n<<END_TRANSLATION_TARGET>>\n\nCompare the Thai translation against the Japanese source per your verification checklist and return the review_result.",
        source = source_jp.trim_end(),
        translated = translated.trim_end(),
    ));
    s
}

fn build_reviewer_user_english(
    source_jp: &str,
    english: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str(
            "<<REFERENCE: terminology, character voice, names, POV, and style to enforce>>\n",
        );
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any finding remains true, reject and include its correction.\n<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristics to verify against the source, not automatic failures>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("A number may be spelled out and a retained Japanese name may be intentional; reject only when the source confirms a real error.\n<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous.is_empty() {
        s.push_str(
            "<<CONTINUITY_EN: previous approved English for flow only; it must not be repeated>>\n",
        );
        for line in previous {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_EN>>\n\n");
    }
    s.push_str("<<SOURCE_JP>>\n");
    s.push_str(source_jp.trim_end());
    s.push_str("\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_EN>>\n");
    s.push_str(english.trim_end());
    s.push_str("\n<<END_TRANSLATION_EN>>\n\nCompare the English translation with SOURCE and return review_result.");
    s
}

fn build_reviewer_user_german(
    source_jp: &str,
    german: &str,
    reference_ctx: &str,
    audit_findings: &[String],
    advisory_findings: &[String],
    previous: &[String],
) -> String {
    let mut s = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        s.push_str(
            "<<REFERENCE: terminology, character voice, names, Sie/Du forms, POV, and style to enforce>>\n",
        );
        s.push_str(rctx);
        s.push_str("\n<<END_REFERENCE>>\n\n");
    }
    if !audit_findings.is_empty() {
        s.push_str("<<DETERMINISTIC_AUDIT: non-negotiable mechanical findings>>\n");
        for finding in audit_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("If any finding remains true, reject and include its correction.\n<<END_DETERMINISTIC_AUDIT>>\n\n");
    }
    if !advisory_findings.is_empty() {
        s.push_str("<<ADVISORY_CHECKS: heuristics to verify against the source, not automatic failures>>\n");
        for finding in advisory_findings {
            s.push_str("- ");
            s.push_str(finding.trim());
            s.push('\n');
        }
        s.push_str("These are hints, not verdicts: a retained Japanese name may be intentional, a spelled-out number may be legitimate German style, and proper nouns or Protected:yes terms may legitimately stay foreign — including English-looking names. But running prose must be German: reject an almost-entirely-English chunk unless the source confirms it. Do not reject Sie/Du, „…“/‚…‘, or ß/ä/ö/ü themselves; reject only wrong forms.\n");
        s.push_str("<<END_ADVISORY_CHECKS>>\n\n");
    }
    if !previous.is_empty() {
        s.push_str(
            "<<CONTINUITY_DE: previous approved German for flow only; it must not be repeated>>\n",
        );
        for line in previous {
            s.push_str(line.trim());
            s.push('\n');
        }
        s.push_str("<<END_CONTINUITY_DE>>\n\n");
    }
    s.push_str("<<SOURCE_JP>>\n");
    s.push_str(source_jp.trim_end());
    s.push_str("\n<<END_SOURCE_JP>>\n\n<<TRANSLATION_DE>>\n");
    s.push_str(german.trim_end());
    s.push_str("\n<<END_TRANSLATION_DE>>\n\nCompare the German translation with SOURCE and return review_result.");
    s
}

fn format_controlled_term(t: &GlossaryTerm) -> String {
    let dnt = if matches!(t.do_not_translate, Some(true)) {
        "yes"
    } else {
        "no"
    };
    let policy = glossary::effective_policy(t);
    let mut line = format!(
        "- jp_term: {} | policy: {} | translated_term: {} | do_not_translate: {}",
        t.jp_term.trim(),
        format_policy(policy),
        t.translated_term.trim(),
        dnt,
    );
    let forbidden = glossary::forbidden_renderings(t);
    if !forbidden.is_empty() {
        line.push_str(&format!(
            " | forbidden_translations: {}",
            forbidden.join(", ")
        ));
    }
    if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
        line.push_str(&format!(" | context_rule: {}", rule.trim()));
    }
    if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
        line.push_str(&format!(" | category: {}", cat.trim()));
    }
    if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
        line.push_str(&format!(" | note: {}", gloss.trim()));
    }
    line.push('\n');
    line
}

fn format_policy(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "hard_locked",
        TermPolicy::Preferred => "preferred",
        TermPolicy::Forbidden => "forbidden",
        TermPolicy::ContextDependent => "context_dependent",
    }
}

/// Build the Orchestrator metadata-turn user message: a concise listing of the
/// discoveries from the just-approved chunk, instructing the model to persist
/// them with its tools. When there is nothing to record we say so explicitly so
/// a cooperative model simply stops without calling tools.
pub fn build_orchestrator_metadata_msg(
    chapter: u32,
    out: &TranslatorOut,
    controlled_terms: &[GlossaryTerm],
) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "Chapter {chapter} — a chunk was just approved and appended. Persist any new metadata it surfaced using your tools.\n",
    ));

    if !controlled_terms.is_empty() {
        s.push_str(
            "\nControlled terminology (do NOT overwrite automatically; obey the policy values):\n",
        );
        for t in controlled_terms {
            s.push_str(&format_controlled_term(t));
        }
        s.push_str("If a discovery conflicts with a controlled term, record a term conflict instead of changing GLOSSARY.md. Use get_glossary(protected_only=true, query=...) or a policy filter if you need to inspect more rules.\n");
    }

    if out.new_characters.is_empty() && out.new_terms.is_empty() && out.continuity_notes.is_empty()
    {
        s.push_str("\nThe translator reported no new characters, terms, or continuity notes for this chunk. ");
        s.push_str("If nothing else needs recording, you may stop without calling any tools.\n");
        return s;
    }

    if !out.new_characters.is_empty() {
        s.push_str(
            "\nNew characters (call upsert_character for each that is genuinely new or changed; a bare given name and a full name for the same person are ONE entry — use the full name as jp_name with other forms in aliases, and ALWAYS record the bare given name as an alias for a first+surname person (e.g. Klein Moretti → aliases [Klein], Audrey Hall → aliases [Audrey], Dunn Smith → aliases [Dunn]); get_character first, and merge_character to consolidate any duplicates):\n",
        );
        for c in &out.new_characters {
            s.push_str(&format!(
                "- jp_name: {} | translated_name: {} | gender: {} | notes: {}\n",
                c.jp_name, c.translated_name, c.gender, c.notes,
            ));
        }
    }

    if !out.new_terms.is_empty() {
        s.push_str("\nNew terms (call upsert_glossary_term for each that is genuinely new):\n");
        for t in &out.new_terms {
            let policy = t.policy.map(format_policy).unwrap_or("preferred");
            let mut line = format!(
                "- jp_term: {} | translated_term: {} | category: {} | gloss: {} | policy: {}",
                t.jp_term, t.translated_term, t.category, t.gloss, policy,
            );
            if !t.forbidden_translations.is_empty() {
                line.push_str(&format!(
                    " | forbidden_translations: {}",
                    t.forbidden_translations.join(", ")
                ));
            }
            if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
                line.push_str(&format!(" | context_rule: {}", rule.trim()));
            }
            if let Some(dnt) = t.do_not_translate {
                line.push_str(&format!(
                    " | do_not_translate: {}",
                    if dnt { "yes" } else { "no" }
                ));
            }
            line.push('\n');
            s.push_str(&line);
        }
    }

    if !out.continuity_notes.is_empty() {
        s.push_str("\nContinuity notes (call flag_continuity_note for any that matter):\n");
        for n in &out.continuity_notes {
            s.push_str(&format!("- {n}\n"));
        }
    }

    s.push_str(&format!(
        "\nAlso consider calling update_volume_recap (chapter {chapter}) if the running recap or this chapter's summary should advance — at most one recap question per chapter, batched into a single call. When everything is recorded, stop.\n",
    ));
    s.push_str(
        "\nBatching: persist everything this chunk surfaced in a SINGLE turn — issue all upsert/flag calls together, not one per round. Tool results apply sequentially.\n",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orchestrator_metadata_message_includes_protected_locks() {
        let out = TranslatorOut {
            thought_process: Default::default(),
            translated_text: String::new(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        };
        let protected = vec![GlossaryTerm {
            jp_term: "聖剣".to_string(),
            translated_term: "ดาบศักดิ์สิทธิ์".to_string(),
            romaji: None,
            category: Some("item".to_string()),
            gloss: Some("canonical weapon name".to_string()),
            policy: Some(TermPolicy::HardLocked),
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: Some(true),
            do_not_translate: Some(true),
            first_seen_chapter: Some(1),
            ..Default::default()
        }];

        let msg = build_orchestrator_metadata_msg(7, &out, &protected);

        assert!(msg.contains("Controlled terminology"));
        assert!(msg.contains("聖剣"));
        assert!(msg.contains("ดาบศักดิ์สิทธิ์"));
        assert!(msg.contains("do_not_translate: yes"));
        assert!(msg.contains("policy: hard_locked"));
        assert!(msg.contains("record a term conflict"));
    }

    #[test]
    fn english_reviewer_payload_uses_english_markers() {
        let msg = build_reviewer_user_for_language(
            TargetLanguage::English,
            "彼女は笑った。",
            "She laughed.",
            "",
            &[],
            &[],
            &["He looked away.".to_string()],
        );
        assert!(msg.contains("<<CONTINUITY_EN"));
        assert!(msg.contains("<<TRANSLATION_EN>>"));
        assert!(!msg.contains("<<TRANSLATION_TARGET>>"));
    }

    #[test]
    fn german_reviewer_payload_uses_german_markers() {
        let msg = build_reviewer_user_for_language(
            TargetLanguage::German,
            "彼女は笑った。",
            "Sie lachte.",
            "",
            &[],
            &[],
            &["Er sah weg.".to_string()],
        );
        assert!(msg.contains("<<CONTINUITY_DE"));
        assert!(msg.contains("<<TRANSLATION_DE>>"));
        assert!(!msg.contains("<<TRANSLATION_EN>>"));
        assert!(!msg.contains("<<TRANSLATION_TARGET>>"));
    }
}
