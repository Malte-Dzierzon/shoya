//! Character roster storage unit tests.

use super::*;
use crate::model::Relationship;
use crate::workspace::characters::render_context_blurb;

fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "honya_chars_{tag}_{}_{}",
        std::process::id(),
        stamp
    ));
    std::fs::create_dir_all(&base).unwrap();
    let ws = Workspace::new(base.clone(), 1);
    (base, ws)
}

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

fn find<'a>(chars: &'a [Character], id: &str) -> Option<&'a Character> {
    chars.iter().find(|c| c.id == id)
}

/// `upsert` only ever adds an alias, so removing one in the edit form did
/// nothing. A human edit is authoritative about what is no longer there.
#[test]
fn replace_removes_an_alias_that_upsert_would_have_kept() {
    let (base, ws) = temp_ws("replace_removes");
    let seeded = Character {
        id: "char-1".into(),
        jp_name: "白井心愛".into(),
        translated_name: "ชิราอิ โคโคอะ".into(),
        aliases: vec!["心愛".into(), "ここあ".into()],
        notes: Some("a note".into()),
        honorific: Some("ちゃん".into()),
        ..Character::default()
    };
    upsert(&ws, seeded.clone()).unwrap();

    let trimmed = Character {
        aliases: vec!["心愛".into()],
        notes: None,
        ..seeded.clone()
    };
    upsert(&ws, trimmed.clone()).unwrap();
    let kept = &load(&ws)[0];
    assert_eq!(kept.aliases.len(), 2, "merging cannot remove");
    assert_eq!(kept.notes.as_deref(), Some("a note"));

    replace(&ws, trimmed).unwrap();
    let after = &load(&ws)[0];
    assert_eq!(after.aliases, vec!["心愛".to_string()]);
    assert_eq!(after.notes, None);
    assert_eq!(
        after.honorific.as_deref(),
        Some("ちゃん"),
        "a field the form carries is still written back"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Address forms union, search, and render with per-form translations.
#[test]
fn also_called_preserves_each_translated_name() {
    use crate::model::AltName;
    let (base, ws) = temp_ws("also_called");
    let mut yuu = ch("yuu", "結城勇", "ยูกิ ยู", Some("Yuuki Yuu"));
    yuu.also_called = vec![AltName {
        jp: "ユウ".into(),
        translated_name: "ยู".into(),
        by: Some("เพื่อนสนิท".into()),
    }];
    upsert(&ws, yuu).unwrap();

    let mut again = ch("yuu", "結城勇", "ยูกิ ยู", None);
    again.also_called = vec![AltName {
        jp: "お兄ちゃん".into(),
        translated_name: "พี่".into(),
        by: None,
    }];
    upsert(&ws, again).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 1, "alt-names must not spawn duplicate entries");
    let c = &chars[0];
    assert_eq!(c.also_called.len(), 2, "alt-names union, not clobber");

    assert!(get(&ws, Some("ユウ"), None).iter().any(|c| c.id == "yuu"));

    let blurb = render_context_blurb(&chars);
    assert!(blurb.contains("ユウ→ยู"), "alt Thai shown:\n{blurb}");
    assert!(
        blurb.contains("お兄ちゃん→พี่"),
        "sister's name shown:\n{blurb}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_character_block_loads_then_rewrites_neutral_keys() {
    let (base, ws) = temp_ws("legacy_block");
    std::fs::write(
            ws.characters_md(),
            r#"# Characters

<!-- honya:data
{"characters":[{"id":"rin","jp_name":"鈴","thai_name":"ริน","also_called":[{"jp":"鈴ちゃん","thai":"รินจัง"}]}]}
honya:data -->
"#,
        )
        .unwrap();

    let loaded = load(&ws);
    assert_eq!(loaded[0].translated_name, "ริน");
    assert_eq!(loaded[0].also_called[0].translated_name, "รินจัง");
    upsert(&ws, loaded[0].clone()).unwrap();

    let rewritten = std::fs::read_to_string(ws.characters_md()).unwrap();
    assert!(rewritten.contains("\"translated_name\""));
    assert!(!rewritten.contains("\"thai_name\""));
    assert!(!rewritten.contains("\"thai\""));
    let _ = std::fs::remove_dir_all(&base);
}

/// Same written JP name under two different ids → one entry (always safe).
#[test]
fn upsert_exact_jp_dedup() {
    let (base, ws) = temp_ws("exact_jp");
    upsert(&ws, ch("yuu1", "勇", "ยู", Some("Yuu"))).unwrap();
    let out = upsert(&ws, ch("yuu2", "勇", "ยู", Some("Yuu"))).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 1, "identical JP form must not duplicate");
    assert!(matches!(out, CharacterUpsertOutcome::Merged { .. }));
    let _ = std::fs::remove_dir_all(&base);
}

/// Agent upserts preserve established Thai names but set first sightings.
#[test]
fn keep_translation_preserves_established_name() {
    let (base, ws) = temp_ws("keep_translation");
    upsert_keep_translation(
        &ws,
        ch("yuu", "勇", "ยู", Some("Yuu")),
        &Alignment::default(),
    )
    .unwrap();
    upsert_keep_translation(
        &ws,
        ch("yuu", "勇", "ยูว์", Some("Yuu")),
        &Alignment::default(),
    )
    .unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 1);
    assert_eq!(
        chars[0].translated_name, "ยู",
        "established Thai name must stick"
    );

    upsert_keep_translation(
        &ws,
        ch("miya", "未夜", "มิยะ", Some("Miya")),
        &Alignment::default(),
    )
    .unwrap();
    assert_eq!(find(&load(&ws), "miya").unwrap().translated_name, "มิยะ");
    let _ = std::fs::remove_dir_all(&base);
}

/// A bare form already recorded as an alias routes future upserts to the canonical entry.
#[test]
fn upsert_alias_dedup() {
    let (base, ws) = temp_ws("alias");
    let mut full = ch("aritsuki-yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"));
    full.aliases = vec!["勇".into()];
    upsert(&ws, full).unwrap();

    let out = upsert(&ws, ch("bare", "勇", "ยู", Some("Yuu"))).unwrap();
    let chars = load(&ws);
    assert_eq!(chars.len(), 1, "alias hit must merge, not insert");
    assert!(matches!(out, CharacterUpsertOutcome::Merged { .. }));
    let _ = std::fs::remove_dir_all(&base);
}

/// Klein Moretti → bare "Klein" merges into the same entry: the live
/// slip-through case at the CHARACTERS.md storage level.
#[test]
fn bare_given_name_merges_into_full_entry() {
    let (base, ws) = temp_ws("klein");
    let mut full = ch("klein-moretti", "Klein Moretti", "Klein Moretti", None);
    full.aliases = vec!["Klein".into()];
    upsert(&ws, full).unwrap();

    let out = upsert(&ws, ch("bare", "Klein", "Klein", None)).unwrap();
    let chars = load(&ws);
    assert_eq!(chars.len(), 1, "alias hit must merge, not insert");
    assert!(matches!(out, CharacterUpsertOutcome::Merged { .. }));
    assert_eq!(chars[0].jp_name, "Klein Moretti");
    let _ = std::fs::remove_dir_all(&base);
}

/// 勇 → 有月勇: one unambiguous surname+given pair auto-merges, bare form becomes an alias.
#[test]
fn auto_merge_suffix_unambiguous() {
    let (base, ws) = temp_ws("suffix");
    upsert(&ws, ch("af", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"))).unwrap();
    let out = upsert(&ws, ch("bare", "勇", "ยู", Some("Yuu"))).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 1);
    assert!(matches!(out, CharacterUpsertOutcome::Merged { .. }));
    let yuu = &chars[0];
    assert_eq!(yuu.jp_name, "有月勇", "fuller name stays canonical");
    assert_eq!(
        yuu.translated_name, "อาริทสึกิ ยู",
        "shorter variant's Thai must not win"
    );
    assert!(yuu.aliases.iter().any(|a| a == "勇"));
    let _ = std::fs::remove_dir_all(&base);
}

/// Bare name first; later full name becomes canonical.
#[test]
fn auto_merge_adopts_fuller_name() {
    let (base, ws) = temp_ws("fuller");
    upsert(&ws, ch("yuu", "勇", "ยู", Some("Yuu"))).unwrap();
    upsert(&ws, ch("af", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"))).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 1);
    let yuu = &chars[0];
    assert_eq!(yuu.id, "yuu", "surviving id is stable");
    assert_eq!(yuu.jp_name, "有月勇");
    assert!(yuu.aliases.iter().any(|a| a == "勇"));
    let _ = std::fs::remove_dir_all(&base);
}

/// Shared given name across two people is ambiguous, so suggest only.
#[test]
fn ambiguous_suffix_is_suggest_only() {
    let (base, ws) = temp_ws("ambiguous");
    upsert(
        &ws,
        ch("a", "源道寺朝華", "เกนโดจิ อาซากะ", Some("Gendouji Asaka")),
    )
    .unwrap();
    upsert(
        &ws,
        ch("b", "香坂朝華", "โคซากะ อาซากะ", Some("Kousaka Asaka")),
    )
    .unwrap();
    let out = upsert(&ws, ch("c", "朝華", "อาซากะ", Some("Asaka"))).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 3, "ambiguous match must not auto-merge");
    match out {
        CharacterUpsertOutcome::InsertedWithCandidates { candidates, .. } => {
            assert_eq!(candidates.len(), 2);
        }
        other => panic!("expected suggestions, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// Same reading but different kanji suggests only.
#[test]
fn reading_match_is_suggest_only() {
    let (base, ws) = temp_ws("reading");
    upsert(&ws, ch("miya", "みや", "มิยะ", Some("Miya"))).unwrap();
    let out = upsert(&ws, ch("miya2", "未夜", "มิยะ", Some("Miya"))).unwrap();

    let chars = load(&ws);
    assert_eq!(chars.len(), 2, "homophone/alt-kanji must not auto-merge");
    match out {
        CharacterUpsertOutcome::InsertedWithCandidates { candidates, .. } => {
            assert_eq!(candidates, vec!["miya".to_string()]);
        }
        other => panic!("expected suggestions, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// Homophones with no surface overlap are reported, not fused.
#[test]
fn homophone_not_auto_merged() {
    let (base, ws) = temp_ws("homophone");
    upsert(&ws, ch("a", "雪", "ยูกิ", Some("Yuki"))).unwrap();
    let out = upsert(&ws, ch("b", "幸", "ยูกิ", Some("Yuki"))).unwrap();

    assert_eq!(load(&ws).len(), 2);
    assert!(matches!(
        out,
        CharacterUpsertOutcome::InsertedWithCandidates { .. }
    ));
    let _ = std::fs::remove_dir_all(&base);
}

/// merge() folds, aliases the old forms, and repoints inbound relationships.
#[test]
fn merge_repoints_relationships() {
    let (base, ws) = temp_ws("merge_rel");
    upsert(&ws, ch("a", "天", "เท็น", None)).unwrap();
    upsert(&ws, ch("b-old", "B", "บี", None)).unwrap();
    upsert(&ws, ch("b", "本田B", "ฮอนดะ บี", Some("Honda B"))).unwrap();
    let mut c = ch("c", "C", "ซี", None);
    c.relationships = vec![Relationship {
        target_id: "b-old".into(),
        relation: "friend".into(),
    }];
    upsert(&ws, c).unwrap();

    // 本田B vs B form a surname+given pair, but no romaji on B-old, so they did NOT
    // auto-merge; consolidate explicitly.
    assert!(merge(&ws, "b-old", "b").unwrap());

    let chars = load(&ws);
    assert!(find(&chars, "b-old").is_none(), "from entry removed");
    let b = find(&chars, "b").expect("survivor present");
    assert!(b.aliases.iter().any(|a| a == "B"), "old form aliased");
    let cc = find(&chars, "c").unwrap();
    assert_eq!(cc.relationships[0].target_id, "b", "inbound ref repointed");
    let _ = std::fs::remove_dir_all(&base);
}

/// merge() is a no-op on equal ids or a missing endpoint.
#[test]
fn merge_noop() {
    let (base, ws) = temp_ws("merge_noop");
    upsert(&ws, ch("a", "甲", "เอ", None)).unwrap();
    assert!(!merge(&ws, "a", "a").unwrap());
    assert!(!merge(&ws, "missing", "a").unwrap());
    assert_eq!(load(&ws).len(), 1);
    let _ = std::fs::remove_dir_all(&base);
}

/// get() matches alias forms, not just jp_name/translated_name.
#[test]
fn get_finds_by_alias() {
    let (base, ws) = temp_ws("get_alias");
    let mut full = ch("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"));
    full.aliases = vec!["勇".into()];
    upsert(&ws, full).unwrap();

    let hits = get(&ws, Some("勇"), None);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "yuu");
    let _ = std::fs::remove_dir_all(&base);
}

/// An upsert that carries no aliases (e.g. a Lexicon edit) must not wipe existing ones.
#[test]
fn upsert_keeps_existing_aliases() {
    let (base, ws) = temp_ws("keep_alias");
    let mut full = ch("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"));
    full.aliases = vec!["勇".into()];
    upsert(&ws, full).unwrap();

    // Same canonical name, empty aliases, new note.
    let mut edit = ch("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"));
    edit.notes = Some("28 ปี".into());
    upsert(&ws, edit).unwrap();

    let chars = load(&ws);
    let yuu = find(&chars, "yuu").unwrap();
    assert_eq!(yuu.aliases, vec!["勇".to_string()], "aliases preserved");
    assert_eq!(yuu.notes.as_deref(), Some("28 ปี"));
    let _ = std::fs::remove_dir_all(&base);
}

/// LLM callers send `""` for params they don't use — a blank id/query must not
/// filter everything out (the "read 0 character(s)" bug).
#[test]
fn get_ignores_blank_id_and_query() {
    let (base, ws) = temp_ws("get_blank");
    upsert(&ws, ch("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"))).unwrap();
    upsert(&ws, ch("miya", "みや", "มิยะ", Some("Miya"))).unwrap();

    assert_eq!(get(&ws, Some(""), Some("")).len(), 2);
    assert_eq!(get(&ws, Some("勇"), Some("  ")).len(), 1);
    assert_eq!(get(&ws, None, None).len(), 2);
    let _ = std::fs::remove_dir_all(&base);
}

/// A name passed as `id` with no exact id hit degrades to a substring match.
#[test]
fn get_id_falls_back_to_name_match() {
    let (base, ws) = temp_ws("get_id_fallback");
    upsert(&ws, ch("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"))).unwrap();

    let hits = get(&ws, None, Some("有月勇"));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "yuu");
    let _ = std::fs::remove_dir_all(&base);
}

/// Queries with spaces/separators match stored names without them (桐島 朱夏 → 桐島朱夏).
#[test]
fn get_query_is_whitespace_insensitive() {
    let (base, ws) = temp_ws("get_spaced");
    upsert(
        &ws,
        ch("shuka", "桐島朱夏", "คิริชิมะ ชูคะ", Some("Kirishima Shuka")),
    )
    .unwrap();

    assert_eq!(get(&ws, Some("桐島 朱夏"), None).len(), 1);
    assert_eq!(get(&ws, Some("kirishima shuka"), None).len(), 1);
    assert_eq!(get(&ws, Some("ชูคะ"), None).len(), 1);
    let _ = std::fs::remove_dir_all(&base);
}

/// The Orchestrator searches "by reading": kana queries must reach the stored
/// romaji, and romaji queries must reach kana-only names.
#[test]
fn get_matches_kana_reading_against_romaji() {
    let (base, ws) = temp_ws("get_reading");
    upsert(&ws, ch("nonoka", "乃々香", "โนโนกะ", Some("Nonoka"))).unwrap();
    let mut sumomo = ch("sumomo", "日比野すもも", "ฮิบิโนะ สึโมโมะ", None);
    sumomo.aliases = vec!["すもも".into()];
    upsert(&ws, sumomo).unwrap();

    assert_eq!(get(&ws, Some("ののか"), None).len(), 1, "hiragana reading");
    assert_eq!(get(&ws, Some("ノノカ"), None).len(), 1, "katakana reading");
    assert_eq!(
        get(&ws, Some("sumomo"), None).len(),
        1,
        "romaji vs kana name"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A surface form with an honorific still finds the bare stored name.
#[test]
fn get_matches_query_with_honorific() {
    let (base, ws) = temp_ws("get_honorific");
    let mut shuka = ch("shuka", "桐島朱夏", "คิริชิมะ ชูคะ", Some("Kirishima Shuka"));
    shuka.aliases = vec!["朱夏".into()];
    upsert(&ws, shuka).unwrap();
    upsert(&ws, ch("naruse", "成瀬", "นารุเสะ", Some("Naruse"))).unwrap();

    assert_eq!(get(&ws, Some("朱夏ちゃん"), None).len(), 1);
    assert_eq!(get(&ws, Some("桐島朱夏さん"), None).len(), 1);
    assert_eq!(get(&ws, Some("成瀬先生"), None).len(), 1);
    let _ = std::fs::remove_dir_all(&base);
}

/// Old CHARACTERS.md without an `aliases` field loads, and empty aliases never serialize.
#[test]
fn serde_back_compat_for_aliases() {
    let json = r#"{"characters":[{"id":"a","jp_name":"A","translated_name":"เอ"}]}"#;
    let block: CharactersBlock = serde_json::from_str(json).unwrap();
    assert_eq!(block.characters.len(), 1);
    assert!(block.characters[0].aliases.is_empty());

    let round = serde_json::to_string(&block).unwrap();
    assert!(
        !round.contains("aliases"),
        "empty aliases must be skipped on serialize: {round}"
    );
}

/// The case name matching cannot reach: a nickname sharing no surface with
/// the full name already on the roster.
#[test]
fn a_judged_match_merges_a_nickname_onto_the_full_name() {
    let (_base, ws) = temp_ws("align_same_as");
    upsert(
        &ws,
        ch(
            "takahashi-hina",
            "高橋陽菜",
            "ทาคาฮาชิ ฮินะ",
            Some("Takahashi Hina"),
        ),
    )
    .unwrap();

    let unaligned = upsert(&ws, ch("haru", "ハル", "ฮารุ", None)).unwrap();
    assert_eq!(
        unaligned,
        CharacterUpsertOutcome::Inserted,
        "name matching has nothing to go on here, which is the point"
    );

    let (_base, ws) = temp_ws("align_same_as_judged");
    upsert(
        &ws,
        ch(
            "takahashi-hina",
            "高橋陽菜",
            "ทาคาฮาชิ ฮินะ",
            Some("Takahashi Hina"),
        ),
    )
    .unwrap();
    let outcome = upsert_aligned(
        &ws,
        ch("haru", "ハル", "ฮารุ", None),
        &Alignment {
            same_as: Some("takahashi-hina".to_string()),
            ..Alignment::default()
        },
    )
    .unwrap();
    assert_eq!(
        outcome,
        CharacterUpsertOutcome::Merged {
            into_id: "takahashi-hina".to_string()
        }
    );
    assert_eq!(
        load(&ws).len(),
        1,
        "the duplicate must not reach the roster"
    );
}

/// Merging the wrong pair corrupts every linked fact, so a confident "this
/// is someone new" has to be able to hold back a weak name match.
#[test]
fn a_ruled_out_entry_does_not_auto_merge_on_a_name_suffix() {
    let seed = ch("arituki-yuu", "有月勇", "อาริซึกิ ยู", Some("Aritsuki Yuu"));
    let incoming = ch("yuu", "勇", "ยู", Some("Yuu"));

    let (_base, ws) = temp_ws("align_suffix_merges");
    upsert(&ws, seed.clone()).unwrap();
    assert_eq!(
        upsert(&ws, incoming.clone()).unwrap(),
        CharacterUpsertOutcome::Merged {
            into_id: "arituki-yuu".to_string()
        },
        "precondition: the suffix rule auto-merges this pair on its own"
    );

    let (_base, ws) = temp_ws("align_suffix_ruled_out");
    upsert(&ws, seed).unwrap();
    let outcome = upsert_aligned(
        &ws,
        incoming,
        &Alignment {
            ruled_out: vec!["arituki-yuu".to_string()],
            ..Alignment::default()
        },
    )
    .unwrap();
    assert_eq!(outcome, CharacterUpsertOutcome::Inserted);
    assert_eq!(
        load(&ws).len(),
        2,
        "a second Yuu is a duplicate, not a corruption"
    );
}

#[test]
fn a_maybe_surfaces_as_a_merge_candidate_without_merging() {
    let (_base, ws) = temp_ws("align_maybe");
    upsert(&ws, ch("takahashi-hina", "高橋陽菜", "ทาคาฮาชิ ฮินะ", None)).unwrap();
    let outcome = upsert_aligned(
        &ws,
        ch("senpai", "先輩", "รุ่นพี่", None),
        &Alignment {
            maybe: vec!["takahashi-hina".to_string()],
            ..Alignment::default()
        },
    )
    .unwrap();
    assert_eq!(
        outcome,
        CharacterUpsertOutcome::InsertedWithCandidates {
            id: "senpai".to_string(),
            candidates: vec!["takahashi-hina".to_string()],
        }
    );
}

/// An exact written name can never be two different people, so no judgement
/// is consulted there.
#[test]
fn an_exact_name_merge_ignores_a_contrary_alignment() {
    let (_base, ws) = temp_ws("align_exact_wins");
    upsert(&ws, ch("hina", "陽菜", "ฮินะ", None)).unwrap();
    let outcome = upsert_aligned(
        &ws,
        ch("hina-2", "陽菜", "ฮินะ", None),
        &Alignment {
            ruled_out: vec!["hina".to_string()],
            ..Alignment::default()
        },
    )
    .unwrap();
    assert_eq!(
        outcome,
        CharacterUpsertOutcome::Merged {
            into_id: "hina".to_string()
        }
    );
}

/// Curator updates are additive: aliases append, notes append without
/// flipping the established register marker, relationships union, and the
/// established translated name is never rewritten.
#[test]
fn curator_apply_update_merges_additively_without_clobber() {
    let (_base, ws) = temp_ws("curator_additive");
    let mut seed = ch("c1", "Full Name", "Etabliert", None);
    seed.notes = Some("Register: Sie\nveteran of the north road".to_string());
    if upsert(&ws, seed).is_err() {
        panic!("seed upsert failed");
    }
    let rels = vec![Relationship {
        target_id: "c2".to_string(),
        relation: "rival".to_string(),
    }];
    match curator_apply_update(
        &ws,
        "c1",
        &["Short".to_string()],
        Some("Register: Du\nwears a blue coat"),
        &rels,
    ) {
        Ok(true) => {}
        other => {
            panic!("wanted applied update, got {other:?}");
        }
    }
    let got = get(&ws, None, Some("c1"));
    assert_eq!(got.len(), 1, "one entry, got {got:?}");
    let c = &got[0];
    assert_eq!(c.translated_name, "Etabliert");
    assert!(
        c.aliases.iter().any(|a| a == "Short"),
        "alias appended: {:?}",
        c.aliases
    );
    let notes: &str = c.notes.as_deref().unwrap_or_default();
    assert!(notes.contains("veteran of the north road"), "{notes}");
    assert!(notes.contains("wears a blue coat"), "{notes}");
    assert!(notes.contains("Register: Sie"), "{notes}");
    assert!(
        !notes.contains("Register: Du"),
        "register must not flip: {notes}"
    );
    assert!(
        c.relationships
            .iter()
            .any(|r| r.target_id == "c2" && r.relation == "rival"),
        "relationship unioned: {:?}",
        c.relationships
    );
    match curator_apply_update(&ws, "absent", &[], None, &[]) {
        Ok(false) => {}
        other => panic!("missing id must be a no-op: {other:?}"),
    }
}

/// Repro (B4 lost update): parallel chapter tasks upsert distinct characters
/// into the same CHARACTERS.md. Without serialized load→modify→save,
/// last-writer-wins silently drops the neighbour chapter's entries.
#[test]
fn concurrent_upserts_of_distinct_characters_all_survive() {
    let (base, ws) = temp_ws("concurrent_upserts");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    std::thread::scope(|scope| {
        for t in 0..8 {
            let barrier = barrier.clone();
            let ws = &ws;
            scope.spawn(move || {
                barrier.wait();
                for i in 0..15 {
                    upsert(
                        ws,
                        ch(
                            &format!("char-{t}-{i}"),
                            &format!("人名{t}-{i}"),
                            &format!("Name{t}-{i}"),
                            None,
                        ),
                    )
                    .unwrap();
                }
            });
        }
    });
    let chars = load(&ws);
    assert_eq!(
        chars.len(),
        120,
        "every concurrent upsert must survive: {chars:?}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_blank_character_id_gets_a_stable_derived_id() {
    let (base, ws) = temp_ws("legacy_id");
    std::fs::write(
        ws.characters_md(),
        r#"# Characters

<!-- honya:data
{"characters":[{"id":"","jp_name":"高橋陽菜","translated_name":"ทาคาฮาชิ ฮินะ"}]}
honya:data -->
"#,
    )
    .unwrap();
    let first = load(&ws);
    assert_eq!(first.len(), 1);
    assert!(
        !first[0].id.is_empty(),
        "legacy rows without an id get a deterministic one on load"
    );
    let id = first[0].id.clone();
    assert_eq!(load(&ws)[0].id, id, "derived id is stable across loads");

    let outcome = upsert(&ws, ch("", "高橋陽菜", "ทาคาฮาชิ ฮินะ", None)).expect("upsert legacy row");
    assert!(
        matches!(outcome, CharacterUpsertOutcome::Merged { into_id } if into_id == id),
        "same surface merges into the stable id instead of duplicating"
    );
    assert_eq!(load(&ws).len(), 1);
    let _ = std::fs::remove_dir_all(&base);
}
