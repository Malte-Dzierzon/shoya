//! Character matching unit tests.

use super::*;
use crate::model::Relationship;

fn ch(id: &str, jp: &str, translated: &str, romaji: Option<&str>) -> Character {
    Character {
        id: id.into(),
        jp_name: jp.into(),
        translated_name: translated.into(),
        romaji: romaji.map(|s| s.to_string()),
        gender: None,
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: Vec::new(),
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    }
}

fn styled(id: &str, speech_style: &str) -> Character {
    Character {
        speech_style: Some(speech_style.into()),
        ..ch(id, "テスト", "Test", None)
    }
}

/// TEIL 2: an explicit `Register: Du|Sie` marker on the persona parses to
/// the matching rule; the legacy style synonyms keep working.

#[test]
fn alignment_candidates_skip_the_incoming_entry_and_its_own_name() {
    let roster = vec![
        ch("hina", "陽菜", "ฮินะ", None),
        ch("haru", "ハル", "ฮารุ", None),
    ];
    let candidates = alignment_candidates(&roster, &ch("hina", "陽菜", "ฮินะ", None));
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, "haru");
}

/// TEIL 2: an explicit `Register: Du|Sie` marker on the persona parses to
/// the matching rule; the legacy style synonyms keep working.
#[test]
fn persona_register_parses_explicit_marker_and_synonyms() {
    assert_eq!(
        persona_register(&styled("a", "ruhig, förmlich (Register: Sie)")),
        Some(PersonaRegister::Sie)
    );
    assert_eq!(
        persona_register(&styled("b", "Register: Du, lockerer Ton")),
        Some(PersonaRegister::Du)
    );
    assert_eq!(
        persona_register(&styled("c", "siezt Fremde grundsätzlich")),
        Some(PersonaRegister::Sie)
    );
    assert_eq!(
        persona_register(&styled("d", "duzt enge Freunde")),
        Some(PersonaRegister::Du)
    );
    assert_eq!(persona_register(&ch("e", "テスト", "Test", None)), None);
}

/// TEIL 2: the relationship entry carries a directed rule (e.g. Klein
/// duzt Morio but siezt the world).
#[test]
fn relationship_register_parses_directed_rule() {
    let mut klein = styled("klein", "distanziert (Register: Sie)");
    klein.relationships.push(Relationship {
        target_id: "morio".into(),
        relation: "Kindheitsfreund (Register: Du)".into(),
    });
    assert_eq!(
        relationship_register(&klein, "morio"),
        Some(PersonaRegister::Du)
    );
    assert_eq!(relationship_register(&klein, "fremder"), None);
}

/// TEIL 2: directed relationship beats persona default; the speaker's
/// persona default beats the addressee's fallback.
#[test]
fn expected_register_prefers_relationship_then_speaker() {
    let mut klein = styled("klein", "distanziert (Register: Sie)");
    klein.relationships.push(Relationship {
        target_id: "morio".into(),
        relation: "Kindheitsfreund (Register: Du)".into(),
    });
    let morio = styled("morio", "höflich (Register: Sie)");

    assert_eq!(
        expected_register(Some(&klein), Some(&morio)),
        Some(PersonaRegister::Du),
        "directed relationship wins"
    );
    let stranger = ch("x", "テスト", "X", None);
    assert_eq!(
        expected_register(Some(&klein), Some(&stranger)),
        Some(PersonaRegister::Sie),
        "speaker persona default applies without a directed entry"
    );
    assert_eq!(
        expected_register(None, Some(&morio)),
        Some(PersonaRegister::Sie),
        "addressee persona is the fallback"
    );
    assert_eq!(expected_register(None, None), None);
}

#[test]
fn curator_append_notes_adds_without_clobber_or_register_flip() {
    let mut c = ch("c1", "Name", "Name-T", None);
    curator_append_notes(&mut c, "  ");
    assert!(c.notes.is_none());
    curator_append_notes(&mut c, "Register: Sie\nveteran");
    curator_append_notes(&mut c, "veteran\nRegister: Du\nwears blue");
    let notes: &str = c.notes.as_deref().unwrap_or_default();
    assert!(notes.contains("veteran"), "{notes}");
    assert!(notes.contains("wears blue"), "{notes}");
    assert!(notes.contains("Register: Sie"), "{notes}");
    assert!(!notes.contains("Register: Du"), "{notes}");
    assert_eq!(notes.lines().filter(|l| l.trim() == "veteran").count(), 1);
}
