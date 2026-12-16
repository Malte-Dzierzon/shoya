//! Character roster rendering unit tests.

use super::*;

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

#[test]
fn context_blurb_hides_thai_only_aliases() {
    let mut amano = ch("amano", "雨野景太", "อามาโนะ เคย์ตะ", Some("Amano Keita"));
    amano.aliases = vec![
        "ケータ".into(),
        "เคตะ".into(),
        "อามาโนะคุง".into(),
        "Amano-kun".into(),
    ];

    let blurb = render_context_blurb(&[amano]);

    assert!(blurb.contains("ケータ"));
    assert!(blurb.contains("Amano-kun"));
    assert!(
        !blurb.contains("เคตะ") && !blurb.contains("อามาโนะคุง"),
        "Thai target variants must not be shown as source aliases:\n{blurb}"
    );
}

#[test]
fn context_blurb_marks_aliases_as_identity_not_full_name_commands() {
    let mut karen = ch(
        "tendou-karen",
        "天道カレン",
        "เทนโด คาเรน",
        Some("Tendou Karen"),
    );
    karen.aliases = vec!["天道".into()];

    let blurb = render_context_blurb(&[karen]);

    assert!(
        blurb.contains("天道カレン (=คนเดียวกัน: 天道) → เทนโด คาเรน"),
        "alias should be shown as same-person context:\n{blurb}"
    );
    assert!(
        blurb.contains("ห้ามขยายผิวคำสั้น"),
        "context must tell agents not to expand short source surfaces to full names:\n{blurb}"
    );
    assert!(
        blurb.contains("รูปไทยสั้น"),
        "context must allow short Thai surfaces for short source mentions:\n{blurb}"
    );
}

#[test]
fn german_character_blurb_uses_german_wording() {
    let elena = ch("elena-marsh", "エレナ・マーシュ", "Elena Marsh", None);

    let blurb = render_context_blurb_for_language(&[elena], TargetLanguage::German);

    assert!(blurb.contains("Figuren —"));
    assert!(blurb.contains("エレナ・マーシュ→Elena Marsh"));
    assert!(!blurb.contains("รูปไทยสั้น"));
}
