//! Read/upsert/render CHARACTERS.md. Data block is `{"characters":[Character,...]}`.
//! `upsert` merges non-null fields and unions relationships so repeated tool calls
//! accumulate detail instead of clobbering it.
#[path = "characters/match.rs"]
mod matching;
mod render;
mod store;

pub use matching::{
    PersonaRegister, alignment_candidates, expected_register, text_claims_formal,
    text_claims_informal,
};
// Stable `characters::X` path for the register-rule helpers; only exercised by
// unit tests and downstream callers right now (bin-crate re-export lint).
pub(crate) use matching::contains_either;
#[allow(unused_imports)]
pub use matching::{persona_register, register_hint, relationship_register};
// Same as above: kept so `characters::norm_romaji` keeps resolving.
#[allow(unused_imports)]
pub(crate) use matching::norm_romaji;
#[cfg(test)]
pub use render::render_context_blurb;
pub use render::{render_context_blurb_for_language, render_table, render_table_for_language};
pub use store::{
    Alignment, CharacterUpsertOutcome, curator_apply_update, curator_apply_update_with_memory, get,
    get_in, invalidate_stale, load, merge, remove, replace, replace_all, update_entry_fields,
    upsert, upsert_aligned, upsert_keep_translation,
};
