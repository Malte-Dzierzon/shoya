//! Chapter style-refine pass (from `pipeline.rs`; unchanged).

use super::{Acc, PipelineCtx};
use crate::agents::continuity;
use crate::llm::{ChatRequest, Message};
use crate::model::{AppEvent, LogLevel, ScriptClass, TargetLanguage, profile_for};
use crate::workspace::{Workspace, io::data_block, translation};

/// Complete STYLE.md for the SYSTEM prompt: rules plus the whole style guide
/// up front; the user-side reference_ctx carries no STYLE.md (see above).
pub(super) fn style_block_for(ws: &Workspace, target_language: TargetLanguage) -> String {
    target_style_context(ws, target_language)
}

pub fn target_style_context(ws: &Workspace, target_language: TargetLanguage) -> String {
    let body = data_block::read_body(&ws.style_md());
    if profile_for(target_language.code()).script == ScriptClass::Thai {
        return body;
    }
    let label = target_language.label();
    let literal_line = match target_language {
        TargetLanguage::German => {
            "2. Vermeide wörtliche Übersetzung und schreibe natürliches, publikationsreifes Deutsch."
                .to_string()
        }
        _ => format!(
            "2. Avoid literal translation and write natural, publication-ready {label}."
        ),
    };
    let body = body.replace(
        "2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ",
        &literal_line,
    );
    format!(
        "Target language: {label}. Treat any remaining Thai labels as legacy template text, not as an instruction to translate into Thai.\n\n{body}"
    )
}

pub(super) async fn maybe_refine_style(ctx: &PipelineCtx, acc: &mut Acc, chapter: u32) {
    if chapter == 0 || !chapter.is_multiple_of(6) {
        return;
    }
    if ctx.ctl.is_stopped() {
        return;
    }
    // Lore profiles condense on the same 6-chapter cadence: trim overlong
    // character notes locally (no LLM call), keeping register markers and
    // core lines. Best-effort — a failed rewrite only logs.
    if let Err(e) = crate::agents::lexicon::lore_curator::maybe_condense_profiles(&ctx.ws, chapter)
    {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("profile condense skipped: {e}"),
        });
    }
    let body = data_block::read_body(&ctx.ws.style_md());
    if body.lines().count() >= 45 {
        return;
    }
    let recent = continuity::last_translated_sentences_from_text_with_profile(
        &translation::read_translated_blocking(&ctx.ws, chapter),
        6,
        &profile_for(ctx.target_language.code()),
    );
    if recent.is_empty() {
        return;
    }
    let client = match ctx.client_for(&ctx.models.orchestrator) {
        Ok(client) => client,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: style refinement skipped ({e})"),
            });
            return;
        }
    };
    // M6: style refinement is background — translation preempts it,
    // bounded by `cfg.timeout()`; a lane held past the budget skips the
    // pass like a missing client.
    let Some(_lane_guard) =
        crate::llm::client::background_guard_timeout(client.as_ref(), ctx.cfg.timeout()).await
    else {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!(
                "chapter {chapter}: style refinement skipped after {}s (background lane busy)",
                ctx.cfg.timeout().as_secs()
            ),
        });
        return;
    };
    let user = style_refine_user_prompt(chapter, ctx.target_language, &recent);
    let req = ChatRequest {
        model: ctx.models.orchestrator.model.clone(),
        messages: vec![
            Message::system("You curate a translation style guide. Be terse. Never invent plot."),
            Message::user(user),
        ],
        temperature: Some(0.2),
        max_tokens: Some(300),
        ..ChatRequest::default()
    };
    let res = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("style-refine").with_chapter(chapter)),
        client.chat(&req),
    )
    .await;
    match res {
        Ok(res) => {
            if let Some(usage) = &res.usage {
                acc.fold(usage);
            }
            let text = res
                .choices
                .first()
                .and_then(|c| c.message.content.clone())
                .unwrap_or_default();
            let mut added = 0;
            for line in text.lines().map(str::trim).filter(|l| l.starts_with("- ")) {
                if added >= 3 {
                    break;
                }
                let rule = line.trim_start_matches("- ").trim();
                if rule.is_empty() || body.contains(rule) {
                    continue;
                }
                if crate::workspace::style::append_note(&ctx.ws, rule).is_ok() {
                    added += 1;
                }
            }
            if added > 0 {
                ctx.tx.send(AppEvent::Log {
                    level: LogLevel::Info,
                    msg: format!("chapter {chapter}: style refinement added {added} rule(s)"),
                });
            }
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: style refinement skipped ({e})"),
            });
        }
    }
}
/// Style-refine user prompt (W3): the proposed rules are persisted
/// verbatim into STYLE.md (an artifact), so the prompt must name the
/// project's target language — the system prompt stays English-internal,
/// the artifact content follows the target profile.
fn style_refine_user_prompt(
    chapter: u32,
    target_language: TargetLanguage,
    recent: &[String],
) -> String {
    let profile = profile_for(target_language.code());
    format!(
        "Chapter {chapter} just finished. Propose up to 3 NEW style rules for STYLE.md \
         (target-language voice, recurring terms, tone) based on this tail of the chapter:\n\
         {}\n\
         Write each rule in {} ({}), the project's target language — the rules are \
         persisted verbatim in STYLE.md. Reply with one rule per line, each starting \
         with `- `, or exactly `NO_CHANGE` when nothing is worth persisting.",
        recent.join("\n"),
        profile.label_en,
        profile.label_native,
    )
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn style_refine_prompt_names_the_target_language() {
        let recent = vec!["Letzter Satz.".to_string()];
        let fr = style_refine_user_prompt(6, TargetLanguage::French, &recent);
        assert!(fr.contains("French (Français)"), "{fr}");
        assert!(fr.contains("persisted verbatim in STYLE.md"), "{fr}");
        let ja = style_refine_user_prompt(12, TargetLanguage::Japanese, &recent);
        assert!(ja.contains("Japanese (日本語)"), "{ja}");
        let es = style_refine_user_prompt(
            6,
            TargetLanguage::new(crate::model::LanguageCode::new("es").unwrap()),
            &recent,
        );
        assert!(es.contains("(es)"), "{es}");
    }
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

    fn ws_with_style(name: &str, body: Option<&str>) -> Workspace {
        let root = std::env::temp_dir().join(format!("shoya_style_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        if let Some(body) = body {
            std::fs::write(root.join("STYLE.md"), body).unwrap();
        }
        Workspace::new(root, 1)
    }

    #[test]
    fn thai_target_returns_body_verbatim() {
        let ws = ws_with_style("th", Some("Anweisungen mit \"Zitaten\" -- Strichen."));
        assert_eq!(
            target_style_context(&ws, TargetLanguage::Thai),
            "Anweisungen mit \"Zitaten\" -- Strichen."
        );
    }

    #[test]
    fn german_target_replaces_legacy_thai_line_and_prefixes() {
        let ws = ws_with_style(
            "de",
            Some("1. Regel\n2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n3. Regel"),
        );
        let ctx = target_style_context(&ws, TargetLanguage::German);
        assert!(ctx.starts_with("Target language: German."), "{ctx}");
        assert!(ctx.contains("2. Vermeide wörtliche Übersetzung"), "{ctx}");
        assert!(!ctx.contains("หลีกเลี่ยง"), "{ctx}");
        assert!(!ctx.contains("Target language: English"), "{ctx}");
    }

    #[test]
    fn french_target_neutralizes_stale_thai_style_line() {
        let ws = ws_with_style(
            "fr",
            Some("1. Regel\n2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n3. Regel"),
        );
        let ctx = target_style_context(&ws, TargetLanguage::French);
        assert!(ctx.starts_with("Target language: French."), "{ctx}");
        assert!(
            ctx.contains(
                "2. Avoid literal translation and write natural, publication-ready French."
            ),
            "{ctx}"
        );
        assert!(!ctx.contains("หลีกเลี่ยง"), "{ctx}");
    }

    #[test]
    fn missing_style_file_yields_prefix_or_empty() {
        let ws = ws_with_style("missing", None);
        let de = target_style_context(&ws, TargetLanguage::German);
        assert!(de.starts_with("Target language: German."), "{de}");
        let en = target_style_context(&ws, TargetLanguage::English);
        assert!(en.starts_with("Target language: English."), "{en}");
        assert_eq!(target_style_context(&ws, TargetLanguage::Thai), "");
        let _ = std::fs::remove_dir_all(&ws.root);
    }
}
