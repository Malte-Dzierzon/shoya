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

use crate::model::{Character, GlossaryTerm, StyleExample, TargetLanguage};
use crate::workspace::{Workspace, characters, data_block, glossary, volume, volume_bible};

use super::presync::{filter_character_roster, filter_glossary_terms};
use super::style_refine::style_block_for;

/// 1-based volume number from the workspace's `Vol_NN` directory name.
/// Single home for the parsing `PipelineCtx::vol_number` also uses.
pub(crate) fn volume_number(ws: &Workspace) -> u32 {
    ws.vol_dir
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|name| name.strip_prefix("Vol_"))
        .and_then(|digits| digits.trim_start_matches('0').parse::<u32>().ok())
        .unwrap_or(1)
}

/// Per-chapter domain data, loaded once and filtered per chunk.
/// Construct via [`ChapterContextSnapshot::load`], share via `Arc`.
#[derive(Clone, Debug)]
pub struct ChapterContextSnapshot {
    glossary: Vec<GlossaryTerm>,
    characters: Vec<Character>,
    style_block: std::sync::Arc<str>,
    project_body: String,
    style_examples: Vec<StyleExample>,
    volume_synopsis: String,
    volume_bible: std::sync::Arc<str>,
}

impl ChapterContextSnapshot {
    /// Load every domain exactly once. Call sites must invoke this once per
    /// chapter, after the pre-sync, and share the result.
    pub fn load(ws: &Workspace, target_language: TargetLanguage, vol: u32) -> Self {
        // One `volume::load` serves both examples and synopsis (the per-chunk
        // path loaded the file twice per chunk).
        let volume = volume::load(ws);
        Self {
            glossary: glossary::load(ws),
            characters: characters::load(ws),
            style_block: std::sync::Arc::from(style_block_for(ws, target_language).as_str()),
            project_body: data_block::read_body(&ws.project_md()),
            style_examples: volume.style_examples.clone(),
            volume_synopsis: volume.translated_synopsis.clone(),
            volume_bible: std::sync::Arc::from(volume_bible::volume_bible_text(ws, vol).as_str()),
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
        &self.style_block
    }

    pub fn style_block_arc(&self) -> std::sync::Arc<str> {
        self.style_block.clone()
    }

    pub fn project_body(&self) -> &str {
        &self.project_body
    }

    pub fn style_examples(&self) -> &[StyleExample] {
        &self.style_examples
    }

    pub fn volume_synopsis(&self) -> &str {
        &self.volume_synopsis
    }

    pub fn volume_bible(&self) -> &str {
        &self.volume_bible
    }

    pub fn volume_bible_arc(&self) -> std::sync::Arc<str> {
        self.volume_bible.clone()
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
}
