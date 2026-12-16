//! Read-summary helper plus `WorkspaceTools` (`ToolExecutor` adapter).

use std::path::PathBuf;

use async_trait::async_trait;

use crate::llm::decisions::SystemOneHandle;
use crate::llm::tool_loop::ToolExecutor;
use crate::model::EventTx;
use crate::workspace::Workspace;

use super::{ToolCtx, dispatch_tool};

/// ` for 「needle」` shown in read-tool summaries, so a 0-hit lookup of a genuinely
/// new name reads as "not found: X" rather than looking like a broken read.
pub(crate) fn lookup_suffix(query: Option<&str>, id: Option<&str>) -> String {
    let needle = [query, id]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if needle.is_empty() {
        String::new()
    } else {
        format!(" for 「{}」", crate::ui::text::truncate_cols(&needle, 24))
    }
}

/// A `ToolExecutor` bound to one workspace/channel/chapter. `Workspace` isn't
/// `Clone`, so we store `root` + `vol_number` and rebuild one per call.
pub struct WorkspaceTools {
    root: PathBuf,
    vol_number: u32,
    tx: EventTx,
    chapter: u32,
    system_one: Option<SystemOneHandle>,
    /// System One spend from judgements made inside a tool call.
    ///
    /// The executor has no accumulator of its own and `execute` takes `&self`,
    /// so it banks the tokens here and the caller drains them with
    /// [`Self::take_judgement_usage`] to fold in alongside the Orchestrator's
    /// own. Before this they were only ever printed in a log line.
    judgement_usage: std::sync::Mutex<crate::llm::Usage>,
    /// Recap writes this turn (max 3 per volume run): the recap question is
    /// asked once per turn, and a runaway model must not rewrite VOLUME.md.
    recap_calls: std::sync::Mutex<u8>,
}

impl WorkspaceTools {
    pub fn new(
        root: PathBuf,
        vol_number: u32,
        tx: EventTx,
        chapter: u32,
        system_one: Option<SystemOneHandle>,
    ) -> Self {
        Self {
            root,
            vol_number,
            tx,
            chapter,
            recap_calls: std::sync::Mutex::new(0),
            system_one,
            judgement_usage: std::sync::Mutex::new(crate::llm::Usage::default()),
        }
    }

    /// Take everything judgements spent during this executor's lifetime.
    pub fn take_judgement_usage(&self) -> crate::llm::Usage {
        std::mem::take(
            &mut *self
                .judgement_usage
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }

    fn workspace(&self) -> Workspace {
        Workspace::new(self.root.clone(), self.vol_number)
    }
}

#[async_trait]
impl ToolExecutor for WorkspaceTools {
    async fn execute(&self, name: &str, arguments_json: &str) -> anyhow::Result<String> {
        let ws = self.workspace();
        let result = dispatch_tool(
            &ws,
            &self.tx,
            self.chapter,
            name,
            arguments_json,
            &ToolCtx {
                system_one: self.system_one.as_ref(),
                usage: Some(&self.judgement_usage),
                recap_budget: Some(&self.recap_calls),
            },
        )
        .await;
        Ok(serde_json::to_string(&result)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ctx::{ToolCtx, dispatch_tool};
    use super::super::schema::orchestrator_tools;
    use crate::model::{AppEvent, Character, EventTx, GlossaryTerm, Relationship, TermPolicy};
    use crate::workspace::{Workspace, characters, glossary, translation};

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "honya_tools_{tag}_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&base).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    #[test]
    fn orchestrator_schema_exposes_only_neutral_target_fields() {
        let schema = orchestrator_tools().to_string();
        for field in [
            "translated_name",
            "translated_term",
            "forbidden_translations",
            "translated_text",
        ] {
            assert!(schema.contains(field), "missing neutral field {field}");
        }
        for legacy in ["thai_name", "thai_term", "forbidden_thai", "thai_text"] {
            assert!(
                !schema.contains(legacy),
                "legacy field leaked into tool schema: {legacy}"
            );
        }
    }

    #[test]
    fn upsert_character_schema_demands_given_name_alias() {
        let schema = orchestrator_tools().to_string();
        assert!(
            schema.contains("bare given name"),
            "upsert_character must instruct the given-name alias"
        );
    }

    #[tokio::test]
    async fn recap_budget_stops_after_three_writes() {
        let (base, ws) = temp_ws("recap_budget");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tx = EventTx(tx);
        let budget = std::sync::Mutex::new(0u8);
        let ctx = ToolCtx {
            system_one: None,
            usage: None,
            recap_budget: Some(&budget),
        };
        for i in 1..=3 {
            let out = dispatch_tool(
                &ws,
                &tx,
                1,
                "update_volume_recap",
                &format!("{{\"chapter\":1,\"running_recap\":\"v{i}\"}}"),
                &ctx,
            )
            .await;
            assert!(out.ok, "{i}: {}", out.message);
        }
        assert_eq!(crate::workspace::volume::load(&ws).running_recap, "v3");
        let capped = dispatch_tool(
            &ws,
            &tx,
            1,
            "update_volume_recap",
            r#"{"chapter":1,"running_recap":"v4"}"#,
            &ctx,
        )
        .await;
        assert!(capped.ok, "budget stop is a clean answer, not an error");
        assert!(
            capped.message.contains("budget exhausted"),
            "{}",
            capped.message
        );
        assert_eq!(crate::workspace::volume::load(&ws).running_recap, "v3");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn orchestrator_accepts_legacy_tool_arguments() {
        let (base, ws) = temp_ws("legacy_args");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tx = EventTx(tx);

        let character = dispatch_tool(
            &ws,
            &tx,
            1,
            "upsert_character",
            r#"{"id":"rin","jp_name":"鈴","thai_name":"ริน","also_called":[{"jp":"鈴ちゃん","thai":"รินจัง"}]}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(character.ok, "{}", character.message);
        let saved_character = characters::load(&ws).pop().unwrap();
        assert_eq!(saved_character.translated_name, "ริน");
        assert_eq!(saved_character.also_called[0].translated_name, "รินจัง");

        let term = dispatch_tool(
            &ws,
            &tx,
            1,
            "upsert_glossary_term",
            r#"{"jp_term":"魔法","thai_term":"เวทมนตร์","forbidden_thai":["มายากล"]}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(term.ok, "{}", term.message);
        let saved_term = glossary::load(&ws).pop().unwrap();
        assert_eq!(saved_term.translated_term, "เวทมนตร์");
        assert_eq!(saved_term.forbidden_translations, ["มายากล"]);

        let appended = dispatch_tool(
            &ws,
            &tx,
            1,
            "append_translation",
            r#"{"chapter":1,"chunk_index":0,"thai_text":"คำแปล"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(appended.ok, "{}", appended.message);
        assert!(translation::read_translated(&ws, 1).await.contains("คำแปล"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn upsert_glossary_term_rejects_title_bound_bare_word() {
        let (base, ws) = temp_ws("title_guard");
        let raw = ws.raw(1);
        std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
        std::fs::write(
            &raw,
            "Miss Justice entered. Everyone bowed to Miss Justice.",
        )
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tx = EventTx(tx);
        let rejected = dispatch_tool(
            &ws,
            &tx,
            1,
            "upsert_glossary_term",
            r#"{"jp_term":"Justice","translated_term":"die Gerechtigkeit"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(
            !rejected.ok,
            "title-bound bare word must be rejected: {}",
            rejected.message
        );
        assert!(
            rejected.message.contains("upsert_character"),
            "{}",
            rejected.message
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn upsert_glossary_term_accepts_standalone_word() {
        let (base, ws) = temp_ws("title_guard_pass");
        let raw = ws.raw(1);
        std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
        std::fs::write(&raw, "Justice is a virtue. Justice matters to all.").unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tx = EventTx(tx);
        let accepted = dispatch_tool(
            &ws,
            &tx,
            1,
            "upsert_glossary_term",
            r#"{"jp_term":"Justice","translated_term":"die Gerechtigkeit"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(accepted.ok, "{}", accepted.message);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn term(jp: &str, translated: &str, protected: Option<bool>) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.to_string(),
            translated_term: translated.to_string(),
            romaji: None,
            category: Some("item".to_string()),
            gloss: None,
            policy: protected.map(|is_protected| {
                if is_protected {
                    TermPolicy::HardLocked
                } else {
                    TermPolicy::Preferred
                }
            }),
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected,
            do_not_translate: Some(false),
            first_seen_chapter: Some(1),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn orchestrator_upsert_respects_protected_glossary_term() {
        let (base, ws) = temp_ws("protected_upsert");
        glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์", Some(true))).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "upsert_glossary_term",
            r#"{"jp_term":"聖剣","translated_term":"ดาบเทพ","do_not_translate":true}"#,
            &ToolCtx::default(),
        )
        .await;

        assert!(
            result.ok,
            "protected skip should be a recoverable tool result"
        );
        assert!(result.message.contains("controlled"));
        assert_eq!(
            result
                .data
                .as_ref()
                .and_then(|d| d.get("conflict"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );

        let terms = glossary::load(&ws);
        let saved = terms.iter().find(|t| t.jp_term == "聖剣").unwrap();
        assert_eq!(saved.translated_term, "ดาบศักดิ์สิทธิ์");
        assert_eq!(saved.do_not_translate, Some(false));
        assert_eq!(saved.protected, Some(true));
        assert_eq!(glossary::effective_policy(saved), TermPolicy::HardLocked);

        let mut saw_protected_log = false;
        let mut saw_upsert_event = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AppEvent::ToolInvoked { summary, .. } => {
                    saw_protected_log |= summary.contains("controlled term");
                }
                AppEvent::GlossaryUpserted { .. } => saw_upsert_event = true,
                _ => {}
            }
        }
        assert!(saw_protected_log);
        assert!(
            !saw_upsert_event,
            "blocked controlled terms must not emit upsert UI events"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn get_glossary_filters_protected_only() {
        let (base, ws) = temp_ws("protected_filter");
        glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์", Some(true))).unwrap();
        glossary::upsert(&ws, term("王都", "ราชธานี", None)).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "get_glossary",
            r#"{"protected_only":true,"limit":10}"#,
            &ToolCtx::default(),
        )
        .await;

        assert!(result.ok);
        let terms = result
            .data
            .as_ref()
            .and_then(|d| d.get("terms"))
            .and_then(|v| v.as_array())
            .expect("terms array");
        assert_eq!(terms.len(), 1);
        assert_eq!(
            terms[0].get("jp_term").and_then(|v| v.as_str()),
            Some("聖剣")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    fn character(id: &str, jp: &str, translated: &str, romaji: Option<&str>) -> Character {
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

    #[tokio::test]
    async fn upsert_character_with_aliases_persists() {
        let (base, ws) = temp_ws("char_aliases");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "upsert_character",
            r#"{"id":"yuu","jp_name":"有月勇","translated_name":"อาริทสึกิ ยู","aliases":["勇"]}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(result.ok, "{}", result.message);

        let chars = characters::load(&ws);
        let yuu = chars.iter().find(|c| c.id == "yuu").expect("saved");
        assert!(yuu.aliases.iter().any(|a| a == "勇"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn upsert_character_suggests_merge_candidate() {
        let (base, ws) = temp_ws("char_suggest");
        characters::upsert(&ws, character("miya", "みや", "มิยะ", Some("Miya"))).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        // Same reading, different kanji → suggest-only, must not auto-merge.
        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "upsert_character",
            r#"{"id":"miya2","jp_name":"未夜","translated_name":"มิยะ","romaji":"Miya"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(result.ok);

        assert_eq!(characters::load(&ws).len(), 2, "homophone kept separate");
        let cands = result
            .data
            .as_ref()
            .and_then(|d| d.get("merge_candidates"))
            .and_then(|v| v.as_array())
            .expect("merge_candidates reported");
        assert!(cands.iter().any(|v| v.as_str() == Some("miya")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn merge_character_tool_repoints_and_logs() {
        let (base, ws) = temp_ws("char_merge");
        characters::upsert(
            &ws,
            character("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu")),
        )
        .unwrap();
        // Bare stub with no romaji → does not auto-merge; consolidate via the tool.
        characters::upsert(&ws, character("yuu-bare", "勇", "ยู", None)).unwrap();
        let mut miya = character("miya", "みや", "มิยะ", Some("Miya"));
        miya.relationships = vec![Relationship {
            target_id: "yuu-bare".into(),
            relation: "neighbor".into(),
        }];
        characters::upsert(&ws, miya).unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            5,
            "merge_character",
            r#"{"from_id":"yuu-bare","into_id":"yuu"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(result.ok, "{}", result.message);

        let chars = characters::load(&ws);
        assert!(chars.iter().all(|c| c.id != "yuu-bare"), "from removed");
        let miya = chars.iter().find(|c| c.id == "miya").unwrap();
        assert_eq!(miya.relationships[0].target_id, "yuu", "ref repointed");

        let mut saw_tool = false;
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ToolInvoked { tool, .. } = ev {
                saw_tool |= tool == "merge_character";
            }
        }
        assert!(saw_tool, "merge emits a ToolInvoked log");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn get_character_by_alias() {
        let (base, ws) = temp_ws("char_get_alias");
        let mut yuu = character("yuu", "有月勇", "อาริทสึกิ ยู", Some("Aritsuki Yuu"));
        yuu.aliases = vec!["勇".into()];
        characters::upsert(&ws, yuu).unwrap();

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "get_character",
            r#"{"query":"勇"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(result.ok);
        let arr = result
            .data
            .as_ref()
            .and_then(|d| d.get("characters"))
            .and_then(|v| v.as_array())
            .expect("characters array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0].get("id").and_then(|v| v.as_str()), Some("yuu"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Read-tool summaries name the needle, so a legitimate 0-hit lookup is
    /// distinguishable from a broken read in the activity panel.
    #[tokio::test]
    async fn get_character_summary_names_the_query() {
        let (base, ws) = temp_ws("char_get_summary");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let result = dispatch_tool(
            &ws,
            &EventTx(tx),
            3,
            "get_character",
            r#"{"query":"乃々香"}"#,
            &ToolCtx::default(),
        )
        .await;
        assert!(result.ok);

        let mut summary = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let AppEvent::ToolInvoked { summary: s, .. } = ev {
                summary = s;
            }
        }
        assert!(
            summary.contains("read 0 character(s) for 「乃々香」"),
            "summary should name the needle: {summary}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Kana reading queries reach glossary romaji, and longer surface forms find
    /// their stored prefix term.
    #[tokio::test]
    async fn get_glossary_matches_reading_and_longer_form() {
        let (base, ws) = temp_ws("gloss_get_reading");
        let mut sword = term("聖剣", "ดาบศักดิ์สิทธิ์", None);
        sword.romaji = Some("Seiken".to_string());
        glossary::upsert(&ws, sword).unwrap();

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        for query in ["せいけん", "セイケン", "聖剣エクスカリバー"] {
            let result = dispatch_tool(
                &ws,
                &EventTx(tx.clone()),
                3,
                "get_glossary",
                &format!(r#"{{"query":"{query}"}}"#),
                &ToolCtx::default(),
            )
            .await;
            assert!(result.ok);
            let n = result
                .data
                .as_ref()
                .and_then(|d| d.get("terms"))
                .and_then(|v| v.as_array())
                .map(Vec::len);
            assert_eq!(n, Some(1), "query {query} should find 聖剣");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
