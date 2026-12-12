//! Post-chapter lore curator wiring (spawn beside chapter N+1, join before
//! its commit). The delta extraction and additive apply live in
//! `crate::agents::lexicon::lore_curator`; this module only adapts the
//! pipeline context: snapshot-filtered active entries (no context bloat),
//! a capped source digest, the curator-route client, and usage folding
//! into the run total (never the chapter meter, like the pre-sync).
//!
//! Spawn/join discipline mirrors the background pre-sync: the handle is
//! created at the end of chapter N (all chunks committed), runs while
//! chapter N+1 translates against its frozen snapshot, and is joined at
//! the end of N+1 before that chapter returns — so applied lore lands on
//! disk before the run moves on, without ever blocking chunk work. A
//! failed or lost curator turn logs and resolves to no writes.
//!
//! Unit tests never spawn (the `cfg!(test)` guard, same precedent as the
//! telemetry sidecar in `flow.rs`): pipeline fixtures count mock calls
//! exactly, and the curator turn is covered directly in `lore_curator`.

use super::snapshot::ChapterContextSnapshot;
use super::{Acc, PipelineCtx, emit_usage, note_served_tier, stats_from_usage};
use crate::agents::lexicon::lore_curator::{
    CuratorSpawnResult, apply_curator_delta, curator_system_prompt, curator_user_msg,
    spawn_curate_join_handle,
};
use crate::model::{AppEvent, LogLevel};

/// In-flight curator task for the chapter that just finished.
pub(super) type CuratorHandle = tokio::task::JoinHandle<CuratorSpawnResult>;

/// Digest cap: the curator reads a head excerpt, not the whole chapter —
/// names that matter for lore surface early and often, and the active-entry
/// filter below already bounds the roster/term context.
const CURATOR_DIGEST_CAP: usize = 12_000;
const CURATOR_MAX_CHARACTERS: usize = 40;
const CURATOR_MAX_TERMS: usize = 40;

/// Spawn the curator for `chapter` off its chapter-start snapshot and raw
/// source. Returns `None` in tests, when stopped, or when no client
/// resolves for the curator route (`curator` slot, else orchestrator).
pub(super) fn spawn_curator(
    ctx: &PipelineCtx,
    chapter: u32,
    snapshot: &ChapterContextSnapshot,
    raw: &str,
) -> Option<CuratorHandle> {
    if cfg!(test) || ctx.ctl.is_stopped() {
        return None;
    }
    let model = ctx.models.curator_or_orchestrator();
    let client = match ctx.client_for(&model) {
        Ok(c) => c,
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("chapter {chapter}: lore curator skipped: {e}"),
            });
            return None;
        }
    };
    let active = snapshot.characters_for_chunk(raw, None, CURATOR_MAX_CHARACTERS);
    let terms = snapshot.glossary_terms_for_chunk(raw, CURATOR_MAX_TERMS);
    let system = curator_system_prompt(
        ctx.target_language,
        ctx.source_language,
        snapshot.style_block(),
        snapshot.volume_bible(),
    );
    let user = curator_user_msg(
        &render_active_characters(&active),
        &render_active_terms(&terms),
        "",
        &excerpt_cap(raw, CURATOR_DIGEST_CAP),
    );
    ctx.tx.send(AppEvent::Log {
        level: LogLevel::Info,
        msg: format!(
            "chapter {chapter}: lore curator spawned beside the next chapter ({} active entr(ies))",
            active.len() + terms.len()
        ),
    });
    Some(spawn_curate_join_handle(client, model, system, user))
}

/// Join a spawned curator and file its delta additively. Usage folds into
/// the run total only. Every failure shape (join error, LLM error, apply
/// IO error) logs and leaves the roster as-is — never fails the chapter.
pub(super) async fn join_and_apply_curator(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    handle: CuratorHandle,
) {
    let (delta, usage) = match handle.await {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("lore curator turn failed ({e}); roster unchanged"),
            });
            return;
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("lore curator task lost ({e}); roster unchanged"),
            });
            return;
        }
    };
    let model = ctx.models.curator_or_orchestrator();
    acc.run.add(&stats_from_usage(&usage));
    note_served_tier(ctx, acc, &model, &usage);
    emit_usage(ctx, acc);
    match apply_curator_delta(&ctx.ws, &delta) {
        Ok(out) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Info,
                msg: format!(
                    "lore curator applied: {} character(s) added, {} updated, {} term(s) filed ({} protected, refused)",
                    out.characters_added, out.characters_updated, out.terms_inserted, out.terms_protected
                ),
            });
        }
        Err(e) => {
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!("lore curator apply failed ({e}); roster unchanged"),
            });
        }
    }
}

/// Volume-end profile compaction: trim every overlong character note once
/// the queue drains, keeping register markers and core lines (the local,
/// no-LLM half of the 6-chapter cadence in `style_refine.rs`). Best-effort.
pub(super) fn volume_end_condense(ctx: &PipelineCtx) {
    if let Err(e) = crate::agents::lexicon::lore_curator::curator_volume_end_hook(&ctx.ws) {
        ctx.tx.send(AppEvent::Log {
            level: LogLevel::Warn,
            msg: format!("volume-end profile condense skipped: {e}"),
        });
    }
}

/// Compact active-roster rendering for the curator prompt: identity and
/// register only — full notes stay out, so a big roster cannot bloat the
/// curator context. Longest-name matches first (snapshot filter order).
fn render_active_characters(roster: &[crate::model::Character]) -> String {
    roster
        .iter()
        .map(|c| {
            let register = c
                .notes
                .as_deref()
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .find(|l| l.to_lowercase().starts_with("register:"))
                .unwrap_or_default()
                .to_string();
            format!(
                "{} [{}] aliases={}{}",
                c.jp_name,
                c.id,
                c.aliases.join(", "),
                if register.is_empty() {
                    String::new()
                } else {
                    format!(" {register}")
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Active term map for the curator prompt, longest match first (the
/// snapshot filter already suppresses shorter covered terms).
fn render_active_terms(terms: &[crate::model::GlossaryTerm]) -> String {
    terms
        .iter()
        .map(|t| format!("{} -> {}", t.jp_term, t.translated_term))
        .collect::<Vec<_>>()
        .join("\n")
}

fn excerpt_cap(text: &str, cap: usize) -> String {
    text.chars().take(cap).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_cap_bounds_the_digest() {
        assert_eq!(excerpt_cap("abcdef", 3), "abc");
        assert_eq!(excerpt_cap("abc", 12_000), "abc");
        assert_eq!(excerpt_cap("", 5), "");
    }

    #[test]
    fn active_rendering_carries_register_without_notes_bloat() {
        let c = crate::model::Character {
            id: "c1".to_string(),
            jp_name: "Miss Justice".to_string(),
            aliases: vec!["Justice".to_string()],
            notes: Some("Register: Sie\nAbility: a long lore note that must not leak".to_string()),
            ..Default::default()
        };
        let text = render_active_characters(&[c]);
        assert!(text.contains("Miss Justice [c1]"), "{text}");
        assert!(text.contains("aliases=Justice"), "{text}");
        assert!(text.contains("Register: Sie"), "{text}");
        assert!(!text.contains("long lore note"), "{text}");
    }

    #[test]
    fn active_terms_render_longest_first_lines() {
        let terms = vec![
            crate::model::GlossaryTerm {
                jp_term: "long-term".to_string(),
                translated_term: "Long".to_string(),
                ..Default::default()
            },
            crate::model::GlossaryTerm {
                jp_term: "x".to_string(),
                translated_term: "X".to_string(),
                ..Default::default()
            },
        ];
        assert_eq!(render_active_terms(&terms), "long-term -> Long\nx -> X");
    }
}
