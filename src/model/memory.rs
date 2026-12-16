//! Hierarchical context memory data model (Roadmap 5.1, part 1).
//!
//! This is *not* a second store: the metadata rides on the existing persisted
//! records (`Character`, `GlossaryTerm`, `ChapterDigest`) and on the derived
//! chunk context (`SourceWindow`). The three orthogonal axes the roadmap asks
//! for are:
//!
//! - [`Provenance`]: confirmed canon vs. model-derived speculation vs. outdated
//!   knowledge;
//! - [`CanonTier`]: the hierarchy level a fact belongs to (project → volume →
//!   chapter → scene → chunk);
//! - [`MemoryMeta::version`]: the digest/bible fingerprint the fact was derived
//!   from, so a digest or bible change invalidates speculative entries without
//!   extra model calls.

use serde::{Deserialize, Serialize};

/// How trustworthy a stored memory fact is.
///
/// `Vermutung` is model-derived working knowledge, `ConfirmedCanon` is
/// human-confirmed or otherwise locked knowledge, and `Veraltet` is a
/// speculative fact whose digest/bible evidence has since changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// Confirmed by a human edit, a terminology lock, or equivalent canon.
    ConfirmedCanon,
    /// Model-derived working knowledge (the conservative default for legacy
    /// records without explicit provenance).
    #[default]
    Vermutung,
    /// Derived from an older digest/bible version and no longer current.
    Veraltet,
}

impl Provenance {
    /// True for confirmed canon (never auto-invalidated).
    pub fn is_canonical(self) -> bool {
        matches!(self, Self::ConfirmedCanon)
    }

    /// True for outdated knowledge (must not be presented as current canon).
    pub fn is_stale(self) -> bool {
        matches!(self, Self::Veraltet)
    }
}

/// Hierarchy level at which a piece of memory is authoritative.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CanonTier {
    /// Project-wide knowledge: `CHARACTERS.md` / `GLOSSARY.md` root entries.
    #[default]
    Project,
    /// Volume-wide knowledge: `VOLUME_BIBLE.md`, volume synopsis/recap.
    Volume,
    /// Per-chapter knowledge: chapter digests and chapter summaries.
    Chapter,
    /// Scene-local knowledge: scene/POV boundaries and local relationships.
    Scene,
    /// Per-chunk context: continuity tails and source windows.
    Chunk,
}

/// Version and provenance stamp attached to an existing memory record.
///
/// All fields are additive and serde-defaulted so existing workspace files
/// load unchanged. `version`/`volume` tie speculative entries to the
/// digest+bible snapshot they were derived from; `ConfirmedCanon` entries are
/// never invalidated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryMeta {
    /// Confidence/source state of the record.
    #[serde(default)]
    pub provenance: Provenance,
    /// Hierarchy level the record belongs to.
    #[serde(default)]
    pub canon_tier: CanonTier,
    /// Digest+bible fingerprint this record was derived from or confirmed
    /// against. Empty for legacy/manual records (never auto-invalidated).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// Volume this evidence was harvested from; project-level roster entries
    /// from another volume are not invalidated by the active volume's change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u32>,
    /// Optional human-readable evidence source (`curator`, `prepass`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl MemoryMeta {
    /// True when every field is at its serialized default (nothing to emit).
    pub fn is_unset(&self) -> bool {
        self.provenance == Provenance::Vermutung
            && self.canon_tier == CanonTier::Project
            && self.version.is_empty()
            && self.volume.is_none()
            && self.source.is_none()
    }

    /// Speculative model-derived metadata at `canon_tier`.
    pub fn guess(
        canon_tier: CanonTier,
        version: impl Into<String>,
        volume: Option<u32>,
        source: Option<&str>,
    ) -> Self {
        Self {
            provenance: Provenance::Vermutung,
            canon_tier,
            version: version.into(),
            volume,
            source: source.map(str::to_string),
        }
    }

    /// Confirm a record as canon. `version`/`source` are retained for audit;
    /// canon is never invalidated by digest/bible changes.
    pub fn confirm(&mut self) {
        self.provenance = Provenance::ConfirmedCanon;
    }

    /// True when `current_version` is known and differs from the version this
    /// speculative record was derived from. Confirmed canon and unversioned
    /// legacy records are never stale; records harvested from another volume
    /// are outside this volume's invalidation scope.
    pub fn is_stale_at(&self, current_version: &str, current_volume: u32) -> bool {
        if self.provenance != Provenance::Vermutung || self.version.is_empty() {
            return false;
        }
        if self.volume.is_some_and(|v| v != current_volume) {
            return false;
        }
        !current_version.is_empty() && self.version != current_version
    }

    /// Effective provenance against the current digest/bible version. A
    /// speculative entry from an older version resolves to [`Provenance::Veraltet`]
    /// even before the marker is persisted.
    pub fn effective_provenance(&self, current_version: &str, current_volume: u32) -> Provenance {
        if self.is_stale_at(current_version, current_volume) {
            Provenance::Veraltet
        } else {
            self.provenance
        }
    }

    /// Persist the stale marker when the evidence changed. Returns `true` only
    /// when this call changed the stored provenance.
    pub fn invalidate_if_stale(&mut self, current_version: &str, current_volume: u32) -> bool {
        if self.provenance == Provenance::Vermutung
            && self.is_stale_at(current_version, current_volume)
        {
            self.provenance = Provenance::Veraltet;
            true
        } else {
            false
        }
    }

    /// Fold an incoming record's metadata into an existing one.
    ///
    /// - an entirely default incoming stamp is a no-op (so callers that do not
    ///   care about memory never wipe stored provenance);
    /// - `ConfirmedCanon` wins over any speculative state;
    /// - a new speculative observation revives `Veraltet` and refreshes the
    ///   version/volume/source evidence;
    /// - an explicit `Veraltet` marker never silently downgrades canon.
    pub fn merge_from(&mut self, incoming: &Self) {
        if incoming.is_unset() {
            return;
        }
        if self.provenance == Provenance::ConfirmedCanon {
            if incoming.canon_tier != CanonTier::default() {
                self.canon_tier = incoming.canon_tier;
            }
            if self.source.is_none() {
                self.source = incoming.source.clone();
            }
            return;
        }
        if incoming.provenance == Provenance::ConfirmedCanon {
            self.provenance = Provenance::ConfirmedCanon;
            self.canon_tier = incoming.canon_tier;
            if !incoming.version.is_empty() {
                self.version = incoming.version.clone();
            }
            if incoming.volume.is_some() {
                self.volume = incoming.volume;
            }
            if incoming.source.is_some() {
                self.source = incoming.source.clone();
            }
            return;
        }
        if incoming.provenance == Provenance::Veraltet
            && incoming.version.is_empty()
            && incoming.volume.is_none()
            && incoming.source.is_none()
        {
            return;
        }
        self.provenance = incoming.provenance;
        if incoming.canon_tier != CanonTier::default() {
            self.canon_tier = incoming.canon_tier;
        }
        if !incoming.version.is_empty() {
            self.version = incoming.version.clone();
        }
        if incoming.volume.is_some() {
            self.volume = incoming.volume;
        }
        if incoming.source.is_some() {
            self.source = incoming.source.clone();
        }
    }
}

/// Deterministic, collision-resistant entity ID from a prefix and stable
/// identity components. Used for persisted entities that lacked an ID
/// (glossary terms); existing character IDs are never rewritten.
pub fn stable_entity_id(prefix: &str, components: &[&str]) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    for component in components {
        hasher.update([0]);
        hasher.update(component.as_bytes());
    }
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('-');
    for byte in &digest[..8] {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_round_trips_and_legacy_defaults_to_speculation() {
        let legacy = r#"{"name":"old"}"#;
        let parsed: MemoryMeta = serde_json::from_str("{}").expect("empty meta parses");
        assert_eq!(parsed.provenance, Provenance::Vermutung);
        assert_eq!(parsed.canon_tier, CanonTier::Project);
        assert!(parsed.is_unset());
        let _ = legacy;

        let canon = MemoryMeta {
            provenance: Provenance::ConfirmedCanon,
            canon_tier: CanonTier::Chapter,
            version: "v1".to_string(),
            volume: Some(2),
            source: Some("manual".to_string()),
        };
        let json = serde_json::to_string(&canon).expect("meta serializes");
        assert!(json.contains("confirmed_canon"));
        assert!(json.contains("chapter"));
        let back: MemoryMeta = serde_json::from_str(&json).expect("meta round-trips");
        assert_eq!(back, canon);
    }

    #[test]
    fn speculative_entries_age_only_on_same_volume_and_canon_survives() {
        let meta = MemoryMeta::guess(CanonTier::Project, "v1", Some(1), Some("curator"));
        assert_eq!(meta.effective_provenance("v2", 1), Provenance::Veraltet);
        assert_eq!(meta.effective_provenance("v2", 2), Provenance::Vermutung);
        assert_eq!(meta.effective_provenance("v1", 1), Provenance::Vermutung);
        assert_eq!(meta.effective_provenance("", 1), Provenance::Vermutung);

        let mut stale = meta.clone();
        assert!(stale.invalidate_if_stale("v2", 1));
        assert_eq!(stale.provenance, Provenance::Veraltet);
        assert!(!stale.invalidate_if_stale("v2", 1), "idempotent");

        let mut canon = meta;
        canon.confirm();
        assert_eq!(
            canon.effective_provenance("v9", 1),
            Provenance::ConfirmedCanon
        );
        assert!(!canon.invalidate_if_stale("v9", 1));
    }

    #[test]
    fn merge_keeps_canon_and_revives_stale_with_new_evidence() {
        let mut canon = MemoryMeta {
            provenance: Provenance::ConfirmedCanon,
            canon_tier: CanonTier::Project,
            version: "v1".to_string(),
            volume: Some(1),
            source: Some("manual".to_string()),
        };
        let guess = MemoryMeta::guess(CanonTier::Project, "v2", Some(1), Some("curator"));
        canon.merge_from(&guess);
        assert_eq!(canon.provenance, Provenance::ConfirmedCanon);
        assert_eq!(
            canon.version, "v1",
            "canon evidence is not rewritten by guesses"
        );

        let mut stale = MemoryMeta::guess(CanonTier::Project, "v1", Some(1), Some("curator"));
        stale.invalidate_if_stale("v2", 1);
        assert_eq!(stale.provenance, Provenance::Veraltet);
        stale.merge_from(&guess);
        assert_eq!(stale.provenance, Provenance::Vermutung);
        assert_eq!(stale.version, "v2");

        let mut untouched = canon.clone();
        let before = untouched.clone();
        untouched.merge_from(&MemoryMeta::default());
        assert_eq!(untouched, before, "default stamp is a no-op");
    }

    #[test]
    fn stable_entity_id_is_deterministic_and_scope_sensitive() {
        let a = stable_entity_id("term", &["magic", "concept"]);
        let b = stable_entity_id("term", &["magic", "concept"]);
        let other_category = stable_entity_id("term", &["magic", "item"]);
        let other_source = stable_entity_id("term", &["mana", "concept"]);
        assert_eq!(a, b);
        assert!(a.starts_with("term-"));
        assert_ne!(a, other_category);
        assert_ne!(a, other_source);
    }
}
