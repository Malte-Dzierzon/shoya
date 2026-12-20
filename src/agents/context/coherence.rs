//! Whole-chapter coherence sweep.
//!
//! The per-chunk Reviewer only ever sees one chunk plus a short continuity tail, so
//! it structurally cannot catch drift ACROSS chunks — a self-pronoun that shifts
//! between chunk 2 and chunk 9, a name rendered two ways, a term that drifts. After
//! a chapter's chunks are all written, this runs one pass over the assembled translation to
//! surface those chapter-wide inconsistencies. Findings are recorded as continuity
//! notes (the QA inbox already surfaces warning/conflict notes), never auto-fixed.

use serde::Deserialize;

use crate::agents::prompts::coherence_system;
use crate::agents::prompts::language::{derived_tag, fill, noted_profile_for};
use crate::llm::client::{LlmClient, Result};
use crate::llm::structured::{chat_structured, coherence_schema};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::TargetLanguage;

/// Cap on the assembled translation fed to the sweep; longer chapters are head-truncated and
/// the caller logs that coverage was bounded.
pub const MAX_CHAPTER_CHARS: usize = 24_000;

#[derive(Debug, Clone, Deserialize)]
pub struct CoherenceOut {
    #[serde(default)]
    pub issues: Vec<CoherenceIssue>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CoherenceIssue {
    pub severity: String,
    pub note: String,
    /// Structured fix hint; empty unless one canonical target form is clear.
    #[serde(default)]
    pub resolve_kind: String,
    #[serde(default)]
    pub resolve_jp: String,
    #[serde(default, alias = "resolve_canonical_th")]
    pub resolve_canonical_translation: String,
}

/// Section header/closer/task for the chapter block, from the target
/// profile's texts (U2): DE/FR/generic name their own translation
/// instead of the English block they previously fell through to.
fn coherence_parts(target_language: TargetLanguage) -> (String, String, String) {
    let profile = noted_profile_for(target_language.code());
    let texts = profile.user_texts;
    let tag = derived_tag(texts.coherence_tag, &profile.code, "CHAPTER_");
    let open = fill(
        texts.coherence_header,
        &[("{TARGET}", &*profile.label_en), ("{TAG}", &tag)],
    );
    let close = format!("\n<<END_{tag}>>\n\n");
    (open, close, texts.coherence_task.to_string())
}

/// Run the coherence sweep over one assembled chapter translation. `reference_ctx` is the
/// same glossary/character/style bundle the chunks were translated against, scoped
/// to this chapter.
pub async fn coherence_sweep(
    client: &dyn LlmClient,
    model: &crate::model::AgentModel,
    chapter_translation: &str,
    reference_ctx: &str,
    target_language: TargetLanguage,
    chapter: u32,
) -> Result<(CoherenceOut, Usage, bool)> {
    let trimmed = chapter_translation.trim();
    let truncated = trimmed.chars().count() > MAX_CHAPTER_CHARS;
    let body: String = if truncated {
        trimmed.chars().take(MAX_CHAPTER_CHARS).collect()
    } else {
        trimmed.to_string()
    };

    let mut user = String::new();
    let rctx = reference_ctx.trim();
    if !rctx.is_empty() {
        user.push_str(
            "<<REFERENCE: terminology policies / character pronouns / style for this chapter>>\n",
        );
        user.push_str(rctx);
        user.push_str("\n<<END_REFERENCE>>\n\n");
    }
    let (open, close, task) = coherence_parts(target_language);
    user.push_str(&open);
    user.push_str(&body);
    user.push_str(&close);
    user.push_str(&task);

    let req = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            Message::system(coherence_system(target_language)),
            Message::user(user),
        ],
        temperature: Some(0.0),
        reasoning: model.reasoning_param(),
        ..ChatRequest::default()
    };

    let (out, usage) = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("coherence").with_chapter(chapter)),
        chat_structured::<CoherenceOut>(client, req, "coherence_result", coherence_schema(), 1),
    )
    .await?;
    Ok((out, usage, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coherence_accepts_legacy_resolution_field() {
        let out: CoherenceOut = serde_json::from_value(serde_json::json!({
            "issues": [{
                "severity": "warning",
                "note": "name drift",
                "resolve_canonical_th": "ริน"
            }]
        }))
        .unwrap();

        assert_eq!(out.issues[0].resolve_canonical_translation, "ริน");
    }

    /// TH/EN headers byte-identical to the pre-renderer builders; DE/FR
    /// and generic codes name their own chapter block (U2, P1 analog).
    #[test]
    fn coherence_headers_name_actual_target() {
        let (open, close, task) = coherence_parts(TargetLanguage::Thai);
        assert_eq!(
            open,
            "<<CHAPTER_TRANSLATION: the fully-assembled Thai translation of this chapter>>\n"
        );
        assert_eq!(close, "\n<<END_CHAPTER_TRANSLATION>>\n\n");
        assert_eq!(
            task,
            "Audit this chapter for cross-chunk inconsistencies and return coherence_result."
        );

        let (open, close, task) = coherence_parts(TargetLanguage::English);
        assert_eq!(
            open,
            "<<CHAPTER_EN: the fully assembled English translation of this chapter>>\n"
        );
        assert_eq!(close, "\n<<END_CHAPTER_EN>>\n\n");
        assert_eq!(
            task,
            "Audit only cross-chunk inconsistencies and return coherence_result."
        );

        for (target, tag, label) in [
            (TargetLanguage::German, "CHAPTER_DE", "German"),
            (TargetLanguage::French, "CHAPTER_FR", "French"),
        ] {
            let (open, close, _) = coherence_parts(target);
            assert!(
                open.contains(tag) && open.contains(label),
                "{target:?}: {open}"
            );
            assert!(close.contains(tag), "{target:?}: {close}");
            assert!(
                !open.contains("CHAPTER_EN") && !open.contains("English"),
                "{open}"
            );
        }

        let generic = TargetLanguage::new(crate::model::LanguageCode::new("xx").unwrap());
        let (open, close, _) = coherence_parts(generic);
        assert!(
            open.contains("CHAPTER_XX") && open.contains("xx translation"),
            "{open}"
        );
        assert!(close.contains("CHAPTER_XX"), "{close}");
    }
}
