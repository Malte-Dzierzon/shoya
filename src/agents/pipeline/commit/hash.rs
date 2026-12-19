//! Resume-hash key construction for approved chunks (extracted from
//! `commit.rs`): binds each committed slice to the translator model,
//! the transformed STYLE stand, languages, effort and prompt version
//! it was translated under (see `ChunkResumeKey`).

use super::super::{PipelineCtx, style_refine::target_style_context};
use crate::agents::chunk::Chunk;
use crate::model::{AgentModel, LanguageCode, SourceLanguage, TargetLanguage};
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

/// Resume source-language code from the chapter-start resolved
/// effective source language: `Known(c)` → `c`; `Auto` + detectable
/// text → the detected code; `Auto` + undecidable text → `und`
/// (the `resolve_for_text` warning path). The textless TM
/// `source_code` mapping (`und` for `Auto`, never the legacy
/// `effective()` Japanese) remains the last resort in
/// `translation_memory::keys` for callers without chapter text;
/// the live chapter path binds this threaded code instead, so an
/// Auto project with detectable text binds its detected code
/// (e.g. `ja`) rather than `und`. Verify and commit read that one
/// chapter value — never per-chunk detection, which would split
/// them for chapters whose chunks differ in detectability.
pub(crate) fn resume_source_code_for_code(code: LanguageCode) -> String {
    code.as_str().to_owned()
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
    domain_profile: crate::model::DomainProfile,
) -> String {
    crate::llm::translation_memory::prompt_version(
        &crate::agents::prompts::translator_system_for_source_domain(
            target_language,
            source_language,
            domain_profile,
        ),
        &crate::llm::structured::translator_schema_for(domain_profile, target_language).to_string(),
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
    /// Binding with the chapter-start resolved source code from the
    /// raw chapter text (chapter-start verify path in
    /// `prepare_chapter`; the same value threads into the snapshot
    /// for every commit of this chapter).
    pub(crate) fn from_ctx_with_source_code(ctx: &PipelineCtx, source_code: LanguageCode) -> Self {
        Self::from_parts(
            ctx,
            resume_style_fingerprint(&ctx.ws, ctx.target_language),
            resume_source_code_for_code(source_code),
        )
    }

    /// Binding from the run context plus an already-loaded
    /// transformed style block (chapter-snapshot path, once per
    /// chapter at snapshot load — no per-chunk file read). The
    /// source code is the snapshot's chapter-start resolved code,
    /// so commit hashes match the verify-side binding exactly.
    pub(crate) fn from_ctx_with_style_block(
        ctx: &PipelineCtx,
        style_block: &str,
        source_code: LanguageCode,
    ) -> Self {
        Self::from_parts(
            ctx,
            style_block_fingerprint(style_block),
            resume_source_code_for_code(source_code),
        )
    }

    fn from_parts(ctx: &PipelineCtx, style_fingerprint: String, source_code: String) -> Self {
        Self {
            translator_model: translator_model_id(&ctx.models.translator),
            style_fingerprint,
            source_code,
            effort: resume_effort(&ctx.models.translator),
            prompt_version: resume_prompt_version(
                ctx.target_language,
                ctx.source_language,
                ctx.domain_profile(),
            ),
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
