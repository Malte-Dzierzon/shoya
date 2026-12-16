//!memory metadata helpers for glossary terms: stable IDs, provenance stamps
//! and version-based invalidation. Lives beside the glossary store so the
//! normalized compound key stays the single source of identity.

use crate::model::{CanonTier, GlossaryTerm, Provenance};
use crate::workspace::Workspace;
use crate::workspace::volume_bible;

/// Derive the stable entity ID from the normalized compound key if absent.
/// An existing ID is never rewritten, so merges/updates preserve identity.
pub(super) fn ensure_id(t: &mut GlossaryTerm) {
    if !t.id.trim().is_empty() {
        return;
    }
    let (jp, category) = super::compound_key(t);
    t.id = crate::model::stable_entity_id("term", &[&jp, &category]);
}

/// Normalize a record loaded from disk: fill legacy IDs and treat human
/// terminology locks (protected/hard/forbidden/context rules) as confirmed canon.
pub(super) fn normalize_loaded(t: &mut GlossaryTerm) {
    ensure_id(t);
    if super::blocks_automatic_update(t) && t.memory.provenance == Provenance::Vermutung {
        t.memory.provenance = Provenance::ConfirmedCanon;
    }
}

/// Normalize an incoming term before an upsert/replace: ensure its stable ID
/// and stamp model-derived guesses with the active digest/bible version.
pub(super) fn prepare_incoming(t: &mut GlossaryTerm, ws: &Workspace) {
    ensure_id(t);
    if super::blocks_automatic_update(t) && t.memory.provenance == Provenance::Vermutung {
        t.memory.provenance = Provenance::ConfirmedCanon;
    }
    if t.memory.provenance == Provenance::Vermutung && t.memory.version.is_empty() {
        t.memory.canon_tier = CanonTier::Project;
        t.memory.volume = Some(ws.volume_number());
        t.memory.version = volume_bible::current_memory_version(ws);
    }
}

/// A human/trusted replacement confirms the record as canon.
pub(super) fn confirm(t: &mut GlossaryTerm) {
    t.memory.confirm();
}
