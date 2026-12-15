//! Curator write-guard: the lore Curator's automatic glossary path.
//!
//! The Curator only ever adds. Rows under a human control
//! ([`crate::workspace::glossary::blocks_automatic_update`]: hard locks, forbidden rules,
//! context-dependent rules, legacy `protected`) are never rewritten by an
//! automatic turn — the attempt resolves to
//! [`crate::workspace::glossary::GlossaryUpsertOutcome::Protected`] and the established rendering
//! stays on disk. Persona separation comes from the compound
//! `(source, persona)` key the file layer already enforces, so the guard
//! itself stays key-agnostic.

use super::{GlossaryUpsertOutcome, blocks_automatic_update, upsert_with_options};
use crate::model::GlossaryTerm;
use crate::workspace::Workspace;

/// True when the Curator may automatically file a term next to `existing`.
/// Controlled rows (hard lock, forbidden, context-dependent, legacy
/// `protected`) are human terminology locks and always refuse.
pub fn curator_may_write(existing: &GlossaryTerm) -> bool {
    !blocks_automatic_update(existing)
}

/// Curator-safe upsert: the automatic path with `force = false`, so
/// protected rows and established renderings are kept and logged instead of
/// overwritten. Only an explicit human/coherence edit bypasses the guard.
pub fn curator_upsert(
    ws: &Workspace,
    term: GlossaryTerm,
) -> std::io::Result<GlossaryUpsertOutcome> {
    upsert_with_options(ws, term, false)
}

#[cfg(test)]
mod tests {
    use crate::model::{GlossaryTerm, TermPolicy};
    use crate::workspace::Workspace;
    use crate::workspace::domain::glossary::{GlossaryUpsertOutcome, load, upsert};

    use super::{curator_may_write, curator_upsert};

    fn temp_ws(tag: &str) -> Option<(std::path::PathBuf, Workspace)> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let base = std::env::temp_dir().join(format!(
            "honya_curator_guard_{tag}_{}_{}",
            std::process::id(),
            stamp.as_nanos()
        ));
        if std::fs::create_dir_all(&base).is_err() {
            return None;
        }
        Some((base.clone(), Workspace::new(base, 1)))
    }

    fn term(jp: &str, translated: &str, policy: Option<TermPolicy>) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.to_string(),
            translated_term: translated.to_string(),
            policy,
            ..Default::default()
        }
    }

    #[test]
    fn curator_guard_blocks_protected_auto_overwrite() {
        let Some((_dir, ws)) = temp_ws("protected") else {
            return;
        };
        // Manual path files the human-confirmed lock.
        let mut locked = term("Guild", "Gilde", Some(TermPolicy::HardLocked));
        locked.protected = Some(true);
        if upsert(&ws, locked).is_err() {
            panic!("manual upsert of protected fixture failed");
        }
        // Automatic curator turn suggesting another rendering is refused.
        match curator_upsert(&ws, term("Guild", "Zunft", None)) {
            Ok(GlossaryUpsertOutcome::Protected {
                existing,
                conflict: _,
            }) => {
                assert_eq!(existing.translated_term, "Gilde");
            }
            other => panic!("protected row must refuse curator write: {other:?}"),
        }
        // Established rendering is untouched on disk.
        let kept = load(&ws);
        let mut found = false;
        for t in &kept {
            if t.jp_term == "Guild" {
                found = true;
                assert_eq!(t.translated_term, "Gilde");
            }
        }
        assert!(found, "protected fixture survived: {kept:?}");
    }

    #[test]
    fn curator_upsert_adds_without_clobbering_established_name() {
        let Some((_dir, ws)) = temp_ws("additive") else {
            return;
        };
        if curator_upsert(&ws, term("Harbor", "Hafen", None)).is_err() {
            panic!("curator insert failed");
        }
        // Same key, empty rendering plus a gloss: additive merge keeps the name.
        let mut glossed = term("Harbor", "", None);
        glossed.gloss = Some("docks district".to_string());
        match curator_upsert(&ws, glossed) {
            Ok(GlossaryUpsertOutcome::Updated) => {}
            other => panic!("wanted additive update, got {other:?}"),
        }
        let mut found = false;
        for t in load(&ws) {
            if t.jp_term == "Harbor" {
                found = true;
                assert_eq!(t.translated_term, "Hafen");
                assert_eq!(t.gloss.as_deref(), Some("docks district"));
            }
        }
        assert!(found, "additive term present");
    }

    #[test]
    fn curator_may_write_mirrors_automatic_update_lock() {
        let locked = term("Gate", "Tor", Some(TermPolicy::HardLocked));
        assert!(!curator_may_write(&locked));
        let open = term("Gate", "Tor", None);
        assert!(curator_may_write(&open));
    }
}
