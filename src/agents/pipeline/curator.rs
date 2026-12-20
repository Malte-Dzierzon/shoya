//! Post-chapter lore curator wiring (spawn beside chapter N+1, join before
//! its commit). The delta extraction and additive apply live in
//! `crate::agents::lexicon::lore_curator`; this module only adapts the
//! pipeline context: snapshot-filtered active entries plus the same-chapter
//! delta (U17: post-freeze discoveries, still bounded by the existing caps),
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
use crate::model::{AppEvent, Character, GlossaryTerm, LogLevel, TargetLanguage};
use crate::workspace::Workspace;

/// In-flight curator task for the chapter that just finished.
pub(super) type CuratorHandle = tokio::task::JoinHandle<CuratorSpawnResult>;

/// Digest cap: the curator reads a head excerpt, not the whole chapter —
/// names that matter for lore surface early and often, and the active-entry
/// filter below already bounds the roster/term context.
const CURATOR_DIGEST_CAP: usize = 12_000;
const CURATOR_MAX_CHARACTERS: usize = 40;
const CURATOR_MAX_TERMS: usize = 40;

/// Spawn the curator for `chapter` off its chapter-start snapshot plus the
/// same-chapter delta (U17: entries the metadata turns filed after the
/// snapshot freeze) and raw source. Returns `None` in tests, when stopped,
/// or when no client resolves for the curator route (`curator` slot, else
/// orchestrator).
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
    let (active, terms) = curator_roster_terms(
        &ctx.ws,
        ctx.target_language,
        ctx.vol_number(),
        snapshot,
        raw,
    );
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
    Some(spawn_curate_join_handle(
        client, model, system, user, chapter,
    ))
}

/// Join a spawned curator and file its delta additively. Usage folds into
/// the run total only. Every failure shape (join error, LLM error, apply
/// IO error) logs and leaves the roster as-is — never fails the chapter.
/// The join itself is bounded by `cfg.timeout()`: a curator turn that
/// never settles is aborted at the cap and resolves to the same
/// log-and-skip instead of blocking the chapter finish (and volume end).
pub(super) async fn join_and_apply_curator(
    ctx: &PipelineCtx,
    acc: &mut Acc,
    mut handle: CuratorHandle,
) {
    let joined = match tokio::time::timeout(ctx.cfg.timeout(), &mut handle).await {
        Ok(joined) => joined,
        Err(_) => {
            handle.abort();
            ctx.tx.send(AppEvent::Log {
                level: LogLevel::Warn,
                msg: format!(
                    "lore curator timed out after {}s; roster unchanged",
                    ctx.cfg.timeout().as_secs()
                ),
            });
            return;
        }
    };
    let (delta, usage) = match joined {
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

/// Identity key for curator roster/term dedupe (U17): the stable entity id
/// when present (the lexicon stores match characters and terms on it),
/// else the lowercased source name — matching the snapshot filters'
/// case-insensitive matching.
fn character_key(c: &Character) -> String {
    let id = c.id.trim();
    if !id.is_empty() {
        return format!("id:{}", id.to_lowercase());
    }
    format!("name:{}", c.jp_name.trim().to_lowercase())
}

fn term_key(t: &GlossaryTerm) -> String {
    let id = t.id.trim();
    if !id.is_empty() {
        return format!("id:{}", id.to_lowercase());
    }
    format!("name:{}", t.jp_term.trim().to_lowercase())
}

/// Entries in `current` that the chapter-start `base` does not carry yet
/// or carries with different curator-visible fields (name, aliases, notes
/// for characters; term and rendering for terms).
fn character_delta(base: &[Character], current: &[Character]) -> Vec<Character> {
    current
        .iter()
        .filter(|c| {
            let key = character_key(c);
            match base.iter().find(|b| character_key(b) == key) {
                None => true,
                Some(b) => b.jp_name != c.jp_name || b.aliases != c.aliases || b.notes != c.notes,
            }
        })
        .cloned()
        .collect()
}

fn term_delta(base: &[GlossaryTerm], current: &[GlossaryTerm]) -> Vec<GlossaryTerm> {
    current
        .iter()
        .filter(|t| {
            let key = term_key(t);
            match base.iter().find(|b| term_key(b) == key) {
                None => true,
                Some(b) => b.jp_term != t.jp_term || b.translated_term != t.translated_term,
            }
        })
        .cloned()
        .collect()
}

/// Merge the same-chapter delta into the snapshot-filtered base list:
/// new discoveries first (so the cap cannot squeeze them out behind a
/// full roster), delta versions of known entries in place, duplicates by
/// identity key dropped. An empty delta returns `base` truncated to `max`
/// — exactly the pre-U17 snapshot-only input.
fn merge_delta<T: Clone>(base: &[T], delta: &[T], max: usize, key: fn(&T) -> String) -> Vec<T> {
    let mut merged: Vec<T> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in delta {
        let entry_key = key(entry);
        if base.iter().all(|b| key(b) != entry_key) && seen.insert(entry_key) {
            merged.push(entry.clone());
        }
    }
    for entry in base {
        let entry_key = key(entry);
        if !seen.insert(entry_key.clone()) {
            continue;
        }
        let entry = delta.iter().find(|d| key(d) == entry_key).unwrap_or(entry);
        merged.push(entry.clone());
    }
    merged.truncate(max);
    merged
}

/// Curator roster/term input (U17): the chapter-start snapshot view plus
/// the same-chapter delta. The delta is recovered by diffing a fresh load
/// against the frozen snapshot — both through
/// `ChapterContextSnapshot::load`, so the live-filter parity is inherited
/// — and filtering both sides through the same raw-chapter matching the
/// snapshot-only input used. The snapshot itself stays frozen: worker
/// prompts, resume hashes and commit paths are untouched, and no extra
/// LLM call is spent (same spawn, richer user message).
fn curator_roster_terms(
    ws: &Workspace,
    target: TargetLanguage,
    vol: u32,
    snapshot: &ChapterContextSnapshot,
    raw: &str,
) -> (Vec<Character>, Vec<GlossaryTerm>) {
    let (base_chars, _) = snapshot.character_matches(raw, None);
    let base_terms = snapshot.glossary_matches(raw);
    let current = ChapterContextSnapshot::load(ws, target, vol);
    let (now_chars, _) = current.character_matches(raw, None);
    let now_terms = current.glossary_matches(raw);
    let chars = merge_delta(
        &base_chars,
        &character_delta(&base_chars, &now_chars),
        CURATOR_MAX_CHARACTERS,
        character_key,
    );
    let terms = merge_delta(
        &base_terms,
        &term_delta(&base_terms, &now_terms),
        CURATOR_MAX_TERMS,
        term_key,
    );
    (chars, terms)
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

    fn delta_workspace(tag: &str) -> (Workspace, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("shoya_curator_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (Workspace::new(root.clone(), 1), root)
    }

    #[test]
    fn curator_input_without_delta_matches_snapshot_only_byte_for_byte() {
        let (ws, root) = delta_workspace("nodelta");
        crate::workspace::characters::upsert(
            &ws,
            Character {
                id: "hina".to_string(),
                jp_name: "Hina".to_string(),
                notes: Some("Register: Sie".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        crate::workspace::glossary::upsert(
            &ws,
            GlossaryTerm {
                jp_term: "Sakura".to_string(),
                translated_term: "cherry blossom".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let raw = "Hina watched the Sakura fall.";
        let snapshot = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        let (chars, terms) = curator_roster_terms(&ws, TargetLanguage::German, 1, &snapshot, raw);
        let digest = excerpt_cap(raw, CURATOR_DIGEST_CAP);
        let merged_msg = curator_user_msg(
            &render_active_characters(&chars),
            &render_active_terms(&terms),
            "",
            &digest,
        );
        let snapshot_only_msg = curator_user_msg(
            &render_active_characters(&snapshot.characters_for_chunk(
                raw,
                None,
                CURATOR_MAX_CHARACTERS,
            )),
            &render_active_terms(&snapshot.glossary_terms_for_chunk(raw, CURATOR_MAX_TERMS)),
            "",
            &digest,
        );
        assert_eq!(merged_msg, snapshot_only_msg);
        assert!(merged_msg.contains("Hina [hina]"), "{merged_msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn curator_input_carries_same_chapter_discoveries_once() {
        let (ws, root) = delta_workspace("delta");
        crate::workspace::characters::upsert(
            &ws,
            Character {
                id: "hina".to_string(),
                jp_name: "Hina".to_string(),
                notes: Some("Register: Sie".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let snapshot = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        // A mid-chapter metadata turn files Xander and the Waldgeist term
        // after the snapshot freeze (the U17 delta).
        crate::workspace::characters::upsert(
            &ws,
            Character {
                id: "xander".to_string(),
                jp_name: "Xander".to_string(),
                notes: Some("Register: Du".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        crate::workspace::glossary::upsert(
            &ws,
            GlossaryTerm {
                jp_term: "Waldgeist".to_string(),
                translated_term: "forest spirit".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let raw = "Hina met Xander beneath the Waldgeist oak, and Xander bowed.";
        let (chars, terms) = curator_roster_terms(&ws, TargetLanguage::German, 1, &snapshot, raw);
        let msg = curator_user_msg(
            &render_active_characters(&chars),
            &render_active_terms(&terms),
            "",
            &excerpt_cap(raw, CURATOR_DIGEST_CAP),
        );
        assert!(msg.contains("Xander [xander]"), "{msg}");
        assert!(msg.contains("Waldgeist -> forest spirit"), "{msg}");
        assert!(msg.contains("Hina [hina]"), "{msg}");
        assert_eq!(msg.matches("Xander [xander]").count(), 1, "{msg}");
        // The pre-U17 snapshot-only input misses the same-chapter delta.
        let frozen_msg = curator_user_msg(
            &render_active_characters(&snapshot.characters_for_chunk(
                raw,
                None,
                CURATOR_MAX_CHARACTERS,
            )),
            &render_active_terms(&snapshot.glossary_terms_for_chunk(raw, CURATOR_MAX_TERMS)),
            "",
            "",
        );
        assert!(!frozen_msg.contains("Xander"), "{frozen_msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delta_merge_dedupes_and_prefers_the_fresh_version() {
        let entry = |register: &str| Character {
            id: "hina".to_string(),
            jp_name: "Hina".to_string(),
            notes: Some(register.to_string()),
            ..Default::default()
        };
        let base = vec![entry("Register: Sie")];
        let updated = vec![entry("Register: Du")];
        let delta = character_delta(&base, &updated);
        assert_eq!(delta.len(), 1);
        let merged = merge_delta(&base, &delta, CURATOR_MAX_CHARACTERS, character_key);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].notes.as_deref(), Some("Register: Du"));
        // Unchanged input: empty delta, merge is the identity.
        assert!(character_delta(&base, &base).is_empty());
        let same = merge_delta(&base, &[], CURATOR_MAX_CHARACTERS, character_key);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].notes.as_deref(), Some("Register: Sie"));
    }

    #[test]
    fn delta_merge_keeps_discoveries_under_the_cap() {
        let base: Vec<Character> = (0..CURATOR_MAX_CHARACTERS)
            .map(|i| Character {
                id: format!("c{i}"),
                jp_name: format!("C{i}"),
                ..Default::default()
            })
            .collect();
        let fresh = Character {
            id: "new".to_string(),
            jp_name: "New".to_string(),
            ..Default::default()
        };
        let merged = merge_delta(&base, &[fresh], CURATOR_MAX_CHARACTERS, character_key);
        assert_eq!(merged.len(), CURATOR_MAX_CHARACTERS);
        assert_eq!(merged[0].id, "new");
        assert!(merged.iter().all(|c| c.id != "c39"));
    }
}
