//! Hierarchical context memory glue (Roadmap 5.1, part 1).
//!
//! The schema lives on [`crate::model::MemoryMeta`] and the existing records;
//! this module owns the runtime rules: stamping model-derived entries with the
//! current digest/bible version and invalidating entries when that version
//! changes. Nothing here adds a store or calls a model — the fingerprint is
//! computed from the existing `digests.json` + `VOLUME_BIBLE.md` files.

use crate::model::{CanonTier, Character, GlossaryTerm, MemoryMeta, Provenance};
use crate::workspace::{Workspace, characters, glossary, volume_bible};

/// What one invalidation pass changed (for logging/tests).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvalidationOutcome {
    pub version: String,
    pub volume: u32,
    pub characters: usize,
    pub terms: usize,
}

impl InvalidationOutcome {
    pub fn total(&self) -> usize {
        self.characters + self.terms
    }
}

/// Current digest+bible memory version of the workspace's active volume.
pub fn current_version(ws: &Workspace) -> String {
    volume_bible::current_memory_version(ws)
}

/// Stamp a model-derived entry with the active volume's current memory
/// version. Confirmed canon is never downgraded; an existing explicit version
/// is kept so a batch of entries from one observation shares one stamp.
pub fn stamp_guess(ws: &Workspace, memory: &mut MemoryMeta) {
    if memory.provenance != Provenance::Vermutung || !memory.version.is_empty() {
        return;
    }
    memory.canon_tier = CanonTier::Project;
    memory.volume = Some(ws.volume_number());
    memory.version = current_version(ws);
}

/// Curator-specific variant: marks its evidence source and refreshes the
/// version even when the incoming record was a bare default (curator always
/// observes under the current volume's digest/bible).
pub fn stamp_curator_guess(ws: &Workspace, memory: &mut MemoryMeta) {
    if memory.provenance == Provenance::ConfirmedCanon {
        return;
    }
    memory.provenance = Provenance::Vermutung;
    memory.canon_tier = CanonTier::Project;
    memory.volume = Some(ws.volume_number());
    memory.version = current_version(ws);
    if memory.source.is_none() {
        memory.source = Some("curator".to_string());
    }
}

/// Stamp a curator-supplied character before it is filed.
pub fn stamp_curator_character(ws: &Workspace, c: &mut Character) {
    stamp_curator_guess(ws, &mut c.memory);
}

/// Stamp a curator-supplied glossary term before it is filed.
pub fn stamp_curator_term(ws: &Workspace, t: &mut GlossaryTerm) {
    stamp_curator_guess(ws, &mut t.memory);
}

/// Persistent invalidation pass: compares every speculative, version-stamped
/// entry with the active volume's current digest+bible version and marks
/// mismatches [`Provenance::Veraltet`] via the existing atomic store paths.
/// Confirmed canon, legacy unversioned records and entries from other volumes
/// are untouched.
pub fn invalidate_stale(ws: &Workspace) -> std::io::Result<InvalidationOutcome> {
    let version = current_version(ws);
    let volume = ws.volume_number();
    let terms = glossary::invalidate_stale(ws, &version)?;
    let characters = characters::invalidate_stale(ws, &version)?;
    Ok(InvalidationOutcome {
        version,
        volume,
        characters,
        terms,
    })
}

/// True when a record is usable as current memory under `version`/`volume`
/// (not persisted stale and not based on an older digest/bible version).
pub fn is_live_character(c: &Character, version: &str, volume: u32) -> bool {
    !c.memory.provenance.is_stale() && !c.memory.is_stale_at(version, volume)
}

/// Term counterpart of [`is_live_character`].
pub fn is_live_term(t: &GlossaryTerm, version: &str, volume: u32) -> bool {
    !t.memory.provenance.is_stale() && !t.memory.is_stale_at(version, volume)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TermPolicy;
    use crate::workspace::io::data_block;

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "shoya_memory_model_{tag}_{}_{}",
            std::process::id(),
            stamp
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Vol_01")).expect("temp volume dir");
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    fn write_evidence(ws: &Workspace, digests: &str, bible: &str) {
        std::fs::write(ws.vol_dir.join("digests.json"), digests).expect("write digests");
        data_block::atomic_write(&ws.vol_dir.join("VOLUME_BIBLE.md"), bible).expect("write bible");
    }

    #[test]
    fn version_changes_with_digest_or_bible_and_invalidates_only_speculation() {
        let (base, ws) = temp_ws("invalidate");
        write_evidence(&ws, r#"{"version":1}"#, "# Bible\n");
        let v1 = current_version(&ws);

        let mut guessed = Character {
            id: "hina".to_string(),
            jp_name: "陽菜".to_string(),
            ..Character::default()
        };
        stamp_guess(&ws, &mut guessed.memory);
        assert_eq!(guessed.memory.version, v1);
        characters::upsert(&ws, guessed).expect("seed guessed character");

        let mut confirmed = Character {
            id: "kenji".to_string(),
            jp_name: "健二".to_string(),
            ..Character::default()
        };
        confirmed.memory.provenance = Provenance::ConfirmedCanon;
        confirmed.memory.version = v1.clone();
        confirmed.memory.volume = Some(1);
        characters::upsert(&ws, confirmed).expect("seed canon character");

        let mut term = GlossaryTerm {
            jp_term: "聖剣".to_string(),
            translated_term: "ดาบศักดิ์สิทธิ์".to_string(),
            policy: Some(TermPolicy::Preferred),
            ..GlossaryTerm::default()
        };
        stamp_guess(&ws, &mut term.memory);
        glossary::upsert(&ws, term).expect("seed guessed term");

        let fresh = invalidate_stale(&ws).expect("clean invalidate");
        assert_eq!(fresh.total(), 0, "same evidence must not invalidate");

        // A changed bible moves the fingerprint; every speculative entry from
        // the old version becomes Veraltet, confirmed canon survives.
        write_evidence(&ws, r#"{"version":1}"#, "# Bible\nchanged\n");
        let v2 = current_version(&ws);
        assert_ne!(v1, v2);
        let out = invalidate_stale(&ws).expect("invalidate after bible edit");
        assert_eq!(out.version, v2);
        assert_eq!(out.volume, 1);
        assert_eq!(out.characters, 1);
        assert_eq!(out.terms, 1);

        let chars = characters::load(&ws);
        let hina = chars.iter().find(|c| c.id == "hina").expect("hina");
        assert_eq!(hina.memory.provenance, Provenance::Veraltet);
        let kenji = chars.iter().find(|c| c.id == "kenji").expect("kenji");
        assert_eq!(kenji.memory.provenance, Provenance::ConfirmedCanon);
        let terms = glossary::load(&ws);
        assert_eq!(terms[0].memory.provenance, Provenance::Veraltet);

        let second = invalidate_stale(&ws).expect("idempotent invalidate");
        assert_eq!(second.total(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn digest_change_invalidates_and_other_volume_entries_stay_scoped() {
        let (base, ws) = temp_ws("digest");
        write_evidence(&ws, r#"{"version":1}"#, "# Bible\n");
        let foreign = Character {
            id: "foreign".to_string(),
            jp_name: "他巻".to_string(),
            memory: MemoryMeta::guess(CanonTier::Project, "other-version", Some(2), None),
            ..Character::default()
        };
        characters::upsert(&ws, foreign.clone()).expect("seed foreign");
        let mut local = foreign;
        local.id = "local".to_string();
        local.jp_name = "自巻".to_string();
        local.memory = MemoryMeta::guess(CanonTier::Project, current_version(&ws), Some(1), None);
        characters::upsert(&ws, local).expect("seed local");

        // Digest content changed while the bible stayed put.
        write_evidence(&ws, r#"{"version":1,"chapters":{"1":{}}}"#, "# Bible\n");
        let out = invalidate_stale(&ws).expect("invalidate");
        assert_eq!(out.characters, 1, "only the active volume's entry ages");

        let chars = characters::load(&ws);
        let foreign = chars
            .iter()
            .find(|c| c.id == "foreign")
            .expect("foreign present");
        assert_eq!(foreign.memory.provenance, Provenance::Vermutung);
        let local = chars
            .iter()
            .find(|c| c.id == "local")
            .expect("local present");
        assert_eq!(local.memory.provenance, Provenance::Veraltet);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn curator_stamp_is_project_tier_speculation_with_source() {
        let (base, ws) = temp_ws("curator_stamp");
        write_evidence(&ws, r#"{"version":1}"#, "# Bible\n");
        let mut term = GlossaryTerm {
            jp_term: "Harbor".to_string(),
            translated_term: "Hafen".to_string(),
            ..GlossaryTerm::default()
        };
        stamp_curator_term(&ws, &mut term);
        assert_eq!(term.memory.provenance, Provenance::Vermutung);
        assert_eq!(term.memory.canon_tier, CanonTier::Project);
        assert_eq!(term.memory.volume, Some(1));
        assert_eq!(term.memory.version, current_version(&ws));
        assert_eq!(term.memory.source.as_deref(), Some("curator"));

        term.memory.confirm();
        stamp_curator_term(&ws, &mut term);
        assert_eq!(
            term.memory.provenance,
            Provenance::ConfirmedCanon,
            "stamping never downgrades confirmed canon"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
