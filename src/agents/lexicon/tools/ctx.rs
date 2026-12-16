//! Tool arguments, `ToolCtx`, and `dispatch_tool`.

use serde::Deserialize;
use serde_json::json;

use crate::agents::entity_align;
use crate::agents::entity_candidates;
use crate::llm::decisions::SystemOneHandle;
use crate::model::{
    AppEvent, Character, ContinuityNote, EventTx, GlossaryTerm, Relationship, TermPolicy,
    ToolResult,
};
use crate::workspace::{Workspace, characters, glossary, translation, volume};

use super::lookup::lookup_suffix;

// Per-tool argument structs deserialized from the JSON `arguments` string.

#[derive(Debug, Deserialize)]
struct UpsertCharacterArgs {
    #[serde(default)]
    id: Option<String>,
    jp_name: String,
    #[serde(alias = "thai_name")]
    translated_name: String,
    #[serde(default)]
    romaji: Option<String>,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default)]
    honorific: Option<String>,
    #[serde(default)]
    speech_style: Option<String>,
    #[serde(default)]
    relationships: Vec<Relationship>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    also_called: Vec<crate::model::AltName>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    first_seen_chapter: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct MergeCharacterArgs {
    from_id: String,
    into_id: String,
}

#[derive(Debug, Deserialize)]
struct UpsertGlossaryArgs {
    jp_term: String,
    #[serde(alias = "thai_term")]
    translated_term: String,
    #[serde(default)]
    romaji: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    gloss: Option<String>,
    #[serde(default)]
    policy: Option<TermPolicy>,
    #[serde(default, alias = "forbidden_thai")]
    forbidden_translations: Vec<String>,
    #[serde(default)]
    context_rule: Option<String>,
    #[serde(default)]
    protected: Option<bool>,
    #[serde(default)]
    do_not_translate: Option<bool>,
    #[serde(default)]
    first_seen_chapter: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct UpdateRecapArgs {
    chapter: u32,
    #[serde(default)]
    chapter_summary: Option<String>,
    #[serde(default)]
    running_recap: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AppendTranslationArgs {
    chapter: u32,
    chunk_index: u32,
    #[serde(alias = "thai_text")]
    translated_text: String,
}

#[derive(Debug, Deserialize)]
struct FlagNoteArgs {
    severity: String,
    note: String,
    #[serde(default)]
    chapter: Option<u32>,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GetGlossaryArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    policy: Option<TermPolicy>,
    #[serde(default)]
    protected_only: Option<bool>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct GetCharacterArgs {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

/// Derive a stable fallback id; CJK is kept verbatim.
fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("char");
    }
    out
}

/// Execute one tool call, emit the matching `AppEvent`, return a `ToolResult`.
/// Bad args or unknown tool yield `ToolResult::err` so the loop can recover.
/// What a tool call needs from the run it belongs to.
///
/// The judgement handle and somewhere to bank what a judgement spends travel
/// together because they are always wanted together: a tool that can ask a
/// question is a tool that can run up a bill.
#[derive(Default, Clone, Copy)]
pub struct ToolCtx<'a> {
    pub system_one: Option<&'a SystemOneHandle>,
    pub usage: Option<&'a std::sync::Mutex<crate::llm::Usage>>,
    /// Shared recap-write budget (max 3 per volume run); `None` disables it.
    pub recap_budget: Option<&'a std::sync::Mutex<u8>>,
}

impl ToolCtx<'_> {
    fn bank(&self, usage: &crate::llm::Usage) {
        if let Some(sink) = self.usage {
            sink.lock().unwrap_or_else(|e| e.into_inner()).add(usage);
        }
    }
}

/// Emit the events for one glossary upsert outcome and build its tool result.
/// Single mapping shared by the direct path and the background-worker lane:
/// inserts/updates announce `GlossaryUpserted`; controlled terms only log
/// the keep (never an upsert UI event) and point at `flag_continuity_note`.
pub(super) fn report_upsert_outcome(
    tx: &EventTx,
    chapter: u32,
    tool: &str,
    jp_term: &str,
    translated_term: &str,
    outcome: &glossary::GlossaryUpsertOutcome,
) -> ToolResult {
    match outcome {
        glossary::GlossaryUpsertOutcome::Inserted | glossary::GlossaryUpsertOutcome::Updated => {
            tx.send(AppEvent::GlossaryUpserted {
                jp_term: jp_term.to_string(),
                translated_term: translated_term.to_string(),
            });
            tx.send(AppEvent::ToolInvoked {
                chapter,
                tool: tool.to_string(),
                summary: format!("term {jp_term} → {translated_term}"),
            });
            ToolResult::ok(format!("Upserted term {jp_term} → {translated_term}"))
        }
        glossary::GlossaryUpsertOutcome::Protected { existing, conflict } => {
            let policy = glossary::effective_policy(existing);
            let summary = format!(
                "controlled term {} kept by {} policy",
                existing.jp_term,
                glossary::policy_label(policy)
            );
            tx.send(AppEvent::ToolInvoked {
                chapter,
                tool: tool.to_string(),
                summary: summary.clone(),
            });
            ToolResult::data(
                if *conflict {
                    format!(
                        "Term {} is controlled by '{}' policy; no automatic update was applied. Flag a term conflict if this chunk needs a different rendering.",
                        existing.jp_term,
                        glossary::policy_label(policy)
                    )
                } else {
                    format!(
                        "Term {} is controlled by '{}' policy; no automatic update was applied.",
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
    }
}

/// Parse tool args once; every arm reports `invalid {tool} args` byte-identically.
fn parse_args<'a, T>(tool: &'static str, args_json: &'a str) -> Result<T, ToolResult>
where
    T: Deserialize<'a>,
{
    serde_json::from_str(args_json)
        .map_err(|e| ToolResult::err(format!("invalid {tool} args: {e}")))
}

pub async fn dispatch_tool_inner(
    ws: &Workspace,
    tx: &EventTx,
    chapter: u32,
    name: &str,
    args_json: &str,
    ctx: &ToolCtx<'_>,
) -> ToolResult {
    let system_one = ctx.system_one;
    match name {
        "upsert_character" => {
            let a: UpsertCharacterArgs = match parse_args("upsert_character", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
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
                first_seen_chapter: a.first_seen_chapter.or(Some(chapter)),
                ..Default::default()
            };
            // Name matching cannot connect a nickname to the full name it
            // belongs to; ask before letting a duplicate onto the roster.
            let aligning = system_one
                .is_some_and(|s1| s1.is_on(crate::model::SystemOneFeature::EntityAlignment));
            let alignment = if aligning {
                let roster = characters::load(ws);
                let candidates = characters::alignment_candidates(&roster, &character);
                match entity_align::align(system_one, &character, &candidates).await {
                    Some(out) => {
                        ctx.bank(&out.usage);
                        if let Some(summary) = out.summary {
                            tx.send(AppEvent::Log {
                                level: crate::model::LogLevel::Info,
                                msg: format!("ch{chapter} {summary}"),
                            });
                        }
                        out.alignment
                    }
                    None => characters::Alignment::default(),
                }
            } else {
                characters::Alignment::default()
            };
            match characters::upsert_keep_translation(ws, character, &alignment) {
                Ok(outcome) => {
                    if !matches!(
                        outcome,
                        characters::CharacterUpsertOutcome::SkippedRemoved { .. }
                    ) {
                        tx.send(AppEvent::CharacterUpserted {
                            id: id.clone(),
                            jp_name: a.jp_name.clone(),
                            translated_name: a.translated_name.clone(),
                        });
                    }
                    let summary = match &outcome {
                        characters::CharacterUpsertOutcome::Merged { into_id } => {
                            format!("character {} merged into {}", a.jp_name, into_id)
                        }
                        _ => format!("character {} ({} → {})", id, a.jp_name, a.translated_name),
                    };
                    tx.send(AppEvent::ToolInvoked {
                        chapter,
                        tool: name.to_string(),
                        summary,
                    });
                    match outcome {
                        characters::CharacterUpsertOutcome::InsertedWithCandidates {
                            id,
                            candidates,
                        } => ToolResult::data(
                            format!(
                                "Saved character {} ({}), but it may duplicate existing entr{}: {}. If any is the same person, call merge_character(from_id, into_id) to consolidate (keep the fuller name as into_id).",
                                a.translated_name,
                                id,
                                if candidates.len() == 1 { "y" } else { "ies" },
                                candidates.join(", "),
                            ),
                            json!({ "id": id, "merge_candidates": candidates }),
                        ),
                        characters::CharacterUpsertOutcome::Merged { into_id } => ToolResult::ok(
                            format!("Merged character {} into {}", a.translated_name, into_id),
                        ),
                        characters::CharacterUpsertOutcome::Inserted => ToolResult::ok(format!(
                            "Upserted character {} ({})",
                            a.translated_name, id
                        )),
                        characters::CharacterUpsertOutcome::SkippedRemoved { id } => {
                            ToolResult::ok(format!(
                                "Character {id} was previously removed or merged; not re-added. Restore it deliberately via the Lexicon UI if that was a mistake."
                            ))
                        }
                    }
                }
                Err(e) => ToolResult::err(format!("failed to write character: {e}")),
            }
        }

        "merge_character" => {
            let a: MergeCharacterArgs = match parse_args("merge_character", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            match characters::merge(ws, &a.from_id, &a.into_id) {
                Ok(true) => {
                    tx.send(AppEvent::ToolInvoked {
                        chapter,
                        tool: name.to_string(),
                        summary: format!("merged character {} into {}", a.from_id, a.into_id),
                    });
                    ToolResult::ok(format!("Merged character {} into {}", a.from_id, a.into_id))
                }
                Ok(false) => ToolResult::data(
                    format!(
                        "No merge performed: ids equal or not found (from_id={}, into_id={}).",
                        a.from_id, a.into_id
                    ),
                    json!({ "merged": false }),
                ),
                Err(e) => ToolResult::err(format!("failed to merge characters: {e}")),
            }
        }

        "upsert_glossary_term" => {
            let a: UpsertGlossaryArgs = match parse_args("upsert_glossary_term", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            // Deterministic title guard: a lone everyday word used (almost)
            // exclusively right after a title/address is a person, not a term.
            if entity_candidates::is_single_english_word(a.jp_term.trim())
                && !entity_candidates::is_title_token(a.jp_term.trim())
                && let Ok(source) = std::fs::read_to_string(ws.raw(chapter))
                && entity_candidates::is_mostly_title_bound(&source, a.jp_term.trim())
            {
                return ToolResult::err(format!(
                    "Rejected isolated glossary term '{}': this chapter uses it (almost) exclusively right after a title/address (e.g. 'Ms. Rivera'). File the full 'Title + Name' as one person via upsert_character (variants in aliases, never the bare everyday word as a lone alias) instead of upsert_glossary_term, and never insert an article into the name.",
                    a.jp_term.trim()
                ));
            }
            let term = GlossaryTerm {
                jp_term: a.jp_term.clone(),
                translated_term: a.translated_term.clone(),
                romaji: a.romaji,
                category: a.category,
                gloss: a.gloss,
                policy: a.policy,
                forbidden_translations: a.forbidden_translations,
                context_rule: a.context_rule,
                protected: a.protected,
                do_not_translate: a.do_not_translate,
                first_seen_chapter: a.first_seen_chapter.or(Some(chapter)),
                ..Default::default()
            };
            // M2: serialize automatic writes through the process-wide
            // single-writer so parallel chunk commits can't interleave
            // load/save cycles and lose terms. Same guarded path
            // (`force = false`) either way; outside a runtime it goes direct.
            let outcome = match crate::agents::lexicon::worker::shared() {
                Some(worker) => {
                    worker
                        .upsert(crate::agents::lexicon::worker::GlossaryJob {
                            root: ws.root.clone(),
                            vol_dir: ws.vol_dir.clone(),
                            term,
                        })
                        .await
                }
                None => glossary::upsert_from_orchestrator(ws, term),
            };
            match outcome {
                Ok(o) => {
                    report_upsert_outcome(tx, chapter, name, &a.jp_term, &a.translated_term, &o)
                }
                Err(e) => ToolResult::err(format!("failed to write glossary term: {e}")),
            }
        }

        "update_volume_recap" => {
            let a: UpdateRecapArgs = match parse_args("update_volume_recap", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            // Max 3 recap writes per executor lifetime (one volume run).
            if let Some(budget) = ctx.recap_budget {
                let mut used = budget.lock().unwrap_or_else(|e| e.into_inner());
                if *used >= 3 {
                    return ToolResult::ok(
                        "recap budget exhausted (max 3 update_volume_recap calls)",
                    );
                }
                *used += 1;
            }
            let mut touched = false;
            if let Some(summary) = a
                .chapter_summary
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                if let Err(e) = volume::set_chapter_summary(ws, a.chapter, summary) {
                    return ToolResult::err(format!("failed to set chapter summary: {e}"));
                }
                touched = true;
            }
            if let Some(recap) = a.running_recap.as_deref().filter(|s| !s.trim().is_empty()) {
                if let Err(e) = volume::set_recap(ws, recap) {
                    return ToolResult::err(format!("failed to set running recap: {e}"));
                }
                touched = true;
            }
            if !touched {
                return ToolResult::ok("Nothing to update (no summary or recap provided)");
            }
            tx.send(AppEvent::VolumeRecapUpdated { chapter: a.chapter });
            tx.send(AppEvent::ToolInvoked {
                chapter,
                tool: name.to_string(),
                summary: format!("volume recap updated for chapter {}", a.chapter),
            });
            ToolResult::ok(format!("Updated volume recap for chapter {}", a.chapter))
        }

        "append_translation" => {
            let a: AppendTranslationArgs = match parse_args("append_translation", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            match translation::append_chunk(ws, a.chapter, a.chunk_index, &a.translated_text).await
            {
                Ok(bytes) => {
                    tx.send(AppEvent::ToolInvoked {
                        chapter,
                        tool: name.to_string(),
                        summary: format!(
                            "appended chunk {} to chapter {} ({} bytes)",
                            a.chunk_index, a.chapter, bytes
                        ),
                    });
                    ToolResult::ok(format!(
                        "Appended chunk {} to chapter {} ({bytes} bytes)",
                        a.chunk_index, a.chapter
                    ))
                }
                Err(e) => ToolResult::err(format!("failed to append translation: {e}")),
            }
        }

        "flag_continuity_note" => {
            let a: FlagNoteArgs = match parse_args("flag_continuity_note", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            let note = ContinuityNote {
                chapter: a.chapter.or(Some(chapter)),
                severity: a.severity.clone(),
                kind: a.kind.clone(),
                note: a.note.clone(),
            };
            match volume::add_note(ws, note) {
                Ok(()) => {
                    tx.send(AppEvent::ContinuityFlag {
                        chapter: a.chapter.unwrap_or(chapter),
                        severity: a.severity.clone(),
                        kind: a.kind.clone().unwrap_or_else(|| "other".to_string()),
                        note: a.note.clone(),
                    });
                    tx.send(AppEvent::ToolInvoked {
                        chapter,
                        tool: name.to_string(),
                        summary: format!("continuity [{}] {}", a.severity, a.note),
                    });
                    ToolResult::ok(format!("Flagged continuity note ({})", a.severity))
                }
                Err(e) => ToolResult::err(format!("failed to write continuity note: {e}")),
            }
        }

        "get_glossary" => {
            let a: GetGlossaryArgs = match parse_args("get_glossary", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            let limit = a.limit.unwrap_or(50);
            let protected_only = a.protected_only.unwrap_or(false);
            let terms = glossary::get(
                ws,
                a.query.as_deref(),
                a.category.as_deref(),
                a.policy,
                protected_only,
                limit,
            );
            let kind = if protected_only {
                "protected glossary term(s)"
            } else {
                "glossary term(s)"
            };
            tx.send(AppEvent::ToolInvoked {
                chapter,
                tool: name.to_string(),
                summary: format!(
                    "read {} {kind}{}",
                    terms.len(),
                    lookup_suffix(a.query.as_deref(), None)
                ),
            });
            let data = serde_json::to_value(&terms).unwrap_or(serde_json::Value::Null);
            ToolResult::data(
                format!("Found {} glossary term(s)", terms.len()),
                json!({ "terms": data }),
            )
        }

        "get_character" => {
            let a: GetCharacterArgs = match parse_args("get_character", args_json) {
                Ok(a) => a,
                Err(r) => return r,
            };
            let chars = characters::get(ws, a.query.as_deref(), a.id.as_deref());
            tx.send(AppEvent::ToolInvoked {
                chapter,
                tool: name.to_string(),
                summary: format!(
                    "read {} character(s){}",
                    chars.len(),
                    lookup_suffix(a.query.as_deref(), a.id.as_deref())
                ),
            });
            let data = serde_json::to_value(&chars).unwrap_or(serde_json::Value::Null);
            ToolResult::data(
                format!("Found {} character(s)", chars.len()),
                json!({ "characters": data }),
            )
        }

        other => ToolResult::err(format!("unknown tool: {other}")),
    }
}

/// Timed wrapper: every orchestrator/presync tool execution lands on the
/// `sha debug` feed with its duration (args preview only, never full bodies).
pub async fn dispatch_tool(
    ws: &Workspace,
    tx: &EventTx,
    chapter: u32,
    name: &str,
    args_json: &str,
    ctx: &ToolCtx<'_>,
) -> ToolResult {
    let call = crate::debug::bus::global().start_tool(
        name,
        format!("ch {chapter}"),
        args_json.to_string(),
    );
    let result = dispatch_tool_inner(ws, tx, chapter, name, args_json, ctx).await;
    call.finish(result.ok, result.message.clone());
    result
}
