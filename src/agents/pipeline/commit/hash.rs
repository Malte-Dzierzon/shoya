//! Resume-hash key construction for approved chunks (extracted from
//! `commit.rs`): binds each committed slice to the translator model,
//! the transformed STYLE stand, languages, effort and prompt version
//! it was translated under (see `ChunkResumeKey`).

use super::super::{PipelineCtx, style_refine::target_style_context};
use crate::agents::chunk::Chunk;
use crate::model::{AgentModel, SourceLanguage, TargetLanguage};
use crate::workspace::translation;

/// Translator identity bound into resume hashes: provider + model id, so a
/// model switch invalidates previously committed chunks instead of
/// silently skipping them on resume.
pub(crate) fn translator_model_id(model: &AgentModel) -> String {
    format!("{}:{}", model.provider.label(), model.model)
}

/// STYLE stand bound into resume hashes: fingerprint of the
/// *transformed* style block ([`target_style_context`] — the Fassung
/// the chapter snapshot carries in `style_md` and the TM
/// `context_version` hashes), never the raw `STYLE.md` file. One
/// source for resume, snapshot and TM, so a raw-file-only edit
/// (wrapper/comments outside the data block) cannot split the paths.
pub(crate) fn resume_style_fingerprint(
    ws: &crate::workspace::Workspace,
    target_language: TargetLanguage,
) -> String {
    translation::style_fingerprint(&target_style_context(ws, target_language))
}

/// Fingerprint of an already-transformed style block (chapter
/// snapshot path: the block was loaded once per chapter, so commits
/// never re-read `STYLE.md` and cannot drift mid-chapter).
pub(crate) fn style_block_fingerprint(style_block: &str) -> String {
    translation::style_fingerprint(style_block)
}

/// Source-language code bound into resume hashes — the TM textless
/// `source_code` mapping: a known source contributes its code, `Auto`
/// binds the generic undetermined code `und` (U5), never the legacy
/// `effective()` Japanese. The binding is built once per chapter from
/// `PipelineCtx`, which carries no chapter/chunk text, and the same
/// value must serve both the chapter-start verification and every
/// chunk commit — so it stays textless rather than resolving per
/// chunk (per-chunk detection would split verify vs. commit for
/// chapters whose chunks differ in detectability). Resolving from the
/// chapter's first chunk at chapter start needs the resolved code
/// threaded through the chapter snapshot; tracked as an open point.
pub(crate) fn resume_source_code(source: SourceLanguage) -> String {
    crate::llm::translation_memory::source_code(source)
}

/// Translator effort discriminator bound into resume hashes (`""`
/// when no effort is configured, matching the TM exact key).
pub(crate) fn resume_effort(model: &AgentModel) -> &'static str {
    model.effort.map(|e| e.as_str()).unwrap_or("")
}

/// Prompt/schema version bound into resume hashes: exactly the
/// `prompt_version(system, schema)` the TM exact key uses for this
/// run's translator (`translator_system_for_source` + strict schema),
/// so a prompt-pack or schema edit invalidates resume the same way
/// it busts TM hits. No second versioning scheme.
pub(crate) fn resume_prompt_version(
    target_language: TargetLanguage,
    source_language: SourceLanguage,
) -> String {
    crate::llm::translation_memory::prompt_version(
        &crate::agents::prompts::translator_system_for_source(target_language, source_language),
        &crate::llm::structured::translator_schema().to_string(),
    )
}

/// Every non-slice resume binding of one run/chapter, built once and
/// shared by the resume verification and every chunk commit of the
/// chapter. The style fingerprint is the chapter snapshot's frozen
/// stand (U18/OQ5: chapter-sharp — a mid-chapter `STYLE.md` edit
/// applies from the next chapter, never splitting one chapter into
/// two hash stands). Bible/glossary/continuity/POV are deliberately
/// absent (OQ5 — see `ChunkResumeKey`: those change constantly while
/// a volume is learned, and binding them would invalidate every
/// committed chunk on the next run — an invalidation flood —
/// for context a clean chunk already absorbed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResumeBinding {
    pub translator_model: String,
    pub style_fingerprint: String,
    pub source_code: String,
    pub effort: &'static str,
    pub prompt_version: String,
}

impl ResumeBinding {
    /// Binding from the run context, reading the transformed style
    /// block from disk (chapter-prepare path, once per chapter).
    pub(crate) fn from_ctx(ctx: &PipelineCtx) -> Self {
        Self::from_parts(ctx, resume_style_fingerprint(&ctx.ws, ctx.target_language))
    }

    /// Binding from the run context plus an already-loaded
    /// transformed style block (chapter-snapshot path, once per
    /// chapter at snapshot load — no per-chunk file read).
    pub(crate) fn from_ctx_with_style_block(ctx: &PipelineCtx, style_block: &str) -> Self {
        Self::from_parts(ctx, style_block_fingerprint(style_block))
    }

    fn from_parts(ctx: &PipelineCtx, style_fingerprint: String) -> Self {
        Self {
            translator_model: translator_model_id(&ctx.models.translator),
            style_fingerprint,
            source_code: resume_source_code(ctx.source_language),
            effort: resume_effort(&ctx.models.translator),
            prompt_version: resume_prompt_version(ctx.target_language, ctx.source_language),
        }
    }

    /// The [`translation::ChunkResumeKey`] for one chunk slice.
    pub(crate) fn key(
        &self,
        chunk_index: u32,
        target_language: TargetLanguage,
    ) -> translation::ChunkResumeKey<'_> {
        translation::ChunkResumeKey {
            chunk_index,
            translator_model: &self.translator_model,
            style_fingerprint: &self.style_fingerprint,
            target_language,
            source_code: &self.source_code,
            effort: self.effort,
            prompt_version: &self.prompt_version,
        }
    }
}

/// Resume hash for one approved chunk slice under the run's current
/// binding (see `ChunkResumeKey`).
pub(super) fn chunk_resume_hash(
    binding: &ResumeBinding,
    target_language: TargetLanguage,
    chunk: &Chunk,
) -> String {
    translation::source_chunk_hash(
        &chunk.text,
        &binding.key(chunk.index as u32, target_language),
    )
}
