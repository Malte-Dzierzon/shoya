//! Resume-hash key construction for approved chunks (extracted from
//! `commit.rs`): binds each committed slice to the translator model and
//! STYLE stand it was translated under (see `ChunkResumeKey`).

use super::super::PipelineCtx;
use crate::agents::chunk::Chunk;
use crate::workspace::translation;

/// Translator identity bound into resume hashes: provider + model id, so a
/// model switch invalidates previously committed chunks instead of
/// silently skipping them on resume.
pub(crate) fn translator_model_id(model: &crate::model::AgentModel) -> String {
    format!("{}:{}", model.provider.label(), model.model)
}

/// STYLE stand bound into resume hashes: fingerprint of the current
/// STYLE.md contents at the project root (empty project = empty stand).
pub(crate) fn resume_style_fingerprint(ws: &crate::workspace::Workspace) -> String {
    let text = std::fs::read_to_string(ws.root.join("STYLE.md")).unwrap_or_default();
    translation::style_fingerprint(&text)
}

/// Resume hash for one approved chunk slice under the run's current
/// translator model and style stand (see `ChunkResumeKey`).
pub(super) fn chunk_resume_hash(ctx: &PipelineCtx, chunk: &Chunk) -> String {
    let model = translator_model_id(&ctx.models.translator);
    let style_fp = resume_style_fingerprint(&ctx.ws);
    translation::source_chunk_hash(
        &chunk.text,
        &translation::ChunkResumeKey {
            chunk_index: chunk.index as u32,
            translator_model: &model,
            style_fingerprint: &style_fp,
            target_language: ctx.target_language,
        },
    )
}
