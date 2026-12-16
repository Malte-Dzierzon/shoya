//! Immutable per-chapter context snapshot (M4) + roadmap 5.1 context hierarchy.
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
//! Roadmap 5.1 hierarchy: every existing source is attached to exactly one
//! level of [`HierarchyLevel`] — Project (`STYLE.md`, `PROJECT.md`), Volume
//! (`VOLUME.md` synopsis/recap, exemplars, `VOLUME_BIBLE.md`), Chapter (the
//! stored one-line chapter summary), Scene (the deterministic chunk boundary
//! / same-scene neighbor carry) and Chunk (the chunk text plus its filtered
//! lexicon views). Everything is a borrowed view over the existing snapshot
//! and volume metadata: no second store, no extra LLM call, no extra file read.
//! [`HierarchyView::render_within`] clips sections by the per-level
//! [`HierarchyBudget`] from [`crate::agents::context::budget`].
//!
//! Provenance seam for Part 1 (lexicon entity/provenance model):
//! [`Provenance`], [`EntityId`] and [`Provenanced`] live here as the minimal
//! read-only contract. Part 2 tags existing snapshot sources with
//! [`KnowledgeState`] + level; Part 1's lexicon entries implement
//! [`Provenanced`] (or expose the same fields) so lexicon entities can be
//! attached through [`HierarchyBlock::from_provenanced`] once integrated.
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

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::agents::context::budget::{HierarchyBudget, render_budgeted};
use crate::agents::context::chunk::ChunkStart;
use crate::agents::context::synopsis::SynopsisContext;
use crate::agents::context::tokenize::estimate_tokens;
use crate::model::{Character, GlossaryTerm, StyleExample, TargetLanguage};
use crate::workspace::{Workspace, characters, data_block, glossary, volume, volume_bible};

use super::presync::{filter_character_roster, filter_glossary_terms};
use super::style_refine::style_block_for;
use crate::agents::lexicon::memory_model;

/// 1-based volume number from the workspace's `Vol_NN` directory name.
/// Single home for the parsing `PipelineCtx::vol_number` also uses.
pub(crate) fn volume_number(ws: &Workspace) -> u32 {
    ws.volume_number()
}

/// Roadmap 5.1 memory hierarchy, ordered from broadest to narrowest scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HierarchyLevel {
    Project,
    Volume,
    Chapter,
    Scene,
    Chunk,
}

impl HierarchyLevel {
    /// All levels in coarse→fine order; also the budget index order.
    pub const ALL: [Self; 5] = [
        Self::Project,
        Self::Volume,
        Self::Chapter,
        Self::Scene,
        Self::Chunk,
    ];

    /// Stable array index used by per-level token caps.
    pub const fn index(self) -> usize {
        match self {
            Self::Project => 0,
            Self::Volume => 1,
            Self::Chapter => 2,
            Self::Scene => 3,
            Self::Chunk => 4,
        }
    }

    /// Short label for provenance/debug output.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Volume => "volume",
            Self::Chapter => "chapter",
            Self::Scene => "scene",
            Self::Chunk => "chunk",
        }
    }
}

/// Stable lexicon entity identifier (character, place, object, concept).
/// Part 2 carries it through context provenance only; Part 1 owns creation
/// and persistence in the lexicon store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityId(String);

impl EntityId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for EntityId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Epistemic status carried by provenance: confirmed canon, inference, or
/// superseded/stale knowledge (roadmap 5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnowledgeState {
    Confirmed,
    Inferred,
    Stale,
}

/// Origin of one hierarchy-attributed context item. Lean seam shared with the
/// lexicon provenance model (Part 1); it stores no text and never duplicates
/// a lexicon or volume store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub level: HierarchyLevel,
    pub chapter: Option<u32>,
    pub state: KnowledgeState,
    pub entity: Option<EntityId>,
}

impl Provenance {
    pub fn new(level: HierarchyLevel, state: KnowledgeState) -> Self {
        Self {
            level,
            chapter: None,
            state,
            entity: None,
        }
    }

    pub fn at_chapter(mut self, chapter: u32) -> Self {
        self.chapter = Some(chapter);
        self
    }

    pub fn for_entity(mut self, entity: EntityId) -> Self {
        self.entity = Some(entity);
        self
    }
}

/// Read-only seam implemented by lexicon entities once Part 1 lands. Part 2
/// depends only on this view, never on the lexicon's storage fields.
pub trait Provenanced {
    fn provenance(&self) -> Provenance;
}

/// One hierarchy-tagged context block borrowed from existing snapshot fields
/// or chunk inputs — never a second store and never a text copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyBlock<'a> {
    pub text: &'a str,
    pub provenance: Provenance,
}

impl<'a> HierarchyBlock<'a> {
    pub fn new(text: &'a str, provenance: Provenance) -> Self {
        Self { text, provenance }
    }

    /// Attach a Part 1 provenance-bearing entity to borrowed context text.
    pub fn from_provenanced<T: Provenanced + ?Sized>(text: &'a str, item: &T) -> Self {
        Self {
            text,
            provenance: item.provenance(),
        }
    }

    pub fn level(&self) -> HierarchyLevel {
        self.provenance.level
    }

    /// Estimated tokens with the shared script-class estimator.
    pub fn tokens(&self) -> usize {
        estimate_tokens(self.text)
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// Borrowed, coarse→fine view of the five hierarchy levels for one chunk.
/// Building it copies no context text and triggers no IO or LLM call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyView<'a> {
    blocks: Vec<HierarchyBlock<'a>>,
}

impl<'a> HierarchyView<'a> {
    fn from_blocks(mut blocks: Vec<HierarchyBlock<'a>>) -> Self {
        blocks.retain(|block| !block.is_empty());
        blocks.sort_by_key(HierarchyBlock::level);
        Self { blocks }
    }

    pub fn blocks(&self) -> &[HierarchyBlock<'a>] {
        &self.blocks
    }

    pub fn blocks_at(&self, level: HierarchyLevel) -> impl Iterator<Item = &HierarchyBlock<'a>> {
        self.blocks
            .iter()
            .filter(move |block| block.level() == level)
    }

    pub fn token_cost(&self) -> usize {
        self.blocks.iter().map(HierarchyBlock::tokens).sum()
    }

    pub fn token_cost_at(&self, level: HierarchyLevel) -> usize {
        self.blocks_at(level).map(HierarchyBlock::tokens).sum()
    }

    /// Render blocks coarse→fine within the per-level token caps of `budget`.
    /// Text is clipped at char boundaries; separators count against the level's
    /// cap, so the rendered estimate never exceeds `budget.total()`.
    pub fn render_within(&self, budget: &HierarchyBudget) -> String {
        render_budgeted(
            self.blocks.iter().map(|block| (block.level(), block.text)),
            budget,
        )
    }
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
    running_recap: String,
    chapter_summaries: BTreeMap<u32, String>,
}

/// Per-chapter domain data, loaded once and filtered per chunk.
/// Construct via [`ChapterContextSnapshot::load`], share via `Arc`.
#[derive(Clone, Debug)]
pub struct ChapterContextSnapshot {
    project: ProjectMemory,
    volume: VolumeMemory,
    glossary: Vec<GlossaryTerm>,
    characters: Vec<Character>,
}

impl ChapterContextSnapshot {
    /// Load every domain exactly once. Call sites must invoke this once per
    /// chapter, after the pre-sync, and share the result. The hierarchy fields
    /// (running recap, chapter summaries) come from the same single
    /// `volume::load`, so no extra file read or LLM call is added.
    pub fn load(ws: &Workspace, target_language: TargetLanguage, vol: u32) -> Self {
        // One `volume::load` serves examples, synopsis, recap and chapter
        // summaries (the per-chunk path loaded the file twice per chunk).
        let volume = volume::load(ws);
        let mut chapter_summaries = BTreeMap::new();
        for (key, summary) in &volume.chapters {
            let Ok(chapter) = key.trim().parse::<u32>() else {
                continue;
            };
            let summary = summary.trim();
            if !summary.is_empty() {
                chapter_summaries.insert(chapter, summary.to_string());
            }
        }
        // Hierarchical memory (Roadmap 5.1): speculatively derived entries from
        // an older digest/bible version are invalidated out of the chapter
        // snapshot; confirmed canon and unversioned legacy records stay in.
        let memory_version = volume_bible::current_memory_version(ws);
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
                bible: Arc::from(volume_bible::volume_bible_text(ws, vol).as_str()),
                examples: volume.style_examples.clone(),
                running_recap: volume.running_recap.clone(),
                chapter_summaries,
            },
            glossary,
            characters,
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

    pub fn volume_bible_arc(&self) -> Arc<str> {
        self.volume.bible.clone()
    }

    /// Volume-level running recap stored in `VOLUME.md`.
    pub fn running_recap(&self) -> &str {
        &self.volume.running_recap
    }

    /// Stored one-line summary for `chapter` (chapter-level knowledge).
    pub fn chapter_summary(&self, chapter: u32) -> Option<&str> {
        self.volume
            .chapter_summaries
            .get(&chapter)
            .map(String::as_str)
    }

    /// Project-level blocks from existing snapshot fields.
    pub fn project_blocks(&self) -> Vec<HierarchyBlock<'_>> {
        let provenance = Provenance::new(HierarchyLevel::Project, KnowledgeState::Confirmed);
        vec![
            HierarchyBlock::new(&self.project.style_block, provenance.clone()),
            HierarchyBlock::new(&self.project.body, provenance),
        ]
    }

    /// Volume-level blocks from existing snapshot fields (style exemplars are
    /// rendered per language by the caller and keep their existing accessor).
    pub fn volume_blocks(&self) -> Vec<HierarchyBlock<'_>> {
        let provenance = Provenance::new(HierarchyLevel::Volume, KnowledgeState::Confirmed);
        vec![
            HierarchyBlock::new(&self.volume.synopsis, provenance.clone()),
            HierarchyBlock::new(&self.volume.bible, provenance.clone()),
            HierarchyBlock::new(&self.volume.running_recap, provenance),
        ]
    }

    /// Chapter-level blocks for `chapter`.
    pub fn chapter_blocks(&self, chapter: u32) -> Vec<HierarchyBlock<'_>> {
        let mut blocks = Vec::new();
        if let Some(summary) = self.chapter_summary(chapter) {
            blocks.push(HierarchyBlock::new(
                summary,
                Provenance::new(HierarchyLevel::Chapter, KnowledgeState::Confirmed)
                    .at_chapter(chapter),
            ));
        }
        blocks
    }

    /// Build the complete five-level hierarchy view for one chunk. Scene
    /// carries the previous chunk only inside the same scene (`ChunkStart`
    /// continuation); a scene break contributes the deterministic boundary
    /// label instead (C12 parity). Chunk carries the chunk text itself.
    pub fn hierarchy_for_chunk<'a>(
        &'a self,
        chapter: u32,
        chunk_text: &'a str,
        prev_chunk_text: Option<&'a str>,
        chunk_start: ChunkStart,
    ) -> HierarchyView<'a> {
        let mut blocks = self.project_blocks();
        blocks.extend(self.volume_blocks());
        blocks.extend(self.chapter_blocks(chapter));
        let scene_provenance =
            Provenance::new(HierarchyLevel::Scene, KnowledgeState::Inferred).at_chapter(chapter);
        if chunk_start.is_break() {
            if let Some(label) = chunk_start.label() {
                blocks.push(HierarchyBlock::new(label, scene_provenance));
            }
        } else if let Some(prev) = prev_chunk_text.filter(|text| !text.trim().is_empty()) {
            blocks.push(HierarchyBlock::new(prev, scene_provenance));
        }
        blocks.push(HierarchyBlock::new(
            chunk_text,
            Provenance::new(HierarchyLevel::Chunk, KnowledgeState::Confirmed).at_chapter(chapter),
        ));
        HierarchyView::from_blocks(blocks)
    }

    /// Project → volume → chapter layers for synopsis translation, composed
    /// from this snapshot for the existing single synopsis call.
    pub fn synopsis_context(&self, chapter: u32) -> SynopsisContext {
        let mut context = SynopsisContext::new();
        context.push(HierarchyLevel::Project, &self.project.style_block);
        context.push(HierarchyLevel::Project, &self.project.body);
        context.push(HierarchyLevel::Volume, &self.volume.synopsis);
        context.push(HierarchyLevel::Volume, &self.volume.bible);
        context.push(HierarchyLevel::Volume, &self.volume.running_recap);
        if let Some(summary) = self.chapter_summary(chapter) {
            context.push(HierarchyLevel::Chapter, summary);
        }
        context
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
}

#[cfg(test)]
mod hierarchy_tests {
    use super::*;

    fn sample_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let root = std::env::temp_dir().join(format!("shoya_hier_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ws = Workspace::new(root.clone(), 2);
        std::fs::create_dir_all(&ws.vol_dir).unwrap();
        (root, ws)
    }

    #[test]
    fn hierarchy_view_tags_existing_sources_by_level() {
        let (root, ws) = sample_ws("levels");
        std::fs::write(
            ws.style_md(),
            "2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n",
        )
        .unwrap();
        std::fs::write(ws.project_md(), "# Project\nWorld rules.").unwrap();
        glossary::upsert(
            &ws,
            GlossaryTerm {
                jp_term: "聖剣".into(),
                translated_term: "ดาบศักดิ์สิทธิ์".into(),
                ..GlossaryTerm::default()
            },
        )
        .unwrap();
        volume::set_synopsis(&ws, "剣の物語", "เรื่องราวของดาบ").unwrap();
        volume::set_recap(&ws, "cross-chapter recap").unwrap();
        volume::set_chapter_summary(&ws, 2, "chapter two summary").unwrap();
        std::fs::write(ws.vol_dir.join("VOLUME_BIBLE.md"), "volume bible body").unwrap();

        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 2);
        assert_eq!(snap.running_recap(), "cross-chapter recap");
        assert_eq!(snap.chapter_summary(2), Some("chapter two summary"));
        assert_eq!(snap.chapter_summary(1), None);

        let view = snap.hierarchy_for_chunk(
            2,
            "スバルは聖剣を抜いた。",
            Some("previous chunk"),
            ChunkStart::Continuation,
        );
        assert!(
            view.blocks()
                .windows(2)
                .all(|pair| pair[0].level() <= pair[1].level()),
            "blocks stay ordered coarse→fine"
        );
        let project: Vec<&str> = view
            .blocks_at(HierarchyLevel::Project)
            .map(|block| block.text)
            .collect();
        assert!(project.iter().any(|text| text.contains("World rules")));
        assert!(project.iter().any(|text| text.contains("หลีกเลี่ยง")));
        let volume: Vec<&str> = view
            .blocks_at(HierarchyLevel::Volume)
            .map(|block| block.text)
            .collect();
        assert!(volume.contains(&"เรื่องราวของดาบ"));
        assert!(volume.contains(&"volume bible body"));
        assert!(volume.contains(&"cross-chapter recap"));
        let chapter: Vec<&str> = view
            .blocks_at(HierarchyLevel::Chapter)
            .map(|block| block.text)
            .collect();
        assert_eq!(chapter, vec!["chapter two summary"]);
        let scene: Vec<&str> = view
            .blocks_at(HierarchyLevel::Scene)
            .map(|block| block.text)
            .collect();
        assert_eq!(scene, vec!["previous chunk"]);
        let chunk: Vec<&str> = view
            .blocks_at(HierarchyLevel::Chunk)
            .map(|block| block.text)
            .collect();
        assert_eq!(chunk, vec!["スバルは聖剣を抜いた。"]);
        let chapter_prov = view
            .blocks_at(HierarchyLevel::Chapter)
            .next()
            .map(|block| block.provenance.clone())
            .expect("chapter block");
        assert_eq!(chapter_prov.chapter, Some(2));
        assert_eq!(chapter_prov.state, KnowledgeState::Confirmed);

        // Snapshot views stay memory-only after the files vanish.
        for path in [
            ws.glossary_md(),
            ws.style_md(),
            ws.project_md(),
            ws.volume_md(),
            ws.vol_dir.join("VOLUME_BIBLE.md"),
        ] {
            let _ = std::fs::remove_file(path);
        }
        assert_eq!(
            snap.hierarchy_for_chunk(2, "chunk", None, ChunkStart::Continuation)
                .blocks_at(HierarchyLevel::Chapter)
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_break_replaces_previous_scene_carry() {
        let (root, ws) = sample_ws("scene");
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 2);

        let broken = snap.hierarchy_for_chunk(
            2,
            "new scene",
            Some("old scene"),
            ChunkStart::StructuralBreak,
        );
        let scene: Vec<&str> = broken
            .blocks_at(HierarchyLevel::Scene)
            .map(|block| block.text)
            .collect();
        assert_eq!(scene, vec!["structural_break"]);

        let plain = snap.hierarchy_for_chunk(
            2,
            "continuing scene",
            Some("old scene"),
            ChunkStart::Continuation,
        );
        let scene: Vec<&str> = plain
            .blocks_at(HierarchyLevel::Scene)
            .map(|block| block.text)
            .collect();
        assert_eq!(scene, vec!["old scene"]);

        let no_prev = snap.hierarchy_for_chunk(2, "first chunk", None, ChunkStart::Continuation);
        assert_eq!(no_prev.blocks_at(HierarchyLevel::Scene).count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hierarchy_budget_clips_by_level_without_splitting_utf8() {
        let (root, ws) = sample_ws("budget");
        std::fs::write(ws.project_md(), "世界のルール".repeat(40)).unwrap();
        std::fs::write(ws.vol_dir.join("VOLUME_BIBLE.md"), "เล่มนี้ยาวมาก".repeat(40)).unwrap();
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 2);
        let chunk = "チャンク本文".repeat(20);
        let view = snap.hierarchy_for_chunk(2, &chunk, Some("前の場面"), ChunkStart::Continuation);
        let budget = HierarchyBudget::for_available(400);
        assert!(budget.total() <= 400);
        let rendered = view.render_within(&budget);
        assert!(!rendered.is_empty());
        assert!(
            estimate_tokens(&rendered) <= budget.total(),
            "rendered={} budget={}",
            estimate_tokens(&rendered),
            budget.total()
        );
        assert!(rendered.contains("世界のルール"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn provenanced_seam_carries_entity_and_state() {
        struct LexiconEntry;

        impl Provenanced for LexiconEntry {
            fn provenance(&self) -> Provenance {
                Provenance::new(HierarchyLevel::Chunk, KnowledgeState::Inferred)
                    .at_chapter(3)
                    .for_entity(EntityId::new("entity-42"))
            }
        }

        let block = HierarchyBlock::from_provenanced("スバル", &LexiconEntry);
        assert_eq!(block.level(), HierarchyLevel::Chunk);
        assert_eq!(block.provenance.state, KnowledgeState::Inferred);
        assert_eq!(block.provenance.chapter, Some(3));
        assert_eq!(
            block.provenance.entity.as_ref().map(EntityId::as_str),
            Some("entity-42")
        );
        assert_eq!(EntityId::new("entity-42").to_string(), "entity-42");
        assert!(EntityId::new(" ").is_empty());
    }

    #[test]
    fn synopsis_context_reads_snapshot_levels_in_order() {
        let (root, ws) = sample_ws("synopsis");
        std::fs::write(ws.style_md(), "2. style body\n").unwrap();
        std::fs::write(ws.project_md(), "project body").unwrap();
        volume::set_synopsis(&ws, "raw", "translated synopsis").unwrap();
        volume::set_chapter_summary(&ws, 2, "chapter summary").unwrap();
        std::fs::write(ws.vol_dir.join("VOLUME_BIBLE.md"), "bible body").unwrap();
        let snap = ChapterContextSnapshot::load(&ws, TargetLanguage::Thai, 2);
        let context = snap.synopsis_context(2);
        let levels: Vec<HierarchyLevel> = context.layers().iter().map(|l| l.level).collect();
        assert_eq!(
            levels,
            vec![
                HierarchyLevel::Project,
                HierarchyLevel::Project,
                HierarchyLevel::Volume,
                HierarchyLevel::Volume,
                HierarchyLevel::Chapter
            ]
        );
        let rendered = context.render(&HierarchyBudget::for_available(200));
        assert!(rendered.contains("style body"));
        assert!(rendered.contains("project body"));
        assert!(rendered.contains("translated synopsis"));
        assert!(rendered.contains("bible body"));
        assert!(rendered.contains("chapter summary"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
