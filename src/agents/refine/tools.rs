//! Refine tool dispatch (from refine.rs; unchanged).

use std::path::Path;

use serde_json::json;

use crate::model::{
    AppEvent, Character, ContinuityNote, EventTx, GlossaryTerm, RefineRequest, StyleExample,
    ToolResult,
};
use crate::workspace::{Workspace, characters, glossary, style, translation, volume};

use super::diff::archive_chapter;
use super::tool_args::*;
use super::turns::{emit_plan_update, normalize_plan_steps};

pub async fn dispatch_refine_tool(
    root: &Path,
    default_vol: u32,
    tx: &EventTx,
    name: &str,
    args_json: &str,
) -> ToolResult {
    dispatch_refine_tool_for_owner(root, default_vol, tx, None, name, args_json).await
}

pub(super) async fn dispatch_refine_tool_for_owner(
    root: &Path,
    default_vol: u32,
    tx: &EventTx,
    plan_owner: Option<&str>,
    name: &str,
    args_json: &str,
) -> ToolResult {
    macro_rules! parse {
        ($t:ty) => {
            match serde_json::from_str::<$t>(args_json) {
                Ok(a) => a,
                Err(e) => return ToolResult::err(format!("invalid {name} args: {e}")),
            }
        };
    }
    macro_rules! scan {
        () => {
            match crate::workspace::scan::scan_one_project(root) {
                Some(p) => p,
                None => return ToolResult::err("could not scan the project"),
            }
        };
    }
    let ws = |vol: Option<u32>| Workspace::new(root.to_path_buf(), vol.unwrap_or(default_vol));
    if let Some(result) =
        super::tools_chapter::dispatch_chapter_tool(root, default_vol, tx, name, args_json).await
    {
        return result;
    }

    match name {
        "list_volumes" => {
            let _ = parse!(VolArg); // tolerate {} or stray vol
            let project = scan!();
            let vols: Vec<_> = project
                .volumes
                .iter()
                .map(|v| {
                    json!({
                        "vol": v.number,
                        "label": v.label,
                        "chapters": v.chapters.len(),
                    })
                })
                .collect();
            ToolResult::data(
                format!("{} volume(s)", vols.len()),
                json!({ "volumes": vols }),
            )
        }

        "list_chapters" => {
            let a = parse!(VolArg);
            let vol = a.vol.unwrap_or(default_vol);
            let project = scan!();
            let Some(v) = project.volumes.iter().find(|v| v.number == vol) else {
                return ToolResult::err(format!("volume {vol} not found"));
            };
            let chapters: Vec<_> = v
                .chapters
                .iter()
                .map(|c| {
                    json!({
                        "ch": c.number,
                        "title": c.title,
                        "kind": format!("{:?}", c.kind),
                        "status": format!("{:?}", c.status),
                        "committed_chunks": c.committed_chunks,
                        "total_chunks": c.total_chunks,
                    })
                })
                .collect();
            ToolResult::data(
                format!("vol {vol}: {} chapter(s)", chapters.len()),
                json!({ "vol": vol, "chapters": chapters }),
            )
        }

        "read_chapter" => {
            let a = parse!(ReadChapterArgs);
            let w = ws(a.vol);
            let offset = a.offset.unwrap_or(1).max(1);
            let limit = a.limit.unwrap_or(DEFAULT_LINE_LIMIT).clamp(1, 4000);
            let mut data = serde_json::Map::new();
            if a.include_jp {
                let jp = std::fs::read_to_string(w.raw(a.ch)).unwrap_or_default();
                data.insert("japanese".into(), json!(cap(&jp)));
            }
            if a.include_translation {
                let translated =
                    translation::prose_only(&translation::read_translated(&w, a.ch).await);
                let (numbered, total, to) = numbered_window(&translated, offset, limit);
                data.insert("translation".into(), json!(numbered));
                data.insert("translation_total_lines".into(), json!(total));
                data.insert(
                    "translation_from_line".into(),
                    json!(offset.min(total.max(1))),
                );
                data.insert("translation_to_line".into(), json!(to));
                data.insert("translation_truncated".into(), json!(to < total));
            }
            ToolResult::data(
                format!(
                    "read chapter {} of vol {}",
                    a.ch,
                    a.vol.unwrap_or(default_vol)
                ),
                serde_json::Value::Object(data),
            )
        }

        "grep_chapter" => {
            let a = parse!(GrepChapterArgs);
            let w = ws(a.vol);
            if a.query.is_empty() {
                return ToolResult::err("empty query");
            }
            let side = match a.side.as_deref().unwrap_or("translation") {
                "translation" | "translated" | "th" => "translation",
                "jp" => "jp",
                "both" => "both",
                other => return ToolResult::err(format!("invalid side: {other}")),
            };
            let needle = if a.ignore_case {
                a.query.to_lowercase()
            } else {
                a.query.clone()
            };
            let matches_line = |line: &str| {
                if a.ignore_case {
                    line.to_lowercase().contains(&needle)
                } else {
                    line.contains(&needle)
                }
            };
            let grep = |text: &str| -> Vec<serde_json::Value> {
                text.lines()
                    .enumerate()
                    .filter(|(_, l)| matches_line(l))
                    .take(50)
                    .map(|(i, l)| json!({"line": i + 1, "text": l}))
                    .collect()
            };
            let mut data = serde_json::Map::new();
            if matches!(side, "translation" | "both") {
                let translated =
                    translation::prose_only(&translation::read_translated(&w, a.ch).await);
                data.insert("translation".into(), json!(grep(&translated)));
            }
            if matches!(side, "jp" | "both") {
                let jp = std::fs::read_to_string(w.raw(a.ch)).unwrap_or_default();
                data.insert("japanese".into(), json!(grep(&jp)));
            }
            ToolResult::data(
                format!("grep chapter {}", a.ch),
                serde_json::Value::Object(data),
            )
        }

        "read_meta" => {
            let a = parse!(ReadMetaArgs);
            let w = ws(a.vol);
            let kind = a.kind.as_deref().unwrap_or("all");
            let vd = volume::load(&w);
            let mut data = serde_json::Map::new();
            if matches!(kind, "all" | "style") {
                let style_md = std::fs::read_to_string(w.style_md()).unwrap_or_default();
                let notes = match style_md.find("<!-- honya:data") {
                    Some(i) => style_md[..i].trim().to_string(),
                    None => style_md.trim().to_string(),
                };
                data.insert("style_notes".into(), json!(cap(&notes)));
                data.insert("style_examples".into(), json!(vd.style_examples));
            }
            if matches!(kind, "all" | "recap") {
                data.insert("recap".into(), json!(vd.running_recap));
            }
            if matches!(kind, "all" | "synopsis") {
                data.insert("synopsis_raw".into(), json!(vd.synopsis_raw));
                data.insert("translated_synopsis".into(), json!(vd.translated_synopsis));
            }
            if matches!(kind, "all" | "summaries") {
                data.insert("chapter_summaries".into(), json!(vd.chapters));
            }
            if matches!(kind, "all" | "notes") {
                data.insert("continuity_notes".into(), json!(vd.notes));
            }
            if matches!(kind, "all" | "project") {
                let title = crate::workspace::scan::scan_one_project(root)
                    .map(|p| p.title)
                    .unwrap_or_default();
                data.insert("project_title".into(), json!(title));
            }
            ToolResult::data("metadata", serde_json::Value::Object(data))
        }

        "update_plan" => {
            let a = parse!(UpdatePlanArgs);
            let steps = normalize_plan_steps(a.steps);
            if steps.is_empty() {
                emit_plan_update(tx, plan_owner, steps);
                return ToolResult::ok("plan cleared");
            }
            emit_plan_update(tx, plan_owner, steps.clone());
            let rendered = steps
                .iter()
                .map(|s| {
                    let mark = match s.status {
                        crate::model::PlanStepStatus::Completed => "[x]",
                        crate::model::PlanStepStatus::InProgress => "[~]",
                        crate::model::PlanStepStatus::Pending => "[ ]",
                    };
                    format!("{mark} {}", s.step.trim())
                })
                .collect::<Vec<_>>()
                .join("\n");
            ToolResult::ok(format!("plan updated:\n{rendered}"))
        }

        "read_lexicon" => {
            let a = parse!(ReadLexiconArgs);
            let w = ws(a.vol);
            let kind = a.kind.as_deref().unwrap_or("both");
            let q = a.query.as_deref();
            let mut data = serde_json::Map::new();
            if matches!(kind, "characters" | "both") {
                let chars = characters::get(&w, q, None);
                data.insert("characters".into(), json!(chars));
            }
            if matches!(kind, "glossary" | "both") {
                let terms = glossary::get(&w, q, None, None, false, 0);
                data.insert("glossary".into(), json!(terms));
            }
            ToolResult::data("lexicon", serde_json::Value::Object(data))
        }

        "search_project" => {
            let a = parse!(SearchArgs);
            let project = scan!();
            let needle = a.query.to_lowercase();
            let mut hits = Vec::new();
            'outer: for v in &project.volumes {
                if let Some(only) = a.vol
                    && v.number != only
                {
                    continue;
                }
                let w = Workspace::new(root.to_path_buf(), v.number);
                for c in &v.chapters {
                    let translated =
                        translation::prose_only(&translation::read_translated(&w, c.number).await);
                    // Find AND slice on the SAME (lowercased) string: a byte index
                    // from the lowercased text is not a valid boundary in the original
                    // when lowercasing changes a char's byte length (would panic).
                    let translated_lower = translated.to_lowercase();
                    if let Some(pos) = translated_lower.find(&needle) {
                        let start = translated_lower[..pos]
                            .char_indices()
                            .rev()
                            .nth(40)
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        let snippet: String = translated_lower[start..].chars().take(100).collect();
                        hits.push(json!({"vol": v.number, "ch": c.number, "snippet": snippet}));
                        if hits.len() >= 30 {
                            break 'outer;
                        }
                    }
                }
            }
            ToolResult::data(format!("{} match(es)", hits.len()), json!({ "hits": hits }))
        }

        "upsert_character" => {
            let a = parse!(UpsertCharacterArgs);
            let w = ws(a.vol);
            let id = a.id.clone().unwrap_or_else(|| slugify(&a.jp_name));
            let character = Character {
                id: id.clone(),
                jp_name: a.jp_name.clone(),
                translated_name: a.translated_name.clone(),
                romaji: a.romaji,
                gender: a.gender,
                honorific: a.honorific,
                speech_style: a.speech_style,
                relationships: a.relationships,
                aliases: a.aliases,
                also_called: a.also_called,
                notes: a.notes,
                first_seen_chapter: a.first_seen_chapter,
                ..Default::default()
            };
            match characters::upsert(&w, character) {
                Ok(outcome) => {
                    emit_edit(
                        tx,
                        "character",
                        &format!("{} → {}", a.jp_name, a.translated_name),
                    );
                    let msg = match outcome {
                        characters::CharacterUpsertOutcome::Merged { into_id } => {
                            format!("merged {} into {into_id}", a.translated_name)
                        }
                        characters::CharacterUpsertOutcome::InsertedWithCandidates {
                            id,
                            candidates,
                        } => format!(
                            "saved {} ({id}); possible duplicates: {}",
                            a.translated_name,
                            candidates.join(", ")
                        ),
                        characters::CharacterUpsertOutcome::Inserted => {
                            format!("saved character {} ({id})", a.translated_name)
                        }
                        characters::CharacterUpsertOutcome::SkippedRemoved { id } => format!(
                            "not re-added {} ({id}): previously removed/merged; restore via Lexicon UI if intended",
                            a.translated_name
                        ),
                    };
                    ToolResult::ok(msg)
                }
                Err(e) => ToolResult::err(format!("failed to write character: {e}")),
            }
        }

        "merge_character" => {
            let a = parse!(MergeCharacterArgs);
            let w = ws(a.vol);
            match characters::merge(&w, &a.from_id, &a.into_id) {
                Ok(true) => {
                    emit_edit(
                        tx,
                        "character",
                        &format!("merged {} into {}", a.from_id, a.into_id),
                    );
                    ToolResult::ok(format!("merged {} into {}", a.from_id, a.into_id))
                }
                Ok(false) => ToolResult::ok("nothing to merge".to_string()),
                Err(e) => ToolResult::err(format!("merge failed: {e}")),
            }
        }

        "remove_character" => {
            let a = parse!(RemoveCharacterArgs);
            let w = ws(a.vol);
            match characters::remove(&w, &a.id) {
                Ok(()) => {
                    emit_edit(tx, "character", &format!("removed {}", a.id));
                    ToolResult::ok(format!("removed character {}", a.id))
                }
                Err(e) => ToolResult::err(format!("remove failed: {e}")),
            }
        }

        "upsert_glossary_term" => {
            let a = parse!(UpsertGlossaryArgs);
            let w = ws(a.vol);
            let term = GlossaryTerm {
                jp_term: a.jp_term.clone(),
                translated_term: a.translated_term.clone(),
                romaji: a.romaji,
                category: a.category,
                gloss: a.gloss,
                policy: a.policy,
                forbidden_translations: a.forbidden_translations,
                context_rule: a.context_rule,
                protected: None,
                do_not_translate: a.do_not_translate,
                first_seen_chapter: a.first_seen_chapter,
                ..Default::default()
            };
            // Automatic refine writes respect controlled terminology: Protected
            // targets keep their saved form (conflicts park to the
            // glossary-conflicts.json sidecar inside the call) instead of
            // being silently overwritten.
            match glossary::upsert_from_orchestrator(&w, term) {
                Ok(
                    glossary::GlossaryUpsertOutcome::Inserted
                    | glossary::GlossaryUpsertOutcome::Updated,
                ) => {
                    emit_edit(
                        tx,
                        "glossary",
                        &format!("{} → {}", a.jp_term, a.translated_term),
                    );
                    ToolResult::ok(format!("saved term {} → {}", a.jp_term, a.translated_term))
                }
                Ok(glossary::GlossaryUpsertOutcome::Protected { existing, conflict }) => {
                    let policy = glossary::effective_policy(&existing);
                    ToolResult::data(
                        if conflict {
                            format!(
                                "Term {} is '{}' policy; kept saved form. Flag a term conflict if a different rendering is needed.",
                                existing.jp_term,
                                glossary::policy_label(policy)
                            )
                        } else {
                            format!(
                                "Term {} is '{}' policy; kept saved form.",
                                existing.jp_term,
                                glossary::policy_label(policy)
                            )
                        },
                        json!({
                            "protected": true,
                            "policy": policy,
                            "conflict": conflict,
                            "existing": existing,
                        }),
                    )
                }
                Err(e) => ToolResult::err(format!("failed to write term: {e}")),
            }
        }

        "remove_glossary_term" => {
            let a = parse!(RemoveGlossaryArgs);
            let w = ws(a.vol);
            match glossary::remove(&w, &a.jp_term) {
                Ok(()) => {
                    emit_edit(tx, "glossary", &format!("removed {}", a.jp_term));
                    ToolResult::ok(format!("removed term {}", a.jp_term))
                }
                Err(e) => ToolResult::err(format!("remove failed: {e}")),
            }
        }

        "set_recap" => {
            let a = parse!(SetRecapArgs);
            let w = ws(a.vol);
            finish(
                tx,
                "recap",
                "updated running recap",
                "recap updated",
                "set_recap",
                volume::set_recap(&w, &a.recap),
            )
        }

        "set_chapter_summary" => {
            let a = parse!(SetChapterSummaryArgs);
            let w = ws(a.vol);
            let summary = format!("chapter {}", a.chapter);
            let ok_text = format!("summary set for chapter {}", a.chapter);
            finish(
                tx,
                "summary",
                &summary,
                &ok_text,
                "set_chapter_summary",
                volume::set_chapter_summary(&w, a.chapter, &a.summary),
            )
        }

        "set_synopsis" => {
            let a = parse!(SetSynopsisArgs);
            let w = ws(a.vol);
            let raw = a.raw.unwrap_or_else(|| volume::load(&w).synopsis_raw);
            finish(
                tx,
                "synopsis",
                "updated volume synopsis",
                "synopsis updated",
                "set_synopsis",
                volume::set_synopsis(&w, &raw, &a.translated_synopsis),
            )
        }

        "append_style_note" => {
            let a = parse!(StyleNoteArgs);
            let w = ws(a.vol);
            finish(
                tx,
                "style",
                "appended style note",
                "style note added",
                "append_style_note",
                style::append_note(&w, &a.note),
            )
        }

        "add_style_example" => {
            let a = parse!(StyleExampleArgs);
            let w = ws(a.vol);
            let ex = StyleExample {
                jp: a.jp,
                translated_text: a.translated_text,
                note: a.note,
            };
            finish(
                tx,
                "style",
                "added style example",
                "style example added",
                "add_style_example",
                volume::add_style_examples(&w, vec![ex]),
            )
        }

        "add_continuity_note" => {
            let a = parse!(AddNoteArgs);
            let w = ws(a.vol);
            let summary = format!("{} note", a.severity);
            let note = ContinuityNote {
                chapter: a.chapter,
                severity: a.severity.clone(),
                kind: a.kind.clone(),
                note: a.note.clone(),
            };
            finish(
                tx,
                "continuity",
                &summary,
                "continuity note recorded",
                "add_continuity_note",
                volume::add_note(&w, note),
            )
        }

        "list_flagged_chunks" => {
            let a = parse!(ListFlaggedArgs);
            let project = scan!();
            // A bare `ch` scopes to the active volume; an explicit `vol` always wins.
            let only_vol = a.vol.or(a.ch.map(|_| default_vol));
            let mut out = Vec::new();
            let mut total = 0usize;
            for v in &project.volumes {
                if let Some(only) = only_vol
                    && v.number != only
                {
                    continue;
                }
                let w = Workspace::new(root.to_path_buf(), v.number);
                for c in &v.chapters {
                    if let Some(only) = a.ch
                        && c.number != only
                    {
                        continue;
                    }
                    let content = translation::read_translated(&w, c.number).await;
                    let flagged = translation::review_needed_details_in(&content);
                    if flagged.is_empty() {
                        continue;
                    }
                    let items: Vec<_> = flagged
                        .iter()
                        .map(|(idx, reason)| {
                            // New banners carry no reason in the file; the
                            // sidecar keeps the refine detail.
                            let reason = if reason.is_empty() {
                                translation::read_review_reason(&w, c.number, *idx)
                            } else {
                                reason.clone()
                            };
                            json!({"chunk": idx + 1, "reason": reason})
                        })
                        .collect();
                    total += items.len();
                    out.push(json!({"vol": v.number, "ch": c.number, "flagged": items}));
                }
            }
            ToolResult::data(
                format!("{total} flagged chunk(s) in {} chapter(s)", out.len()),
                json!({ "chapters": out }),
            )
        }

        "retranslate_chapter" => {
            let a = parse!(RetranslateArgs);
            let vol = a.vol.unwrap_or(default_vol);
            if a.chapters.is_empty() {
                return ToolResult::err("no chapters given".to_string());
            }
            tx.send(AppEvent::RefineRequest(RefineRequest::Retranslate {
                vol,
                chapters: a.chapters.clone(),
            }));
            ToolResult::ok(format!(
                "queued a full re-translation of vol {vol} chapter(s) {:?}",
                a.chapters
            ))
        }

        "refine_chapter_with_feedback" => {
            let a = parse!(RefineChapterArgs);
            let vol = a.vol.unwrap_or(default_vol);
            tx.send(AppEvent::RefineRequest(RefineRequest::RefineChapter {
                vol,
                ch: a.ch,
                feedback: a.feedback,
            }));
            ToolResult::ok(format!(
                "queued a focused re-translation of vol {vol} chapter {} with your feedback",
                a.ch
            ))
        }

        other => ToolResult::err(format!("unknown tool: {other}")),
    }
}

pub(super) fn emit_edit(tx: &EventTx, kind: &str, summary: &str) {
    tx.send(AppEvent::RefineEditApplied {
        kind: kind.to_string(),
        summary: summary.to_string(),
    });
}

/// Shared Ok/Err tail for the single-shot metadata edit tools.
fn finish(
    tx: &EventTx,
    kind: &str,
    summary: &str,
    ok_text: &str,
    tool: &str,
    r: Result<(), impl std::fmt::Display>,
) -> ToolResult {
    match r {
        Ok(()) => {
            emit_edit(tx, kind, summary);
            ToolResult::ok(ok_text.to_string())
        }
        Err(e) => ToolResult::err(format!("{tool} failed: {e}")),
    }
}

/// Archive the prior chapter version, then crash-safe atomic write on a
/// blocking thread (the file is the resume substrate).
pub(super) async fn write_chapter_atomic(
    w: &Workspace,
    ch: u32,
    path: &Path,
    content: &str,
) -> Result<(), ToolResult> {
    if let Err(e) = archive_chapter(w, ch) {
        return Err(ToolResult::err(format!(
            "could not archive prior version: {e}"
        )));
    }
    let path = path.to_path_buf();
    let content = content.to_string();
    match tokio::task::spawn_blocking(move || {
        crate::workspace::io::data_block::atomic_write(&path, &content)
    })
    .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(ToolResult::err(format!("write failed: {e}"))),
        Err(e) => Err(ToolResult::err(format!("write task failed: {e}"))),
    }
}
