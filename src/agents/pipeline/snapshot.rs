//! Immutable per-chapter context snapshot (M4).
//!
//! Built once per chapter right after the chapter pre-sync, then shared by
//! reference (`Arc`) with every chunk worker — serial and parallel. Before
//! this, each chunk re-read `GLOSSARY.md`, `CHARACTERS.md`, `STYLE.md`,
//! `PROJECT.md`, `VOLUME.md` and the volume bible from disk (once per
//! `build_scoped_reference_ctx`, twice per `render_reference_ctx` via
//! `volume::load`, and once per `translator_input` via `style_block_for` /
//! `bible_for`); now each domain loads exactly once per chapter and every
//! chunk filters the in-memory copy.
//!
//! The snapshot is deliberately immutable: all fields are private, every
//! method takes `&self`, and sharing is via `Arc` with no lock and no
//! interior mutability — workers can never observe a torn view, and no lock
//! is ever held across an `.await`.
//!
//! Staleness note: orchestrator metadata turns still upsert glossary/character
//! entries mid-chapter (they need live files because they interleave writes).
//! Workers translate against the chapter-start snapshot, so a term indexed by
//! chunk K only reaches worker prompts from the next chapter on. The pre-sync
//! runs before the snapshot build, so chapter-start data already includes the
//! previous chapter's discoveries. Pinned by
//! `chapter_snapshot_loads_once_and_filters_match_fixtures` +
//! `chapter_snapshot_shares_across_tasks_without_locks`
//! (`cargo test --locked snapshot`).
//! `STYLE.md` follows the same freeze (U18): the transformed style
//! block is loaded exactly once here, workers prompt from it and
//! resume/TM fingerprints hash it, so a mid-chapter edit applies from
//! the next chapter's snapshot — never mid-chapter.

use std::sync::Arc;

use crate::model::{Character, GlossaryTerm, LanguageCode, StyleExample, TargetLanguage};
use crate::workspace::{Workspace, characters, glossary, io::data_block, volume, volume_bible};

use super::presync::{filter_character_roster, filter_glossary_terms};
use super::style_refine::style_block_for;
use crate::agents::lexicon::memory_model;

/// 1-based volume number from the workspace's `Vol_NN` directory name.
/// Single home for the parsing `PipelineCtx::vol_number` also uses.
pub(crate) fn volume_number(ws: &Workspace) -> u32 {
    ws.volume_number()
}

/// Project-level memory loaded from the project root.
#[derive(Clone, Debug)]
struct ProjectMemory {
    style_block: Arc<str>,
    body: String,
}

/// Volume-level memory loaded from the active volume directory.
#[derive(Clone, Debug)]
struct VolumeMemory {
    synopsis: String,
    bible: Arc<str>,
    examples: Vec<StyleExample>,
}

/// Per-chapter domain data, loaded once and filtered per chunk.
/// Construct via [`ChapterContextSnapshot::load`], share via `Arc`.
#[derive(Clone, Debug)]
pub struct ChapterContextSnapshot {
    project: ProjectMemory,
    volume: VolumeMemory,
    glossary: Vec<GlossaryTerm>,
    characters: Vec<Character>,
    source_code: LanguageCode,
}

impl ChapterContextSnapshot {
    /// Load every domain exactly once. Call sites must invoke this once per
    /// chapter, after the pre-sync, and share the result.
    pub fn load(ws: &Workspace, target_language: TargetLanguage, vol: u32) -> Self {
        Self::load_with_source_code(ws, target_language, vol, LanguageCode::UND)
    }

    /// Load with the chapter-start resolved source code threaded in
    /// (once per chapter from the raw chapter text — see
    /// `prepare_chapter`). Textless bindings (resume source code, TM
    /// fuzzy) read it from here instead of re-resolving per chunk.
    pub fn load_with_source_code(
        ws: &Workspace,
        target_language: TargetLanguage,
        vol: u32,
        source_code: LanguageCode,
    ) -> Self {
        // One `volume::load` serves examples and the translated synopsis
        // (the per-chunk path loaded the file twice per chunk).
        let volume = volume::load(ws);
        // Speculatively derived entries from an older digest/bible version
        // are invalidated out of the chapter snapshot; confirmed canon and
        // unversioned legacy records stay in.
        let bible_text = volume_bible::volume_bible_text(ws, vol);
        let memory_version = volume_bible::memory_version_with_bible(ws, &bible_text);
        let current_volume = ws.volume_number();
        let glossary = glossary::load(ws)
            .into_iter()
            .filter(|t| memory_model::is_live_term(t, &memory_version, current_volume))
            .collect();
        let characters = characters::load(ws)
            .into_iter()
            .filter(|c| memory_model::is_live_character(c, &memory_version, current_volume))
            .collect();
        Self {
            project: ProjectMemory {
                style_block: Arc::from(style_block_for(ws, target_language).as_str()),
                body: data_block::read_body(&ws.project_md()),
            },
            volume: VolumeMemory {
                synopsis: volume.translated_synopsis.clone(),
                bible: Arc::from(bible_text.as_str()),
                examples: volume.style_examples.clone(),
            },
            glossary,
            characters,
            source_code,
        }
    }

    /// Every term the chunk literally uses, untruncated — same matching as
    /// the live-file `glossary_matches`, over the snapshot copy.
    pub fn glossary_matches(&self, chunk_text: &str) -> Vec<GlossaryTerm> {
        filter_glossary_terms(&self.glossary, chunk_text)
    }

    /// Chunk-filtered glossary view, capped at `max` (filter semantics
    /// unchanged: `term_in_chunk` matching + longest-match suppression).
    pub fn glossary_terms_for_chunk(&self, chunk_text: &str, max: usize) -> Vec<GlossaryTerm> {
        let mut terms = self.glossary_matches(chunk_text);
        terms.truncate(max);
        terms
    }

    /// Split the snapshot roster into those the text names and those it does
    /// not — same partition as the live-file `character_matches`.
    pub fn character_matches(
        &self,
        chunk_text: &str,
        prev_chunk_text: Option<&str>,
    ) -> (Vec<Character>, Vec<Character>) {
        filter_character_roster(&self.characters, chunk_text, prev_chunk_text)
    }

    /// Chunk-filtered roster view, capped at `max`.
    pub fn characters_for_chunk(
        &self,
        chunk_text: &str,
        prev_chunk_text: Option<&str>,
        max: usize,
    ) -> Vec<Character> {
        let (mut named, _) = self.character_matches(chunk_text, prev_chunk_text);
        named.truncate(max);
        named
    }

    /// Roster lookup without a file read — same matching as
    /// `characters::get`, over the snapshot copy.
    pub fn character_lookup(&self, query: Option<&str>, id: Option<&str>) -> Vec<Character> {
        characters::get_in(&self.characters, query, id)
    }

    pub fn style_block(&self) -> &str {
        &self.project.style_block
    }

    pub fn style_block_arc(&self) -> Arc<str> {
        self.project.style_block.clone()
    }

    pub fn project_body(&self) -> &str {
        &self.project.body
    }

    pub fn style_examples(&self) -> &[StyleExample] {
        &self.volume.examples
    }

    pub fn volume_synopsis(&self) -> &str {
        &self.volume.synopsis
    }

    pub fn volume_bible(&self) -> &str {
        &self.volume.bible
    }

    /// Chapter-start resolved effective source code (`und` for
    /// textless/legacy loads — see [`Self::load`]).
    pub fn source_code(&self) -> LanguageCode {
        self.source_code
    }

    pub fn volume_bible_arc(&self) -> Arc<str> {
        self.volume.bible.clone()
    }
}

#[cfg(test)]
mod tranche_one_tests {
    use super::*;

    #[test]
    fn volume_number_parses_vol_dir_name() {
        let ws = Workspace::new("/root".into(), 3);
        assert_eq!(volume_number(&ws), 3);
        let zero = Workspace {
            root: "/r".into(),
            vol_dir: "/r/Vol_01".into(),
        };
        assert_eq!(volume_number(&zero), 1);
        let plain = Workspace {
            root: "/r".into(),
            vol_dir: "/r/something".into(),
        };
        assert_eq!(volume_number(&plain), 1);
    }

    #[test]
    fn snapshot_load_on_empty_workspace_filters_to_empty() {
        let root = std::env::temp_dir().join(format!("shoya_snap_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ws = Workspace::new(root.clone(), 1);
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        assert!(snap.glossary_matches("irgendein Text").is_empty());
        assert!(
            snap.glossary_terms_for_chunk("irgendein Text", 10)
                .is_empty()
        );
        let (named, _rest) = snap.character_matches("irgendein Text", None);
        assert!(named.is_empty());
        assert!(snap.character_lookup(None, None).is_empty());
        assert!(snap.style_block().starts_with("Target language: German."));
        assert!(snap.project_body().is_empty());
        assert!(snap.style_examples().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_carries_threaded_source_code_and_defaults_und() {
        let root = std::env::temp_dir().join(format!("shoya_snap_src_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ws = Workspace::new(root.clone(), 1);
        let threaded = ChapterContextSnapshot::load_with_source_code(
            &ws,
            TargetLanguage::German,
            1,
            LanguageCode::JA,
        );
        assert_eq!(threaded.source_code(), LanguageCode::JA);
        let plain = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        assert_eq!(plain.source_code(), LanguageCode::UND);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_load_reads_style_and_matches_terms() {
        let root = std::env::temp_dir().join(format!("shoya_snap2_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("STYLE.md"),
            "2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n",
        )
        .unwrap();
        let ws = Workspace::new(root.clone(), 2);
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 2);
        assert!(
            snap.style_block().contains("หลีกเลี่ยง"),
            "{}",
            snap.style_block()
        );
        assert_eq!(volume_number(&ws), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_filters_entities_from_an_older_digest_bible_version() {
        let root = std::env::temp_dir().join(format!("shoya_snap_mem_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Vol_01")).unwrap();
        let bible = root.join("Vol_01").join("VOLUME_BIBLE.md");
        std::fs::write(&bible, "# Bible\none\n").unwrap();
        let ws = Workspace::new(root.clone(), 1);

        let old_version = volume_bible::current_memory_version(&ws);
        let guessed = Character {
            id: "hina".to_string(),
            jp_name: "陽菜".to_string(),
            memory: crate::model::MemoryMeta::guess(
                crate::model::CanonTier::Project,
                old_version.clone(),
                Some(1),
                Some("curator"),
            ),
            ..Character::default()
        };
        characters::upsert(&ws, guessed).unwrap();
        let canon = Character {
            id: "kenji".to_string(),
            jp_name: "健二".to_string(),
            memory: {
                let mut m = crate::model::MemoryMeta::guess(
                    crate::model::CanonTier::Project,
                    old_version,
                    Some(1),
                    Some("manual"),
                );
                m.confirm();
                m
            },
            ..Character::default()
        };
        characters::upsert(&ws, canon).unwrap();

        std::fs::write(&bible, "# Bible\ntwo\n").unwrap();
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 1);
        assert!(
            snap.character_lookup(None, Some("hina")).is_empty(),
            "stale speculation must not reach the chapter context"
        );
        assert_eq!(
            snap.character_lookup(None, Some("kenji")).len(),
            1,
            "confirmed canon survives digest/bible changes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    /// U18: a STYLE.md edit after the chapter snapshot froze (between
    /// chunk 1 and chunk 2 of the same chapter) cannot reach the
    /// running chapter — every chunk keeps prompting and hashing the
    /// chapter-start stand; the next chapter's snapshot sees the edit.
    #[test]
    fn style_snapshot_freezes_at_chapter_start_and_next_load_sees_edit() {
        let root = std::env::temp_dir().join(format!("shoya_snap_style_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let style_path = root.join("STYLE.md");
        std::fs::write(&style_path, "freeze-token-one\n").unwrap();
        let ws = Workspace::new(root.clone(), 1);
        let chapter = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        let chunk1_fp = crate::workspace::translation::style_fingerprint(chapter.style_block());
        assert!(chapter.style_block().contains("freeze-token-one"));

        // Mid-chapter edit, after chunk 1 was translated and committed:
        // chunk 2 must still prompt and hash the chapter-start stand.
        std::fs::write(&style_path, "freeze-token-two\n").unwrap();
        let chunk2_fp = crate::workspace::translation::style_fingerprint(chapter.style_block());
        assert_eq!(
            chunk1_fp, chunk2_fp,
            "chunk 2 hashes the chapter-start stand"
        );
        assert!(chapter.style_block().contains("freeze-token-one"));
        assert!(!chapter.style_block().contains("freeze-token-two"));

        // The on-disk stand really changed; the next chapter's snapshot
        // (loaded at its chapter start) takes the edit over in full.
        let disk_fp = crate::workspace::translation::style_fingerprint(&style_block_for(
            &ws,
            TargetLanguage::German,
        ));
        assert_ne!(
            chunk1_fp, disk_fp,
            "the mid-chapter edit really changed the stand"
        );
        let next_chapter = ChapterContextSnapshot::load(&ws, TargetLanguage::German, 1);
        assert!(next_chapter.style_block().contains("freeze-token-two"));
        assert_eq!(
            crate::workspace::translation::style_fingerprint(next_chapter.style_block()),
            disk_fp,
            "next chapter hashes the edited stand"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
