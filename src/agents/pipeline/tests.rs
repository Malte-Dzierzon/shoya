//! Pipeline unit tests (moved verbatim from `pipeline.rs`; behavior unchanged).
//!
//! `queue_tests` keeps its submodule; the big `mod tests` became this file's top level.

use super::*;
use crate::model::{Character, GlossaryTerm, ReviewMode};

#[test]
fn strip_translation_markers_removes_wrapped_review_banner() {
    let text = "<!-- honya:chunk 0 -->\n\
        <!-- honya:review-needed -->\n\
        > ⚠️ **[REVIEW NEEDED]** chunk 1 — แปลไม่ผ่าน\n\
        >\n\
        > เหตุผลจากผู้ตรวจ: ประโยคแรกยังผิด\n\
        > บริบทต่อท้ายที่ห้ามส่งกลับเข้าโมเดล\n\
        \n\
        เนื้อหาไทย\n\
        \n\
        <!-- honya:chunk 1 -->\n\
        คำแปลสอง\n";

    let stripped = strip_translation_markers(text);

    assert!(!stripped.contains("[REVIEW NEEDED]"));
    assert!(!stripped.contains("เหตุผลจากผู้ตรวจ"));
    assert!(!stripped.contains("บริบทต่อท้าย"));
    assert!(stripped.contains("เนื้อหาไทย"));
    assert!(stripped.contains("คำแปลสอง"));
}

#[test]
fn combine_review_feedback_wraps_first_rejection() {
    let out = combine_review_feedback(&[], "fix tone", TargetLanguage::Thai);
    assert!(out.contains("retry #2"));
    assert!(out.contains("[ข้อที่ต้องแก้ล่าสุด]"));
    assert!(out.contains("fix tone"));
    assert!(out.contains("non-issue"));
    assert!(out.contains("SOURCE_JP/REFERENCE"));
    // TH legacy pin: byte-identical to the pre-registry literal.
    assert_eq!(
        out,
        "รอบถัดไปคือ retry #2: คำแปลก่อนหน้าถูก Reviewer ตีกลับ ต้องแก้ทุกข้อด้านล่างก่อนส่ง JSON ใหม่\nห้ามแก้แบบเดาสุ่มหรือ rewrite จนเกิดข้อผิดพลาดใหม่ ให้แก้จุดที่ถูกตีกลับและรักษาส่วนที่ถูกต้องไว้\nตรวจ feedback กับ SOURCE_JP/REFERENCE ก่อนแก้: ถ้า feedback ระบุว่าจุดหนึ่งไม่ผิด ถูกแล้ว ใช้ได้ ไม่มีปัญหา หรือพอรับได้ ให้ถือจุดนั้นเป็น non-issue และแก้เฉพาะข้อ actionable ที่เหลือ\n\n[ข้อที่ต้องแก้ล่าสุด]\nfix tone\n"
    );
}

#[test]
fn combine_review_feedback_prioritizes_latest_and_caps_history() {
    let past = vec![
        "round 1".into(),
        "round 2".into(),
        "round 3".into(),
        "round 4".into(),
    ];
    let out = combine_review_feedback(&past, "still off", TargetLanguage::Thai);
    assert!(out.contains("retry #6"));
    assert!(out.contains("still off"));
    assert!(out.contains("round 2"));
    assert!(out.contains("round 4"));
    assert!(!out.contains("round 1"));
    assert!(out.find("still off") < out.find("round 2"));
    assert!(out.contains("ถูกตีกลับหลายรอบ"));
}

#[test]
fn generic_retry_feedback_preserves_pending_review_context() {
    assert_eq!(
        retry_feedback_preserving_reviews(&[], LENGTH_RETRY_FEEDBACK, TargetLanguage::Thai),
        LENGTH_RETRY_FEEDBACK
    );

    let past = vec![
        "round 1".into(),
        "round 2".into(),
        "round 3".into(),
        "Reviewer says use คุณอากุริ".into(),
    ];
    let out =
        retry_feedback_preserving_reviews(&past, REPETITION_RETRY_FEEDBACK, TargetLanguage::Thai);

    assert!(out.contains("started repeating inside this chunk"));
    assert!(out.contains("Reviewer says use คุณอากุริ"));
    assert!(out.contains("round 2"));
    assert!(!out.contains("round 1"));
    assert!(out.contains("ไม่ผิด"));
    assert!(out.contains("non-issue"));
}

#[test]
fn combine_review_feedback_follows_target_language() {
    let de = combine_review_feedback(&["round 1".into()], "fix tone", TargetLanguage::German);
    assert!(de.contains("Retry #3"));
    assert!(de.contains("zurückgewiesen"));
    assert!(de.contains("[Aktuell zu behebende Punkte]"));
    assert!(de.contains("[Runde 1]"));
    assert!(!de.contains("รอบถัดไป"));
    assert!(!de.contains("[ข้อที่ต้องแก้ล่าสุด]"));

    let en = combine_review_feedback(&["round 1".into()], "fix tone", TargetLanguage::English);
    assert!(en.contains("rejected by the Reviewer"));
    assert!(en.contains("[Latest items to fix]"));
    assert!(en.contains("[Round 1]"));
    assert!(!en.contains("รอบถัดไป"));
}

#[test]
fn retry_feedback_preserving_reviews_follows_target_language() {
    let past = vec!["round 1".into()];
    let de =
        retry_feedback_preserving_reviews(&past, REPETITION_RETRY_FEEDBACK, TargetLanguage::German);
    assert!(de.contains("[Aktuelles Problem]"));
    assert!(de.contains("[Runde 1]"));
    assert!(!de.contains("รอบถัดไป"));
    assert!(!de.contains("ไม่ผิด"));

    let en = retry_feedback_preserving_reviews(
        &past,
        REPETITION_RETRY_FEEDBACK,
        TargetLanguage::English,
    );
    assert!(en.contains("[Latest issue]"));
    assert!(en.contains("[Round 1]"));
    assert!(!en.contains("รอบถัดไป"));

    // No dedicated FR translation yet: English fallback, still no Thai.
    let fr =
        retry_feedback_preserving_reviews(&past, REPETITION_RETRY_FEEDBACK, TargetLanguage::FRENCH);
    assert!(fr.contains("[Latest issue]"));
    assert!(!fr.contains("รอบถัดไป"));
}

#[test]
fn empty_reviewer_reject_is_not_actionable_without_audit_feedback() {
    let empty_reject = ReviewerOut {
        status: ReviewVerdict::Reject,
        feedback: Vec::new(),
    };
    assert!(reviewer_rejected_without_actionable_feedback(
        &empty_reject,
        &[]
    ));
    assert!(!reviewer_rejected_without_actionable_feedback(
        &empty_reject,
        &["Local audit: fix punctuation".to_string()]
    ));

    let whitespace_reject = ReviewerOut {
        status: ReviewVerdict::Reject,
        feedback: vec![String::new(), "   ".to_string()],
    };
    assert!(reviewer_rejected_without_actionable_feedback(
        &whitespace_reject,
        &[]
    ));

    let actionable_reject = ReviewerOut {
        status: ReviewVerdict::Reject,
        feedback: vec!["fix honorific".to_string()],
    };
    assert!(!reviewer_rejected_without_actionable_feedback(
        &actionable_reject,
        &[]
    ));
}

/// A repeated sentence-initial name is a candidate even when it never
/// appears mid-sentence — the live Klein case.
#[test]
fn sentence_initial_repeat_is_a_candidate() {
    let cands = proper_noun_candidates("Klein opened the door. Klein stepped inside.");
    assert!(cands.iter().any(|c| c == "Klein"), "got {cands:?}");
}

/// Standard stopwords stay ignored no matter how often they open a
/// sentence — including the adverbial openers After/Suddenly.
#[test]
fn repeated_sentence_initial_stopwords_stay_ignored() {
    let cands = proper_noun_candidates(
        "The door opened. The room was dark. The lamp flickered. The floor creaked. The night deepened.",
    );
    assert!(
        !cands.iter().any(|c| c.eq_ignore_ascii_case("the")),
        "got {cands:?}"
    );
    let cands = proper_noun_candidates(
        "After the storm came. After the silence broke. Suddenly the bell rang. Suddenly the crowd moved.",
    );
    assert!(
        !cands
            .iter()
            .any(|c| c.eq_ignore_ascii_case("after") || c.eq_ignore_ascii_case("suddenly")),
        "got {cands:?}"
    );
}

/// A twice-mentioned bare given name is covered once the full entry
/// carries it as an alias — and stays uncovered without the alias, so the
/// metadata turn still fires for genuinely new names.
#[test]
fn repeated_bare_given_name_covered_only_by_alias() {
    let text = "Klein opened the door. Klein stepped inside.";
    assert!(
        proper_noun_candidates(text).iter().any(|c| c == "Klein"),
        "precondition: bare Klein must be a candidate"
    );

    let (base, ws) = temp_ws("klein_alias");
    crate::workspace::characters::upsert(
        &ws,
        crate::model::Character {
            id: "klein-moretti".to_string(),
            jp_name: "Klein Moretti".to_string(),
            translated_name: "Klein Moretti".to_string(),
            aliases: vec!["Klein".to_string()],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        chunk_proper_nouns_covered(&ws, text),
        "alias Klein must cover the bare name"
    );
    let _ = std::fs::remove_dir_all(&base);

    let (base, ws) = temp_ws("klein_no_alias");
    crate::workspace::characters::upsert(
        &ws,
        crate::model::Character {
            id: "klein-moretti".to_string(),
            jp_name: "Klein Moretti".to_string(),
            translated_name: "Klein Moretti".to_string(),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        !chunk_proper_nouns_covered(&ws, text),
        "bare Klein without alias must stay uncovered"
    );
    let _ = std::fs::remove_dir_all(&base);
}

fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
    let base = std::env::temp_dir().join(format!("shoya_ctx_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let ws = Workspace::new(base.clone(), 1);
    (base, ws)
}

/// A context with no clients at all, to make the point that assessing a
/// draft asks nobody anything.
fn audit_only_ctx(ws: &Workspace) -> (PipelineCtx, tokio::sync::mpsc::UnboundedReceiver<AppEvent>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (
        PipelineCtx {
            clients: ClientSet::default(),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig::default(),
            target_language: TargetLanguage::Thai,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        },
        rx,
    )
}

fn chunk_of(text: &str) -> Chunk {
    Chunk {
        index: 0,
        text: text.to_string(),
        est_tokens: 8,
        start: Default::default(),
    }
}

/// M4 test seam: the chapter snapshot the production workers share, built
/// from the fixture workspace exactly like `process_chapter` builds it.
fn chapter_snapshot(ws: &Workspace, target: TargetLanguage) -> snapshot::ChapterContextSnapshot {
    snapshot::ChapterContextSnapshot::load(ws, target, snapshot::volume_number(ws))
}

/// M4 test seam: chunk-filtered glossary terms, exactly as the guard receives
/// them from the snapshot on the production path.
fn guard_terms_for(ws: &Workspace, target: TargetLanguage, source: &str) -> Vec<GlossaryTerm> {
    chapter_snapshot(ws, target).glossary_terms_for_chunk(source, presync::MAX_GLOSSARY_IN_CTX)
}

/// The audit had no seam of its own: the only way to ask what it made of a
/// draft was to run a chunk through the whole pipeline and read the verdict
/// back out of the event stream as a string.
#[tokio::test]
async fn a_draft_can_be_assessed_without_a_run() {
    let (dir, ws) = temp_ws("assess_draft");
    let (ctx, _rx) = audit_only_ctx(&ws);
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);

    let clean = assess_draft(
        &ctx,
        &snap,
        &chunk_of("猫が窓辺で眠っている。"),
        "แมวกำลังนอนอยู่ริมหน้าต่าง",
        &[],
        &[],
        None,
    );
    assert!(
        clean.blocking.is_empty(),
        "a clean draft blocks nothing: {:?}",
        clean.blocking
    );

    // Raw markup carried through from the source is a mechanical catch.
    let residue = assess_draft(
        &ctx,
        &snap,
        &chunk_of("猫が窓辺で眠っている。"),
        "แมวกำลังนอน&nbsp;<b>อยู่</b>",
        &[],
        &[],
        None,
    );
    assert!(
        !residue.blocking.is_empty(),
        "markup left in the target text must force a retry"
    );
    assert_eq!(
        clean.finding_counts,
        crate::agents::audit::FindingCounts::default(),
        "clean draft: no findings on any layer"
    );
    assert_eq!(
        residue.finding_counts.heuristic_semantic, 0,
        "markup residue is not semantic"
    );
    assert_eq!(
        residue.finding_counts.mechanical as usize,
        residue.blocking.len() + residue.advisory.len(),
        "with no semantic findings every finding is mechanical"
    );

    // A Japanese-script gloss is decided by the local heuristic (U15):
    // exactly one heuristic-semantic finding, the rest mechanical.
    let gloss = assess_draft(
        &ctx,
        &snap,
        &chunk_of("猫が眠っている。"),
        "แมว (ねこ) กำลังนอนอยู่ริมหน้าต่าง",
        &[],
        &[],
        None,
    );
    assert_eq!(
        gloss.finding_counts.heuristic_semantic, 1,
        "gloss decided heuristically: {:?}",
        gloss.blocking
    );
    assert_eq!(
        gloss.finding_counts.mechanical as usize + 1,
        gloss.blocking.len() + gloss.advisory.len()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn canonical_name_miss_blocks_recovers_history_and_preferred_is_advisory() {
    let (dir, ws) = temp_ws("canonical_preferred_assess");
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    let (ctx, _rx) = audit_only_ctx(&ws);
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);
    let chars = vec![character("ai", "清水愛", "ชิมิซุ ไอ")];
    let source = chunk_of("清水愛は聖剣を見た。");

    let miss = assess_draft(&ctx, &snap, &source, "เธอมองดูดาบเทพ", &[], &chars, None);
    assert!(
        miss.blocking
            .iter()
            .any(|f| f.contains("canonical") && f.contains("ชิมิซุ ไอ")),
        "canonical miss must block: {:?}",
        miss.blocking
    );
    assert!(
        miss.advisory
            .iter()
            .any(|f| f.contains("preferred glossary term") && f.contains("ดาบศักดิ์สิทธิ์")),
        "preferred miss must reach the Reviewer as advisory: {:?}",
        miss.advisory
    );
    assert!(
        !miss
            .blocking
            .iter()
            .any(|f| f.contains("preferred glossary term")),
        "preferred miss must never block: {:?}",
        miss.blocking
    );

    // The hard finding enters the existing retry-feedback history unchanged:
    // audit text → effective feedback → combined past-review contract.
    let fb = crate::agents::pipeline::attempt::effective_feedback_text(
        &miss.blocking,
        &ReviewerOut {
            status: ReviewVerdict::Approve,
            feedback: Vec::new(),
        },
    );
    let history = combine_review_feedback(&[], &fb, TargetLanguage::Thai);
    assert!(history.contains("Local audit"), "{history}");
    assert!(history.contains("ชิมิซุ ไอ"), "{history}");

    let ok = assess_draft(
        &ctx,
        &snap,
        &source,
        "ชิมิซุ ไอมองดูดาบศักดิ์สิทธิ์",
        &[],
        &chars,
        None,
    );
    assert!(
        !ok.blocking.iter().any(|f| f.contains("canonical")),
        "canonical present must not block: {:?}",
        ok.blocking
    );
    assert!(
        !ok.advisory
            .iter()
            .any(|f| f.contains("preferred glossary term")),
        "preferred rendering present must not flag: {:?}",
        ok.advisory
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn term(jp: &str, translated: &str) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: jp.into(),
        translated_term: translated.into(),
        romaji: None,
        category: None,
        gloss: None,
        policy: None,
        forbidden_translations: Vec::new(),
        context_rule: None,
        protected: None,
        do_not_translate: None,
        first_seen_chapter: None,
        ..Default::default()
    }
}

fn character(id: &str, jp: &str, translated: &str) -> Character {
    Character {
        id: id.into(),
        jp_name: jp.into(),
        translated_name: translated.into(),
        romaji: None,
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
fn coherence_character_resolution_keeps_canonical_translated_name() {
    let (base, ws) = temp_ws("coherence_character_name");
    characters::upsert(&ws, character("ai", "清水愛", "ชิมิซุ ไอ")).unwrap();

    let issue = coherence::CoherenceIssue {
        severity: "warning".into(),
        note: "context form drift".into(),
        resolve_kind: "character".into(),
        resolve_jp: "清水愛".into(),
        resolve_canonical_translation: "คุณไอ".into(),
    };
    let msg = reconcile_coherence_issue(&ws, &issue).unwrap();

    let chars = characters::load(&ws);
    assert_eq!(chars.len(), 1);
    assert_eq!(chars[0].translated_name, "ชิมิซุ ไอ");
    assert!(
        msg.contains("unchanged"),
        "coherence should report without mutating: {msg}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[derive(Default)]
struct CountingClient {
    schemas: std::sync::Mutex<Vec<Option<String>>>,
}

impl CountingClient {
    fn schema_calls(&self, name: &str) -> usize {
        self.schemas
            .lock()
            .unwrap()
            .iter()
            .filter(|schema| schema.as_deref() == Some(name))
            .count()
    }
}

struct AuditRetryClient {
    schemas: std::sync::Mutex<Vec<Option<String>>>,
    translations: std::sync::Mutex<Vec<String>>,
}

impl AuditRetryClient {
    fn new(translations: Vec<&str>) -> Self {
        Self {
            schemas: std::sync::Mutex::new(Vec::new()),
            translations: std::sync::Mutex::new(
                translations.into_iter().map(str::to_string).collect(),
            ),
        }
    }

    fn schema_calls(&self, name: &str) -> usize {
        self.schemas
            .lock()
            .unwrap()
            .iter()
            .filter(|schema| schema.as_deref() == Some(name))
            .count()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for AuditRetryClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.clone())
            }
            _ => None,
        };
        self.schemas.lock().unwrap().push(schema_name.clone());

        let content = match schema_name.as_deref() {
            Some("translation_result") => {
                let next = self.translations.lock().unwrap().remove(0);
                serde_json::json!({
                    "thought_process": {
                        "scene_analysis": "(test)",
                        "glossary_check": "(test)"
                    },
                    "translated_text": next,
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                })
                .to_string()
            }
            Some("review_result") => serde_json::json!({
                "status": "approve",
                "feedback": []
            })
            .to_string(),
            _ => "(test orchestrator: no tools)".to_string(),
        };

        Ok(crate::llm::ChatResponse {
            id: Some("audit-retry-client".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
                cost: 0.0,
                cost_details: None,
                ..Default::default()
            }),
            service_tier: None,
        })
    }
}

struct ReviewRetryContextClient {
    schemas: std::sync::Mutex<Vec<Option<String>>>,
    translations: std::sync::Mutex<Vec<String>>,
    translator_prompts: std::sync::Mutex<Vec<String>>,
    reviewer_responses: std::sync::Mutex<std::collections::VecDeque<Option<Vec<String>>>>,
}

impl ReviewRetryContextClient {
    fn new(translations: Vec<&str>) -> Self {
        Self::with_review_responses(translations, vec![Some(vec!["Reviewer says use คุณอากุริ"])])
    }

    fn with_review_responses(
        translations: Vec<&str>,
        reviewer_responses: Vec<Option<Vec<&str>>>,
    ) -> Self {
        Self {
            schemas: std::sync::Mutex::new(Vec::new()),
            translations: std::sync::Mutex::new(
                translations.into_iter().map(str::to_string).collect(),
            ),
            translator_prompts: std::sync::Mutex::new(Vec::new()),
            reviewer_responses: std::sync::Mutex::new(
                reviewer_responses
                    .into_iter()
                    .map(|response| {
                        response.map(|feedback| feedback.into_iter().map(str::to_string).collect())
                    })
                    .collect(),
            ),
        }
    }

    fn schema_calls(&self, name: &str) -> usize {
        self.schemas
            .lock()
            .unwrap()
            .iter()
            .filter(|schema| schema.as_deref() == Some(name))
            .count()
    }

    fn translator_prompt(&self, index: usize) -> String {
        self.translator_prompts.lock().unwrap()[index].clone()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for ReviewRetryContextClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.clone())
            }
            _ => None,
        };
        self.schemas.lock().unwrap().push(schema_name.clone());

        let content = match schema_name.as_deref() {
            Some("translation_result") => {
                let prompt = req
                    .messages
                    .iter()
                    .filter_map(|message| message.content.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n--- message ---\n");
                self.translator_prompts.lock().unwrap().push(prompt);

                let next = self.translations.lock().unwrap().remove(0);
                serde_json::json!({
                    "thought_process": {
                        "scene_analysis": "(test)",
                        "glossary_check": "(test)"
                    },
                    "translated_text": next,
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                })
                .to_string()
            }
            Some("review_result") => {
                let next = self
                    .reviewer_responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(None);
                match next {
                    Some(feedback) => serde_json::json!({
                        "status": "reject",
                        "feedback": feedback
                    })
                    .to_string(),
                    None => serde_json::json!({
                        "status": "approve",
                        "feedback": []
                    })
                    .to_string(),
                }
            }
            _ => "(test orchestrator: no tools)".to_string(),
        };

        Ok(crate::llm::ChatResponse {
            id: Some("review-retry-context-client".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
                cost: 0.0,
                cost_details: None,
                ..Default::default()
            }),
            service_tier: None,
        })
    }
}

fn mock_translate_preserving_blocks(req: &crate::llm::ChatRequest) -> String {
    let source = req
        .messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .find_map(|c| {
            let (_, after) = c.split_once("<<SOURCE_JP>>\n")?;
            let (body, _) = after.split_once("\n<<END_SOURCE_JP>>")?;
            Some(body)
        });
    let Some(source) = source else {
        return "ข้อความแปลต่อ".to_string();
    };
    let mut blocks = Vec::new();
    let mut cur = Vec::new();
    for line in source.split('\n') {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(cur.join("\n"));
                cur.clear();
            }
        } else {
            cur.push(line);
        }
    }
    if !cur.is_empty() {
        blocks.push(cur.join("\n"));
    }
    if blocks.is_empty() {
        return "ข้อความแปลต่อ".to_string();
    }
    blocks
        .into_iter()
        .map(|block| {
            let trimmed = block.trim_start();
            if trimmed == "---" {
                "---".to_string()
            } else if trimmed.starts_with('#') {
                let hashes: String = trimmed.chars().take_while(|c| *c == '#').collect();
                format!("{hashes} หัวข้อจำลอง")
            } else {
                "ข้อความแปลต่อ".to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for CountingClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.clone())
            }
            _ => None,
        };
        self.schemas.lock().unwrap().push(schema_name.clone());

        let content = match schema_name.as_deref() {
            Some("translation_result") => serde_json::json!({
                "thought_process": {
                    "scene_analysis": "(test)",
                    "glossary_check": "(test)"
                },
                "translated_text": mock_translate_preserving_blocks(req),
                "new_characters": [],
                "new_terms": [],
                "continuity_notes": []
            })
            .to_string(),
            Some("review_result") => serde_json::json!({
                "status": "approve",
                "feedback": []
            })
            .to_string(),
            _ => "(test orchestrator: no tools)".to_string(),
        };

        Ok(crate::llm::ChatResponse {
            id: Some("counting-client".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
                cost: 0.0,
                cost_details: None,
                ..Default::default()
            }),
            service_tier: None,
        })
    }
}

#[derive(Clone, Copy)]
enum MetadataMutation {
    None,
    RelevantGlossary,
    IrrelevantGlossary,
}

struct LookaheadTestClient {
    ws: Workspace,
    mutation: MetadataMutation,
    translator_calls: AtomicU32,
    reviewer_calls: AtomicU32,
    orchestrator_calls: AtomicU32,
    orchestrator_active: AtomicBool,
    overlapped: AtomicBool,
}

impl LookaheadTestClient {
    fn new(ws: Workspace, mutation: MetadataMutation) -> Self {
        Self {
            ws,
            mutation,
            translator_calls: AtomicU32::new(0),
            reviewer_calls: AtomicU32::new(0),
            orchestrator_calls: AtomicU32::new(0),
            orchestrator_active: AtomicBool::new(false),
            overlapped: AtomicBool::new(false),
        }
    }

    fn response(content: String, usage: Usage) -> crate::llm::ChatResponse {
        crate::llm::ChatResponse {
            id: Some("lookahead-test".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(usage),
            service_tier: None,
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for LookaheadTestClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                self.translator_calls.fetch_add(1, Ordering::Relaxed);
                let prompt = req
                    .messages
                    .iter()
                    .filter_map(|message| message.content.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n");
                if self.orchestrator_active.load(Ordering::Relaxed) {
                    self.overlapped.store(true, Ordering::Relaxed);
                }
                if prompt.contains("魔剣") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    if self.orchestrator_active.load(Ordering::Relaxed) {
                        self.overlapped.store(true, Ordering::Relaxed);
                    }
                }
                let source_jp = prompt
                    .split("<<SOURCE_JP>>")
                    .nth(1)
                    .unwrap_or("")
                    .split("<<END_SOURCE_JP>>")
                    .next()
                    .unwrap_or("");
                // Match on the translated chunk only: the source window
                // carries neighbouring chunks for pronoun flow.
                let translated = if !source_jp.contains("魔剣") {
                    "ข้อความแปลแรก"
                } else if prompt.contains("ดาบมาร") {
                    "เขาชักดาบมารออกมา"
                } else {
                    "ร่างเก่าที่ห้ามแสดง"
                };
                Ok(Self::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": translated,
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => {
                self.reviewer_calls.fetch_add(1, Ordering::Relaxed);
                Ok(Self::response(
                    serde_json::json!({
                        "status": "approve",
                        "feedback": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        ..Usage::default()
                    },
                ))
            }
            _ => {
                let call = self.orchestrator_calls.fetch_add(1, Ordering::Relaxed);
                self.orchestrator_active.store(true, Ordering::Relaxed);
                if call == 0 {
                    match self.mutation {
                        MetadataMutation::None => {}
                        MetadataMutation::RelevantGlossary => {
                            glossary::upsert(&self.ws, term("魔剣", "ดาบมาร")).unwrap();
                        }
                        MetadataMutation::IrrelevantGlossary => {
                            glossary::upsert(&self.ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                self.orchestrator_active.store(false, Ordering::Relaxed);
                Ok(Self::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }
}

struct TwoChunkRun {
    translated: String,
    events: Vec<AppEvent>,
    translator_calls: u32,
    reviewer_calls: u32,
    orchestrator_calls: u32,
    usage: UsageStats,
    overlapped: bool,
}

async fn run_two_chunks(
    tag: &str,
    parallel_lookahead: bool,
    mutation: MetadataMutation,
) -> TwoChunkRun {
    let (base, ws) = temp_ws(tag);
    let client = Arc::new(LookaheadTestClient::new(ws.clone(), mutation));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks = [
        Chunk {
            index: 0,
            // Unknown katakana name: the metadata turn must run so the
            // Orchestrator can index it (see the prefilter).
            text: "彼はナイトホークを抜いた。".to_string(),
            est_tokens: 8,
            start: Default::default(),
        },
        Chunk {
            index: 1,
            text: "彼は魔剣を抜いた。".to_string(),
            est_tokens: 9,
            start: Default::default(),
        },
    ];
    let wd = Watchdog::new(&cfg);
    let mut acc = Acc::default();
    let mut state = LookaheadState::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut prepared = None;
    let mut pov = None;
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);

    process_chunk_with_lookahead(
        &ctx,
        &snap,
        1,
        &chunks[0],
        &mut acc,
        &wd,
        &mut pov,
        None,
        None,
        Some(&chunks[1]),
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunks[1],
        &mut acc,
        &wd,
        &mut pov,
        Some(&chunks[0].text),
        prepared.take(),
        None,
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();
    abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "test cleanup").await;

    let translated = translation::read_translated(&ws, 1).await;
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let result = TwoChunkRun {
        translated,
        events,
        translator_calls: client.translator_calls.load(Ordering::Relaxed),
        reviewer_calls: client.reviewer_calls.load(Ordering::Relaxed),
        orchestrator_calls: client.orchestrator_calls.load(Ordering::Relaxed),
        usage: acc.run,
        overlapped: client.overlapped.load(Ordering::Relaxed),
    };
    let _ = std::fs::remove_dir_all(&base);
    result
}

fn non_log_event_trace(events: &[AppEvent]) -> Vec<String> {
    events
        .iter()
        .filter(|event| !matches!(event, AppEvent::Log { .. }))
        .map(|event| format!("{event:?}"))
        .collect()
}

#[tokio::test]
async fn lookahead_matches_sequential_output_and_authoritative_events() {
    let sequential = run_two_chunks("lookahead_parity_off", false, MetadataMutation::None).await;
    let parallel = run_two_chunks("lookahead_parity_on", true, MetadataMutation::None).await;

    assert_eq!(parallel.translated, sequential.translated);
    assert_eq!(
        non_log_event_trace(&parallel.events),
        non_log_event_trace(&sequential.events)
    );
    assert_eq!(parallel.usage.tokens.total, sequential.usage.tokens.total);
    assert_eq!(parallel.usage.tool_calls, sequential.usage.tool_calls);
    assert_eq!(parallel.usage.cost_usd, sequential.usage.cost_usd);
    assert_eq!(parallel.translator_calls, 2);
    assert!(
        parallel.overlapped,
        "next Translator should overlap metadata"
    );
    assert!(parallel.events.iter().any(|event| matches!(
        event,
        AppEvent::Log { msg, .. } if msg.contains("lookahead reused")
    )));
}

#[tokio::test]
async fn relevant_metadata_invalidates_and_hides_completed_draft() {
    let run = run_two_chunks(
        "lookahead_relevant_metadata",
        true,
        MetadataMutation::RelevantGlossary,
    )
    .await;

    assert_eq!(run.translator_calls, 3, "stale draft must be replaced");
    assert_eq!(run.reviewer_calls, 2);
    // Chunk 1 names nothing new, so its metadata turn is skipped.
    assert_eq!(run.orchestrator_calls, 1);
    assert_eq!(
        run.usage.tokens.total, 37,
        "discarded completed usage counts"
    );
    assert!(run.translated.contains("เขาชักดาบมารออกมา"));
    assert!(!run.translated.contains("ร่างเก่าที่ห้ามแสดง"));
    assert!(!run.events.iter().any(|event| match event {
        AppEvent::StreamDelta { delta, .. } => delta.contains("ร่างเก่าที่ห้ามแสดง"),
        AppEvent::TranslatorReturned {
            translated_preview, ..
        } => translated_preview.contains("ร่างเก่าที่ห้ามแสดง"),
        _ => false,
    }));
    assert!(run.events.iter().any(|event| matches!(
        event,
        AppEvent::Log { msg, .. } if msg.contains("canonical Translator input changed")
    )));
}

#[tokio::test]
async fn irrelevant_metadata_keeps_exact_draft_and_replays_once() {
    let run = run_two_chunks(
        "lookahead_irrelevant_metadata",
        true,
        MetadataMutation::IrrelevantGlossary,
    )
    .await;

    assert_eq!(run.translator_calls, 2);
    assert_eq!(run.usage.tokens.total, 27);
    assert!(run.translated.contains("ร่างเก่าที่ห้ามแสดง"));
    let stream_events = run
        .events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AppEvent::StreamDelta { chunk: 1, delta, .. }
                    if delta.contains("ร่างเก่าที่ห้ามแสดง")
            )
        })
        .count();
    assert_eq!(
        stream_events, 1,
        "promoted stream must not duplicate preview"
    );
    assert!(run.events.iter().any(|event| matches!(
        event,
        AppEvent::TranslatorReturned {
            chunk: 1,
            translated_preview,
            ..
        } if translated_preview.is_empty()
    )));
}

#[tokio::test]
async fn canonical_input_tracks_prompt_relevant_workspace_metadata_only() {
    let (base, ws) = temp_ws("lookahead_canonical_metadata");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::default(),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 1,
        text: "アリスは魔剣を抜いた。".to_string(),
        est_tokens: 10,
        start: Default::default(),
    };

    let baseline = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    let irrelevant_term = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_eq!(baseline, irrelevant_term);

    glossary::upsert(&ws, term("魔剣", "ดาบมาร")).unwrap();
    let glossary_changed = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_ne!(irrelevant_term, glossary_changed);

    characters::upsert(&ws, character("alice", "アリス", "อลิซ")).unwrap();
    let character_changed = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_ne!(glossary_changed, character_changed);

    crate::workspace::style::append_note(&ws, "Use clipped action prose.").unwrap();
    let style_changed = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_ne!(character_changed, style_changed);

    volume::set_synopsis(&ws, "剣の物語", "เรื่องราวของดาบ").unwrap();
    let synopsis_changed = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_ne!(style_changed, synopsis_changed);

    volume::set_recap(&ws, "metadata not injected into Translator reference").unwrap();
    let recap_changed = fresh_translator_input(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        None,
        None,
        None,
    )
    .await
    .0;
    assert_eq!(synopsis_changed, recap_changed);

    let _ = std::fs::remove_dir_all(&base);
}

#[derive(Clone, Copy)]
enum SpeculativeMode {
    RateLimited,
    Refusal,
    Repetition,
    Panic,
}

struct SpeculativeFailureClient {
    mode: SpeculativeMode,
    translator_calls: AtomicU32,
}

#[async_trait::async_trait]
impl LlmClient for SpeculativeFailureClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let call = self.translator_calls.fetch_add(1, Ordering::Relaxed) + 1;
                let speculative_failure = match self.mode {
                    SpeculativeMode::RateLimited => call == 2 || call == 4,
                    _ => call == 2,
                };
                if speculative_failure {
                    match self.mode {
                        SpeculativeMode::RateLimited => {
                            return Err(crate::llm::client::LlmError::RateLimited {
                                retry_after: 0,
                                message: "test pressure".to_string(),
                                limit_source: None,
                                reset_after_secs: None,
                            });
                        }
                        SpeculativeMode::Panic => panic!("speculative task panic"),
                        SpeculativeMode::Refusal | SpeculativeMode::Repetition => {}
                    }
                }
                let translated = if speculative_failure {
                    match self.mode {
                        SpeculativeMode::Refusal => {
                            "I'm sorry, but I cannot translate this due to content policy."
                                .to_string()
                        }
                        SpeculativeMode::Repetition => "ก็ได้ครับ".repeat(20),
                        SpeculativeMode::RateLimited | SpeculativeMode::Panic => unreachable!(),
                    }
                } else {
                    "ข้อความแปลที่สะอาด".to_string()
                };
                Ok(LookaheadTestClient::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": translated,
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => Ok(LookaheadTestClient::response(
                serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    ..Usage::default()
                },
            )),
            _ => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(LookaheadTestClient::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }
}

struct FailureRun {
    events: Vec<AppEvent>,
    translated: String,
    translator_calls: u32,
    usage: UsageStats,
    lookahead_enabled: bool,
}

async fn run_speculative_mode(
    tag: &str,
    mode: SpeculativeMode,
    chunk_count: usize,
    max_attempts: u32,
) -> FailureRun {
    let (base, ws) = temp_ws(tag);
    let client = Arc::new(SpeculativeFailureClient {
        mode,
        translator_calls: AtomicU32::new(0),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts,
        parallel_lookahead: true,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks: Vec<Chunk> = (0..chunk_count)
        .map(|index| Chunk {
            index,
            text: format!("これは第{}の文です。", index + 1),
            est_tokens: 8,
            start: Default::default(),
        })
        .collect();
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut prepared = None;
    let mut pov = None;

    for (index, chunk) in chunks.iter().enumerate() {
        let mut next_prepared = None;
        process_chunk_with_lookahead(
            &ctx,
            &chapter_snapshot(&ctx.ws, ctx.target_language),
            1,
            chunk,
            &mut acc,
            &wd,
            &mut pov,
            index
                .checked_sub(1)
                .map(|previous| chunks[previous].text.as_str()),
            prepared.take(),
            chunks.get(index + 1),
            chunks.get(index + 2).map(|next| next.text.as_str()),
            &mut state,
            &mut next_prepared,
            &owner,
        )
        .await
        .unwrap();
        prepared = next_prepared;
    }
    if let Some(draft) = prepared.take() {
        discard_prepared_lookahead(&ctx, draft, &mut acc, &mut state, "test cleanup").await;
    }
    abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "test cleanup").await;

    let translated = translation::read_translated(&ws, 1).await;
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let result = FailureRun {
        events,
        translated,
        translator_calls: client.translator_calls.load(Ordering::Relaxed),
        usage: acc.run,
        lookahead_enabled: state.enabled,
    };
    let _ = std::fs::remove_dir_all(&base);
    result
}

#[tokio::test]
async fn repeated_rate_limits_disable_lookahead_and_fall_back() {
    let run =
        run_speculative_mode("lookahead_rate_limit", SpeculativeMode::RateLimited, 3, 1).await;

    assert_eq!(run.translator_calls, 5);
    assert!(!run.lookahead_enabled);
    // Three metadata turns are skipped by the prefilter (no discoveries,
    // nothing new to index), so 9 usage tokens never happen.
    assert_eq!(run.usage.tokens.total, 36);
    assert!(run.events.iter().any(|event| matches!(
        event,
        AppEvent::Log { msg, .. } if msg.contains("disabled for this run")
    )));
}

struct AlwaysRateLimitedClient;

#[async_trait::async_trait]
impl LlmClient for AlwaysRateLimitedClient {
    async fn chat(
        &self,
        _req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        Err(crate::llm::client::LlmError::RateLimited {
            retry_after: 0,
            message: "persistent limit".to_string(),
            limit_source: None,
            reset_after_secs: None,
        })
    }

    async fn chat_stream(
        &self,
        req: &crate::llm::ChatRequest,
        _on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        self.chat(req).await
    }
}

#[tokio::test]
async fn network_hold_stops_promptly_without_saving_chunk() {
    // Pure infrastructure faults (here: an always-429 endpoint) must hold
    // instead of aborting the run — but the hold stays stop-aware, so a Stop
    // request still ends the chunk without writing anything.
    let (base, ws) = temp_ws("network_hold_stop");
    let client = Arc::new(AlwaysRateLimitedClient);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 3,
        parallel_lookahead: false,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctl = RunControl::new();
    // Stop mid-hold: the 5s first backoff step gives the stopper task a wide,
    // deterministic window (stop checked every second while waiting).
    let stopper = ctl.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        stopper.stop();
    });
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: ctl.clone(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: "これはテストです。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut next_prepared = None;

    let outcome = process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        None,
        None,
        &mut state,
        &mut next_prepared,
        &owner,
    )
    .await
    .expect("process_chunk");

    match outcome {
        ChunkOutcome::Aborted { reason } => {
            assert!(
                reason.contains("stopped during network hold"),
                "stop must end the hold, got: {reason}"
            );
        }
        ChunkOutcome::Committed | ChunkOutcome::NeedsReview => {
            panic!("a stopped network hold must abort without committing")
        }
    }

    let translated = translation::read_translated(&ws, 1).await;
    assert!(
        translated.trim().is_empty(),
        "must not save a NeedsReview stub: {translated}"
    );
    assert!(!translated.contains(translation::REVIEW_NEEDED_MARKER));

    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(events.iter().any(|event| matches!(
        event,
        AppEvent::Log { level: LogLevel::Warn, msg, .. } if msg.contains("network hold")
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AppEvent::ChunkNeedsReview { .. }))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AppEvent::ChunkCommitted { .. }))
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn m10_storm_503_degrades_to_needs_review_after_bounded_hold() {
    // M10: a 503 storm must not hang the run. The worker holds (stop-aware,
    // Retry-After-capped) instead of burning the attempt, then the bounded
    // attempt budget degrades the chunk to a flagged NeedsReview commit.
    let (base, ws) = temp_ws("m10_storm_503");
    let client = Arc::new(AlwaysUnavailableClient);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: false,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctl = RunControl::new();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: ctl.clone(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: "これはテストです。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut next_prepared = None;

    let t0 = std::time::Instant::now();
    let outcome = process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        None,
        None,
        &mut state,
        &mut next_prepared,
        &owner,
    )
    .await
    .expect("process_chunk");
    let elapsed = t0.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(30),
        "storm must terminate via the bounded budget, took {elapsed:?}"
    );

    match outcome {
        ChunkOutcome::NeedsReview => {}
        _ => panic!("a 503 storm must degrade to NeedsReview"),
    }
    let translated = translation::read_translated(&ws, 1).await;
    assert!(
        translated.contains("honya:chunk 0"),
        "chunk marker committed"
    );
    assert!(
        translated.contains(translation::REVIEW_NEEDED_MARKER),
        "flagged, never silently dropped: {translated}"
    );
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(events.iter().any(|event| matches!(
        event,
        AppEvent::ChunkNeedsReview {
            salvaged: false,
            ..
        }
    )));

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn m10_storm_429_degrades_to_needs_review_after_bounded_hold() {
    // M10: same bound for a 429 storm — one stop-aware hold honoring the
    // (zero) Retry-After, then a flagged NeedsReview commit, never a loop.
    let (base, ws) = temp_ws("m10_storm_429");
    let client = Arc::new(AlwaysRateLimitedClient);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: false,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctl = RunControl::new();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: ctl.clone(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: "これはテストです。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut next_prepared = None;

    let t0 = std::time::Instant::now();
    let outcome = process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        None,
        None,
        &mut state,
        &mut next_prepared,
        &owner,
    )
    .await
    .expect("process_chunk");
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(30),
        "429 storm must terminate via the bounded budget"
    );

    match outcome {
        ChunkOutcome::NeedsReview => {}
        _ => panic!("a 429 storm must degrade to NeedsReview"),
    }
    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains(translation::REVIEW_NEEDED_MARKER));
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AppEvent::ChunkNeedsReview { .. }))
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn m10_partial_stream_is_salvaged_and_flagged_never_dropped() {
    // M10: a stream that dies mid-chunk after emitting Thai must keep that
    // Thai in a flagged commit (`salvaged: true`), never drop it.
    let (base, ws) = temp_ws("m10_partial_salvage");
    let client = Arc::new(PartialThenUnavailableClient);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: false,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctl = RunControl::new();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: ctl.clone(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: "これはテストです。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut next_prepared = None;

    let outcome = process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        None,
        None,
        &mut state,
        &mut next_prepared,
        &owner,
    )
    .await
    .expect("process_chunk");

    match outcome {
        ChunkOutcome::NeedsReview => {}
        _ => panic!("partial stream must salvage to NeedsReview"),
    }
    let translated = translation::read_translated(&ws, 1).await;
    assert!(
        translated.contains("ร่างบางส่วนที่รอดมาได้"),
        "partial Thai salvaged into the file: {translated}"
    );
    assert!(translated.contains(translation::REVIEW_NEEDED_MARKER));
    let reason = translation::read_review_reason(&ws, 1, 0);
    assert!(
        reason.contains("salvaged"),
        "flag carries the salvage note: {reason}"
    );
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AppEvent::ChunkNeedsReview { salvaged: true, .. }))
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn m10_cancel_keeps_prior_commits() {
    // M10: stopping mid-chapter aborts the in-flight chunk without writing it,
    // and chunks already committed stay byte-identical on disk.
    let (base, ws) = temp_ws("m10_cancel_commits");
    translation::append_chunk(&ws, 1, 0, "committed zero")
        .await
        .expect("seed chunk 0");
    let client = Arc::new(AlwaysRateLimitedClient);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 3,
        parallel_lookahead: false,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctl = RunControl::new();
    let stopper = ctl.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        stopper.stop();
    });
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: ctl.clone(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 1,
        text: "これはテストです。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut next_prepared = None;

    let outcome = process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        None,
        None,
        &mut state,
        &mut next_prepared,
        &owner,
    )
    .await
    .expect("process_chunk");

    match outcome {
        ChunkOutcome::Aborted { .. } => {}
        _ => panic!("a stopped hold must abort"),
    }
    let translated = translation::read_translated(&ws, 1).await;
    assert!(
        translated.contains("committed zero"),
        "prior commit survives the abort: {translated}"
    );
    assert!(
        !translated.contains("honya:chunk 1"),
        "in-flight chunk writes nothing: {translated}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

struct AlwaysUnavailableClient;

#[async_trait::async_trait]
impl LlmClient for AlwaysUnavailableClient {
    async fn chat(
        &self,
        _req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        Err(crate::llm::client::LlmError::Api {
            status: 503,
            message: "unavailable".to_string(),
        })
    }

    async fn chat_stream(
        &self,
        req: &crate::llm::ChatRequest,
        _on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        self.chat(req).await
    }
}

struct PartialThenUnavailableClient;

#[async_trait::async_trait]
impl LlmClient for PartialThenUnavailableClient {
    async fn chat(
        &self,
        _req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        Err(crate::llm::client::LlmError::Api {
            status: 503,
            message: "unavailable".to_string(),
        })
    }

    async fn chat_stream(
        &self,
        _req: &crate::llm::ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        on_delta(crate::llm::StreamDelta::Content(
            r#"{"thought_process":{"scene_analysis":"","glossary_check":""},"translated_text":"ร่างบางส่วนที่รอดมาได้"#,
        ));
        Err(crate::llm::client::LlmError::Api {
            status: 503,
            message: "unavailable".to_string(),
        })
    }
}

#[tokio::test]
async fn promoted_refusal_uses_the_authoritative_retry_loop() {
    let run = run_speculative_mode("lookahead_refusal", SpeculativeMode::Refusal, 2, 2).await;

    assert_eq!(run.translator_calls, 3);
    assert!(run.lookahead_enabled);
    assert!(!run.translated.contains("content policy"));
    assert!(run.events.iter().any(|event| matches!(
        event,
        AppEvent::ChunkRetry { feedback, .. }
            if feedback.contains("previous output was a refusal")
    )));
}

#[tokio::test]
async fn speculative_repetition_is_discarded_before_preview_or_review() {
    let run = run_speculative_mode("lookahead_repetition", SpeculativeMode::Repetition, 2, 1).await;

    assert_eq!(run.translator_calls, 3);
    // Both metadata turns are skipped by the prefilter (no discoveries),
    // so 6 usage tokens never happen.
    assert_eq!(run.usage.tokens.total, 34);
    assert!(!run.events.iter().any(|event| matches!(
        event,
        AppEvent::StreamDelta { delta, .. } if delta.contains("ก็ได้ครับก็ได้ครับ")
    )));
}

#[tokio::test]
async fn speculative_task_panic_falls_back_without_failing_the_chunk() {
    let run = run_speculative_mode("lookahead_panic", SpeculativeMode::Panic, 2, 1).await;

    assert_eq!(run.translator_calls, 3);
    assert!(run.translated.contains("ข้อความแปลที่สะอาด"));
    assert!(run.events.iter().any(|event| matches!(
        event,
        AppEvent::Log { msg, .. } if msg.contains("task failed")
    )));
}

struct CancellationGuard(Arc<AtomicBool>);

impl Drop for CancellationGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct HangingLookaheadClient {
    translator_calls: AtomicU32,
    speculative_started: Arc<AtomicBool>,
    speculative_cancelled: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl LlmClient for HangingLookaheadClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let call = self.translator_calls.fetch_add(1, Ordering::Relaxed) + 1;
                if call == 2 {
                    self.speculative_started.store(true, Ordering::Relaxed);
                    let _guard = CancellationGuard(Arc::clone(&self.speculative_cancelled));
                    std::future::pending::<()>().await;
                    unreachable!();
                }
                Ok(LookaheadTestClient::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": "ข้อความแปลแรก",
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => Ok(LookaheadTestClient::response(
                serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    ..Usage::default()
                },
            )),
            _ => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok(LookaheadTestClient::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum CancellationKind {
    Pause,
    Stop,
    WatchdogReset,
}

async fn assert_lookahead_cancellation(kind: CancellationKind) {
    let tag = match kind {
        CancellationKind::Pause => "lookahead_cancel_pause",
        CancellationKind::Stop => "lookahead_cancel_stop",
        CancellationKind::WatchdogReset => "lookahead_cancel_watchdog",
    };
    let (base, ws) = temp_ws(tag);
    let started = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let client = Arc::new(HangingLookaheadClient {
        translator_calls: AtomicU32::new(0),
        speculative_started: Arc::clone(&started),
        speculative_cancelled: Arc::clone(&cancelled),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: true,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as Arc<dyn LlmClient>),
        ws,
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let first = Chunk {
        index: 0,
        text: "最初の文。".to_string(),
        est_tokens: 5,
        start: Default::default(),
    };
    let second = Chunk {
        index: 1,
        text: "次の文。".to_string(),
        est_tokens: 5,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut prepared = None;
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &first,
        &mut acc,
        &wd,
        &mut None,
        None,
        None,
        Some(&second),
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();

    for _ in 0..50 {
        if started.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(started.load(Ordering::Relaxed));

    match kind {
        CancellationKind::Pause => {
            ctx.ctl.toggle_pause();
            discard_prepared_lookahead(
                &ctx,
                prepared.take().unwrap(),
                &mut acc,
                &mut state,
                "the run paused",
            )
            .await;
        }
        CancellationKind::Stop => {
            ctx.ctl.stop();
            discard_prepared_lookahead(
                &ctx,
                prepared.take().unwrap(),
                &mut acc,
                &mut state,
                "the run stopped",
            )
            .await;
        }
        CancellationKind::WatchdogReset => {
            abort_owned_lookahead(
                &ctx,
                &owner,
                &mut acc,
                &mut state,
                "the chapter watchdog reset the attempt",
            )
            .await;
            drop(prepared.take());
        }
    }

    assert!(cancelled.load(Ordering::Relaxed), "task future was dropped");
    assert!(owner.take().is_none(), "JoinHandle owner must be empty");
    let mut saw_cancelled = false;
    while let Ok(event) = rx.try_recv() {
        if matches!(event, AppEvent::Log { msg, .. } if msg.contains("lookahead cancelled")) {
            saw_cancelled = true;
        }
    }
    assert!(saw_cancelled);
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn pause_stop_and_watchdog_reset_abort_and_await_lookahead() {
    assert_lookahead_cancellation(CancellationKind::Pause).await;
    assert_lookahead_cancellation(CancellationKind::Stop).await;
    assert_lookahead_cancellation(CancellationKind::WatchdogReset).await;
}

struct PartialLookaheadClient {
    translator_calls: AtomicU32,
}

impl PartialLookaheadClient {
    fn schema(req: &crate::llm::ChatRequest) -> Option<&str> {
        match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        }
    }
}

#[async_trait::async_trait]
impl LlmClient for PartialLookaheadClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        match Self::schema(req) {
            Some("translation_result") => {
                self.translator_calls.fetch_add(1, Ordering::Relaxed);
                Ok(LookaheadTestClient::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": "ข้อความสมบูรณ์",
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => Ok(LookaheadTestClient::response(
                serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    ..Usage::default()
                },
            )),
            _ => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(LookaheadTestClient::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }

    async fn chat_stream(
        &self,
        req: &crate::llm::ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        if Self::schema(req) == Some("translation_result")
            && self.translator_calls.load(Ordering::Relaxed) == 1
        {
            self.translator_calls.fetch_add(1, Ordering::Relaxed);
            on_delta(crate::llm::StreamDelta::Content(
                r#"{"thought_process":{"scene_analysis":"","glossary_check":""},"translated_text":"ร่างบางส่วน"#,
            ));
            return Err(crate::llm::client::LlmError::Api {
                status: 0,
                message: "stream interrupted".to_string(),
            });
        }

        let response = self.chat(req).await?;
        if let Some(content) = response
            .choices
            .first()
            .and_then(|choice| choice.message.content.as_deref())
        {
            on_delta(crate::llm::StreamDelta::Content(content));
        }
        Ok(response)
    }
}

#[tokio::test]
async fn partial_speculative_stream_is_hidden_and_rerun_sequentially() {
    let (base, ws) = temp_ws("lookahead_partial_stream");
    let client = Arc::new(PartialLookaheadClient {
        translator_calls: AtomicU32::new(0),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: true,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks = [
        Chunk {
            index: 0,
            text: "最初の文。".to_string(),
            est_tokens: 5,
            start: Default::default(),
        },
        Chunk {
            index: 1,
            text: "次の文。".to_string(),
            est_tokens: 5,
            start: Default::default(),
        },
    ];
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut prepared = None;
    let mut pov = None;
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunks[0],
        &mut acc,
        &wd,
        &mut pov,
        None,
        None,
        Some(&chunks[1]),
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunks[1],
        &mut acc,
        &wd,
        &mut pov,
        Some(&chunks[0].text),
        prepared.take(),
        None,
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();

    assert_eq!(client.translator_calls.load(Ordering::Relaxed), 3);
    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("ข้อความสมบูรณ์"));
    assert!(!translated.contains("ร่างบางส่วน"));
    while let Ok(event) = rx.try_recv() {
        assert!(!matches!(
            event,
            AppEvent::StreamDelta { delta, .. } if delta.contains("ร่างบางส่วน")
        ));
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// A4 mock: first translator call reports a discovery so the metadata
/// turn really runs (slow non-schema chat); on the first metadata call
/// it pauses the run for ~350 ms mid-turn, then resumes.
struct PauseLookaheadClient {
    translator_calls: AtomicU32,
    metadata_started: AtomicBool,
    ctl: RunControl,
}

#[async_trait::async_trait]
impl LlmClient for PauseLookaheadClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let call = self.translator_calls.fetch_add(1, Ordering::Relaxed) + 1;
                let terms = if call == 1 {
                    serde_json::json!([{
                        "jp_term": "丘",
                        "translated_term": "เนินเขา",
                        "category": "place",
                        "gloss": "hill"
                    }])
                } else {
                    serde_json::json!([])
                };
                Ok(LookaheadTestClient::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": "ข้อความแปลที่สะอาด",
                        "pov": "",
                        "new_characters": [],
                        "new_terms": terms,
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => Ok(LookaheadTestClient::response(
                serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    ..Usage::default()
                },
            )),
            _ => {
                if !self.metadata_started.swap(true, Ordering::Relaxed) {
                    let ctl = self.ctl.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        ctl.toggle_pause();
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        ctl.toggle_pause();
                    });
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
                Ok(LookaheadTestClient::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }
}

/// A4: a pause during the metadata turn must not abort the speculative
/// lookahead call — after resume the prepared draft is reused via the
/// canonical-match check (2 translator calls), not re-billed (3).
#[tokio::test]
async fn pause_during_metadata_turn_keeps_lookahead_for_reuse() {
    let (base, ws) = temp_ws("lookahead_pause_reuse");
    let ctl = RunControl::new();
    let client = Arc::new(PauseLookaheadClient {
        translator_calls: AtomicU32::new(0),
        metadata_started: AtomicBool::new(false),
        ctl: ctl.clone(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead: true,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl,
        queue: ChapterQueue::default(),
    };
    let chunks = [
        Chunk {
            index: 0,
            text: "丘の上に立った。".to_string(),
            est_tokens: 5,
            start: Default::default(),
        },
        Chunk {
            index: 1,
            text: "次の文を読んだ。".to_string(),
            est_tokens: 5,
            start: Default::default(),
        },
    ];
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut prepared = None;
    let mut pov = None;
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunks[0],
        &mut acc,
        &wd,
        &mut pov,
        None,
        None,
        Some(&chunks[1]),
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();
    assert!(
        client.metadata_started.load(Ordering::Relaxed),
        "metadata turn must have run for the pause to land inside it"
    );
    assert!(
        prepared.is_some(),
        "pause must not discard the prepared lookahead"
    );
    process_chunk_with_lookahead(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunks[1],
        &mut acc,
        &wd,
        &mut pov,
        Some(&chunks[0].text),
        prepared.take(),
        None,
        None,
        &mut state,
        &mut prepared,
        &owner,
    )
    .await
    .unwrap();
    assert_eq!(
        client.translator_calls.load(Ordering::Relaxed),
        2,
        "speculative draft reused after resume, not re-billed"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A5 mock: every reviewer call fails with a generic (non-infra,
/// non-rate-limit) error — no verdict ever arrives.
struct NoVerdictReviewerClient {
    reviewer_calls: AtomicU32,
}

#[async_trait::async_trait]
impl LlmClient for NoVerdictReviewerClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema == Some("review_result") {
            self.reviewer_calls.fetch_add(1, Ordering::Relaxed);
            return Err(crate::llm::client::LlmError::Api {
                status: 400,
                message: "no verdict today".to_string(),
            });
        }
        Ok(LookaheadTestClient::response(
            "unused".to_string(),
            Usage::default(),
        ))
    }
}

/// A5: generic no-verdict reviewer errors retry at most twice even
/// with a larger attempt budget, then take the existing degrade path
/// (commit needs-review) instead of burning all `max` attempts.
#[tokio::test]
async fn reviewer_generic_errors_cap_at_two_attempts() {
    let (base, ws) = temp_ws("reviewer_no_verdict_cap");
    let client = Arc::new(NoVerdictReviewerClient {
        reviewer_calls: AtomicU32::new(0),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig::default();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let snapshot = chapter_snapshot(&ctx.ws, ctx.target_language);
    let chunk = Chunk {
        index: 0,
        text: "彼女は笑った。".to_string(),
        est_tokens: 8,
        start: Default::default(),
    };
    let wd = Watchdog::new(&cfg);
    let mut span = crate::agents::pipeline::telemetry::ChunkSpan::new(1, 0, None);
    let mut hold_failures = 0u32;
    let outcome = crate::agents::pipeline::review::run_reviewer_attempts(
        &ctx,
        &snapshot,
        &mut span,
        &wd,
        1,
        &chunk,
        1,
        5,
        "Sie lächelte.",
        &[],
        &[],
        "",
        &[],
        "",
        &mut hold_failures,
    )
    .await
    .expect("reviewer loop must degrade, not error");
    assert!(
        matches!(
            outcome,
            crate::agents::pipeline::review::ReviewerLoopOutcome::Done(_)
        ),
        "capped retries must land in the existing degrade path"
    );
    assert_eq!(
        client.reviewer_calls.load(Ordering::Relaxed),
        2,
        "exactly two reviewer calls despite max=5"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[derive(Default)]
struct BenchmarkClient {
    translator_prompts: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl LlmClient for BenchmarkClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                self.translator_prompts.lock().unwrap().push(
                    req.messages
                        .iter()
                        .filter_map(|message| message.content.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
                tokio::time::sleep(Duration::from_millis(30)).await;
                Ok(LookaheadTestClient::response(
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "วิเคราะห์",
                            "glossary_check": "ตรวจศัพท์"
                        },
                        "translated_text": "ข้อความแปลสำหรับวัดเวลา",
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string(),
                    Usage {
                        prompt_tokens: 4,
                        completion_tokens: 6,
                        total_tokens: 10,
                        ..Usage::default()
                    },
                ))
            }
            Some("review_result") => {
                tokio::time::sleep(Duration::from_millis(2)).await;
                Ok(LookaheadTestClient::response(
                    serde_json::json!({"status": "approve", "feedback": []}).to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                        ..Usage::default()
                    },
                ))
            }
            _ => {
                tokio::time::sleep(Duration::from_millis(30)).await;
                Ok(LookaheadTestClient::response(
                    "metadata complete".to_string(),
                    Usage {
                        prompt_tokens: 1,
                        completion_tokens: 2,
                        total_tokens: 3,
                        ..Usage::default()
                    },
                ))
            }
        }
    }
}

struct BenchmarkRun {
    elapsed: Duration,
    prompts: Vec<String>,
    translated: String,
}

async fn benchmark_run(tag: &str, parallel_lookahead: bool) -> BenchmarkRun {
    let (base, ws) = temp_ws(tag);
    let client = Arc::new(BenchmarkClient::default());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        parallel_lookahead,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks: Vec<Chunk> = (0..5)
        .map(|index| Chunk {
            index,
            text: format!("ベンチマーク用の第{}文。", index + 1),
            est_tokens: 8,
            start: Default::default(),
        })
        .collect();
    let wd = Watchdog::new(&cfg);
    let owner = LookaheadOwner::default();
    let mut state = LookaheadState::new(&cfg);
    let mut acc = Acc::default();
    let mut prepared = None;
    let mut pov = None;
    let started = Instant::now();
    for (index, chunk) in chunks.iter().enumerate() {
        let mut next_prepared = None;
        process_chunk_with_lookahead(
            &ctx,
            &chapter_snapshot(&ctx.ws, ctx.target_language),
            1,
            chunk,
            &mut acc,
            &wd,
            &mut pov,
            index
                .checked_sub(1)
                .map(|previous| chunks[previous].text.as_str()),
            prepared.take(),
            chunks.get(index + 1),
            chunks.get(index + 2).map(|next| next.text.as_str()),
            &mut state,
            &mut next_prepared,
            &owner,
        )
        .await
        .unwrap();
        prepared = next_prepared;
    }
    let elapsed = started.elapsed();
    abort_owned_lookahead(&ctx, &owner, &mut acc, &mut state, "benchmark cleanup").await;
    let translated = translation::read_translated(&ws, 1).await;
    let prompts = client.translator_prompts.lock().unwrap().clone();
    let _ = std::fs::remove_dir_all(&base);
    BenchmarkRun {
        elapsed,
        prompts,
        translated,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_client_lookahead_median_improves_at_least_twenty_percent() {
    let mut sequential_times = Vec::new();
    let mut parallel_times = Vec::new();
    for run in 0..5 {
        let sequential = benchmark_run(&format!("benchmark_seq_{run}"), false).await;
        let parallel = benchmark_run(&format!("benchmark_parallel_{run}"), true).await;
        assert_eq!(parallel.prompts, sequential.prompts);
        assert_eq!(parallel.translated, sequential.translated);
        sequential_times.push(sequential.elapsed);
        parallel_times.push(parallel.elapsed);
    }
    sequential_times.sort_unstable();
    parallel_times.sort_unstable();
    let sequential_median = sequential_times[sequential_times.len() / 2];
    let parallel_median = parallel_times[parallel_times.len() / 2];

    assert!(
        parallel_median.as_nanos() * 100 <= sequential_median.as_nanos() * 80,
        "median lookahead time {parallel_median:?} must improve at least 20% over {sequential_median:?}"
    );
}

#[tokio::test]
async fn local_audit_forces_retry_even_if_reviewer_approves() {
    let (base, ws) = temp_ws("audit_retry");
    let raw = "一文目。\n\n---\n\n二文目。";
    translation::write_raw(&ws, 1, raw).unwrap();

    let client = std::sync::Arc::new(AuditRetryClient::new(vec![
        "<div>一文目。</div>\n\n二文目。",
        "ประโยคแรก\n\n---\n\nประโยคที่สอง",
    ]));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let mut acc = Acc::default();
    let chunk = Chunk {
        index: 0,
        text: raw.to_string(),
        est_tokens: 1,
        start: Default::default(),
    };

    let wd = Watchdog::new(&ctx.cfg);
    match process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk")
    {
        ChunkOutcome::Committed => {}
        ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
            panic!("clean retry should be approved")
        }
    }

    assert_eq!(
        client.schema_calls("translation_result"),
        2,
        "audit findings should route back to the Translator"
    );
    assert_eq!(
        client.schema_calls("review_result"),
        2,
        "both attempts still pass through the Reviewer"
    );

    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("ประโยคแรก"));
    assert!(!translated.contains("<div>"));

    let mut saw_audit_feedback = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChunkRetry { feedback, .. } = ev
            && feedback.contains("Local audit")
        {
            saw_audit_feedback = true;
        }
    }
    assert!(
        saw_audit_feedback,
        "retry feedback should include local audit findings"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn punctuation_residue_is_normalized_before_audit_retry() {
    let (base, ws) = temp_ws("punctuation_residue");
    let raw = "彼女は小さく（本当に小さく）頷いた。";
    translation::write_raw(&ws, 1, raw).unwrap();

    let client = std::sync::Arc::new(AuditRetryClient::new(vec!["เธอพยักหน้า（เบาจริง ๆ）อย่างลังเล"]));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 1,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let mut acc = Acc::default();
    let chunk = Chunk {
        index: 0,
        text: raw.to_string(),
        est_tokens: 1,
        start: Default::default(),
    };

    let wd = Watchdog::new(&ctx.cfg);
    match process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk")
    {
        ChunkOutcome::Committed => {}
        ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
            panic!("normalized punctuation should be approved")
        }
    }

    assert_eq!(client.schema_calls("translation_result"), 1);
    assert_eq!(client.schema_calls("review_result"), 1);

    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("(เบาจริง ๆ)"));
    assert!(!translated.contains('（'));
    assert!(!translated.contains('）'));

    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChunkRetry { feedback, .. } = ev {
            assert!(
                !feedback.contains("Japanese punctuation"),
                "normalization should not spend a retry on punctuation residue: {feedback}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn repeated_stream_retries_only_the_active_chunk() {
    let (base, ws) = temp_ws("chunk_repeat_retry");
    let looped = "ก็ได้ครับ".repeat(20);
    let client = std::sync::Arc::new(AuditRetryClient::new(vec![&looped, "ข้อความแปลที่สะอาด"]));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk {
        index: 0,
        text: "これは短い文です。".to_string(),
        est_tokens: 1,
        start: Default::default(),
    };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    match process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk")
    {
        ChunkOutcome::Committed => {}
        ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
            panic!("clean retry should be approved")
        }
    }

    assert_eq!(
        client.schema_calls("translation_result"),
        2,
        "the repeated stream should spend one chunk retry"
    );
    assert_eq!(
        client.schema_calls("review_result"),
        1,
        "the repeated attempt should not reach the Reviewer"
    );

    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("ข้อความแปลที่สะอาด"));
    assert!(!translated.contains(&looped));

    let mut saw_chunk_retry = false;
    let mut saw_chapter_loop = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::ChunkRetry { feedback, .. }
                if feedback.contains("started repeating inside this chunk") =>
            {
                saw_chunk_retry = true;
            }
            AppEvent::ChapterLooping { .. } => saw_chapter_loop = true,
            _ => {}
        }
    }
    assert!(
        saw_chunk_retry,
        "repetition should surface as a chunk retry"
    );
    assert!(
        !saw_chapter_loop,
        "repetition must not wipe and retranslate the whole chapter"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn translator_retry_keeps_review_feedback_after_generic_retry() {
    let (base, ws) = temp_ws("review_feedback_after_repeat");
    let looped = "ก็ได้ครับ".repeat(20);
    let client = std::sync::Arc::new(ReviewRetryContextClient::new(vec![
        "อากุริยิ้ม",
        &looped,
        "คุณอากุริยิ้ม",
    ]));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 3,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk {
        index: 0,
        text: "亜玖璃さんは笑った。".to_string(),
        est_tokens: 1,
        start: Default::default(),
    };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    match process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk")
    {
        ChunkOutcome::Committed => {}
        ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
            panic!("final retry should be approved")
        }
    }

    assert_eq!(client.schema_calls("translation_result"), 3);
    assert_eq!(client.schema_calls("review_result"), 2);

    let third_prompt = client.translator_prompt(2);
    assert!(third_prompt.contains("started repeating inside this chunk"));
    assert!(third_prompt.contains("Reviewer says use คุณอากุริ"));
    assert!(third_prompt.contains("<<REVIEWER_FEEDBACK: RETRY 3"));

    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("คุณอากุริยิ้ม"));

    let _ = std::fs::remove_dir_all(&base);
}

/// M5: a clean low-risk draft in Selective mode skips the LLM reviewer call.
#[tokio::test]
async fn selective_clean_draft_bypasses_reviewer() {
    let (base, ws) = temp_ws("selective_bypass");
    let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
        vec!["คุณอากุริยิ้ม"],
        vec![None],
    ));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            review_mode: ReviewMode::Selective,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk {
        index: 0,
        text: "亜玖璃さんは笑った。".to_string(),
        est_tokens: 1,
        start: Default::default(),
    };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    let outcome = process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk");
    assert!(matches!(outcome, ChunkOutcome::Committed));

    assert_eq!(
        client.schema_calls("review_result"),
        0,
        "a clean low-risk draft must skip the LLM reviewer entirely"
    );
    assert_eq!(client.schema_calls("translation_result"), 1);

    let mut bypass_logged = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = ev
            && msg.contains("selective review: bypassed reviewer")
        {
            bypass_logged = true;
        }
    }
    assert!(
        bypass_logged,
        "every bypass must be logged with its risk score"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// M5: a draft with a paragraph-count mismatch routes to the LLM reviewer.
#[tokio::test]
async fn selective_risky_draft_routes_to_reviewer() {
    let (base, ws) = temp_ws("selective_risky");
    let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
        vec!["แมวนอนอยู่ริมหน้าต่าง"],
        vec![None],
    ));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            review_mode: ReviewMode::Selective,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk { index: 0, text: "猫が窓辺で眠っている。今日はとても静かな午後だった。\n\n鳥が鳴いている。明日も晴れるだろうと思う。"
        .to_string(), est_tokens: 8, start: Default::default() };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    let outcome = process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk");
    assert!(matches!(outcome, ChunkOutcome::Committed));

    assert_eq!(
        client.schema_calls("review_result"),
        1,
        "a paragraph-mismatched draft must get a real review"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// M5 fail-open: an empty translation never bypasses — it goes to the
/// reviewer and lands as NeedsReview, never as a silent commit.
#[tokio::test]
async fn selective_empty_draft_never_bypasses() {
    let (base, ws) = temp_ws("selective_empty");
    let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
        vec!["", ""],
        vec![None, None],
    ));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            review_mode: ReviewMode::Selective,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk {
        index: 0,
        text: "亜玖璃さんは笑った。今日はとても静かな午後だった。".to_string(),
        est_tokens: 4,
        start: Default::default(),
    };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    let outcome = process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk");
    assert!(
        matches!(outcome, ChunkOutcome::NeedsReview),
        "uncertain input must fail open to review, never bypass"
    );
    assert!(
        client.schema_calls("review_result") >= 1,
        "uncertain input must route to the reviewer"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn empty_reviewer_reject_retries_reviewer_not_translator() {
    let (base, ws) = temp_ws("empty_reviewer_reject");
    let client = std::sync::Arc::new(ReviewRetryContextClient::with_review_responses(
        vec!["คุณอากุริยิ้ม"],
        vec![Some(vec![]), None],
    ));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let chunk = Chunk {
        index: 0,
        text: "亜玖璃さんは笑った。".to_string(),
        est_tokens: 1,
        start: Default::default(),
    };
    let wd = Watchdog::new(&ctx.cfg);
    let mut acc = Acc::default();

    match process_chunk(
        &ctx,
        &chapter_snapshot(&ctx.ws, ctx.target_language),
        1,
        &chunk,
        &mut acc,
        &wd,
        &mut None,
        None,
    )
    .await
    .expect("process_chunk")
    {
        ChunkOutcome::Committed => {}
        ChunkOutcome::NeedsReview | ChunkOutcome::Aborted { .. } => {
            panic!("reviewer retry should approve")
        }
    }

    assert_eq!(client.schema_calls("translation_result"), 1);
    assert_eq!(client.schema_calls("review_result"), 2);

    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("คุณอากุริยิ้ม"));

    let mut saw_empty_reject_retry = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChunkRetry { feedback, .. } = ev
            && feedback.contains("rejected without feedback")
        {
            saw_empty_reject_retry = true;
        }
    }
    assert!(
        saw_empty_reject_retry,
        "empty reviewer reject should be retried as a reviewer problem"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn pipeline_resumes_from_committed_chunk_markers() {
    let (base, ws) = temp_ws("resume");
    // Eight distinct ~300-token paragraphs: above the short-chapter
    // rule (≤2200 tokens or ≤6 paragraphs stays whole) so resume spans
    // several chunks.
    let raw = format!(
        "# 第一章\n\n{}",
        (1..=8)
            .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        ..crate::model::AppConfig::default()
    };
    let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
    assert!(
        chunks.len() >= 3,
        "test raw should create multiple chunks: {chunks:?}"
    );

    translation::write_raw(&ws, 1, &raw).unwrap();
    let h0 = translation::source_chunk_hash(
        &chunks[0].text,
        &translation::ChunkResumeKey {
            chunk_index: 0,
            translator_model: &super::commit::translator_model_id(
                &crate::model::ModelSet::default().translator,
            ),
            style_fingerprint: &super::commit::resume_style_fingerprint(&ws, TargetLanguage::Thai),
            target_language: TargetLanguage::Thai,
            source_code: &super::commit::resume_source_code_for_code(
                SourceLanguage::Auto.resolve_for_text(&raw),
            ),
            effort: super::commit::resume_effort(&crate::model::ModelSet::default().translator),
            prompt_version: &super::commit::resume_prompt_version(
                TargetLanguage::Thai,
                SourceLanguage::Auto,
                crate::model::DomainProfile::Literary,
            ),
        },
    );
    translation::append_chunk_with_hash(&ws, 1, 0, "ข้อความเดิม", &h0)
        .await
        .unwrap();
    translation::append_chunk_needs_review(&ws, 1, 1, "คำแปลที่ต้องตรวจ", 3, TargetLanguage::German)
        .await
        .unwrap();

    let client = std::sync::Arc::new(CountingClient::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg,
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };

    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    assert_eq!(
        client.schema_calls("translation_result"),
        chunks.len() - 1,
        "only the clean existing marker should be skipped; review-needed chunks rerun"
    );
    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("ข้อความเดิม"));
    assert!(
        !translated.contains(translation::REVIEW_NEEDED_MARKER),
        "approved retranslation should remove stale review-needed markers"
    );
    assert!(translation::review_needed_chunk_indices_in(&translated).is_empty());
    let committed = translation::committed_chunk_indices_in(&translated);
    assert_eq!(
        committed.len(),
        chunks.len(),
        "all chunks should be present after resume"
    );

    let mut saw_resume_log = false;
    let mut saw_recheck_log = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = ev {
            if msg.contains("resuming from translated file") {
                saw_resume_log = true;
            }
            if msg.contains("rechecking") {
                saw_recheck_log = true;
            }
        }
    }
    assert!(saw_resume_log, "resume should be visible in the run log");
    assert!(
        saw_recheck_log,
        "review-needed chunks should be visibly rerun"
    );

    let _ = std::fs::remove_dir_all(&base);
}

fn chapter_resume_ctx(
    ws: &Workspace,
    cfg: crate::model::AppConfig,
    client: std::sync::Arc<CountingClient>,
    source: SourceLanguage,
    target: TargetLanguage,
) -> (PipelineCtx, tokio::sync::mpsc::UnboundedReceiver<AppEvent>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (
        PipelineCtx {
            clients: ClientSet::single(client as std::sync::Arc<dyn crate::llm::client::LlmClient>),
            ws: ws.clone(),
            models: crate::model::ModelSet::default(),
            cfg,
            target_language: target,
            source_language: source,
            tx: crate::model::EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::new(vec![]),
        },
        rx,
    )
}

fn hash_verified_with_code(
    ws: &Workspace,
    on_disk: &str,
    chunks: &[Chunk],
    code: &str,
    target: TargetLanguage,
    source_for_prompt: SourceLanguage,
) -> BTreeSet<u32> {
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|chunk| (chunk.index as u32, chunk.text.as_str()))
        .collect();
    let prompt_version = super::commit::resume_prompt_version(
        target,
        source_for_prompt,
        crate::model::DomainProfile::Literary,
    );
    translation::hash_verified_clean_indices(
        on_disk,
        &sources,
        &super::commit::translator_model_id(&crate::model::ModelSet::default().translator),
        &super::commit::resume_style_fingerprint(ws, target),
        target,
        code,
        super::commit::resume_effort(&crate::model::ModelSet::default().translator),
        &prompt_version,
    )
}

/// Auto project + Japanese chapter text: the chapter-start resolution
/// binds `ja` (not `und`) on verify and commit alike, so a rerun
/// resumes every chunk the first run committed.
#[tokio::test]
async fn auto_jp_chapter_binds_detected_ja_verify_and_commit() {
    let (base, ws) = temp_ws("resume_auto_ja");
    let raw = format!(
        "# 第一章\n\n{}",
        (1..=8)
            .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        ..crate::model::AppConfig::default()
    };
    let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
    assert!(chunks.len() >= 3, "test raw should create multiple chunks");
    translation::write_raw(&ws, 1, &raw).unwrap();
    let client = std::sync::Arc::new(CountingClient::default());
    let (ctx, _rx) = chapter_resume_ctx(
        &ws,
        cfg.clone(),
        client.clone(),
        SourceLanguage::Auto,
        TargetLanguage::Thai,
    );
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");
    assert_eq!(client.schema_calls("translation_result"), chunks.len());
    let on_disk = translation::read_translated(&ws, 1).await;
    let all: BTreeSet<u32> = chunks.iter().map(|c| c.index as u32).collect();
    assert_eq!(
        hash_verified_with_code(
            &ws,
            &on_disk,
            &chunks,
            "ja",
            TargetLanguage::Thai,
            SourceLanguage::Auto
        ),
        all,
        "commit hashes must bind the detected chapter code ja"
    );
    assert!(
        hash_verified_with_code(
            &ws,
            &on_disk,
            &chunks,
            "und",
            TargetLanguage::Thai,
            SourceLanguage::Auto
        )
        .is_empty(),
        "commit hashes must not bind the textless und fallback"
    );
    let (ctx2, _rx2) = chapter_resume_ctx(
        &ws,
        cfg,
        client.clone(),
        SourceLanguage::Auto,
        TargetLanguage::Thai,
    );
    run_pipeline(ctx2, vec![1]).await.expect("rerun");
    assert_eq!(
        client.schema_calls("translation_result"),
        chunks.len(),
        "rerun resumes every committed chunk: verify and commit share the chapter code"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Auto project + undecidable text: binding stays `und` and the
/// unresolved-Auto warning record fires visibly (once per process —
/// the test re-arms the warn-once gate and pins visibility at the
/// feed tail right after a direct resolution, since a count taken
/// after the whole pipeline run would race the shared 256-line ring).
#[tokio::test]
async fn auto_undecidable_chapter_binds_und_and_warns() {
    let (base, ws) = temp_ws("resume_auto_und");
    let raw = format!(
        "# 1\n\n{}",
        (1..=8)
            .map(|i| format!(
                "mark{i} {}",
                "blorp qwix zrelm ponaf vexil tundra molka ".repeat(25)
            ))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    assert_eq!(
        SourceLanguage::Auto.resolve_for_text(&raw),
        crate::model::LanguageCode::UND
    );
    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        ..crate::model::AppConfig::default()
    };
    let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
    assert!(chunks.len() >= 3, "test raw should create multiple chunks");
    translation::write_raw(&ws, 1, &raw).unwrap();
    let client = std::sync::Arc::new(CountingClient::default());
    let (ctx, _rx) = chapter_resume_ctx(
        &ws,
        cfg,
        client.clone(),
        SourceLanguage::Auto,
        TargetLanguage::Thai,
    );
    crate::model::reset_auto_unresolved_warning_for_tests();
    assert_eq!(
        SourceLanguage::Auto.resolve_for_text(&raw),
        crate::model::LanguageCode::UND
    );
    let feed = crate::debug::bus::global().feed_lines();
    assert!(
        feed.iter()
            .rev()
            .take(64)
            .any(|line| line.contains("generic undetermined code `und`")),
        "unresolved Auto chapter must leave a visible warning record"
    );
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");
    let on_disk = translation::read_translated(&ws, 1).await;
    let all: BTreeSet<u32> = chunks.iter().map(|c| c.index as u32).collect();
    assert_eq!(
        hash_verified_with_code(
            &ws,
            &on_disk,
            &chunks,
            "und",
            TargetLanguage::Thai,
            SourceLanguage::Auto
        ),
        all,
        "undecidable Auto chapter binds und on the commit side too"
    );
    assert!(
        hash_verified_with_code(
            &ws,
            &on_disk,
            &chunks,
            "ja",
            TargetLanguage::Thai,
            SourceLanguage::Auto
        )
        .is_empty(),
        "undecidable text must never bind a guessed ja"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Known project: the configured code passes through regardless of
/// the chapter text (here: German project, Japanese text binds `de`).
#[tokio::test]
async fn known_source_chapter_binds_configured_code_not_detected() {
    let (base, ws) = temp_ws("resume_known_de");
    let raw = format!(
        "# 第一章\n\n{}",
        (1..=8)
            .map(|i| format!("第{i}文目。つづきです。"))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        // One attempt: this test pins resume-skip via the binding, not
        // audit retries on the mock's fixed short output.
        max_attempts: 1,
        ..crate::model::AppConfig::default()
    };
    // The pipeline chunks with the configured source's profile (U10
    // wiring), so the fixture must pre-commit with the same DE-profile
    // chunking — legacy detect-based chunking would pick `ja` here.
    let chunks = crate::agents::chunk::chunk_chapter_with_profile(
        &raw,
        cfg.chunk_target_tokens,
        cfg.chunk_hard_cap_tokens,
        &crate::model::profile_for(&crate::model::LanguageCode::DE),
    );
    assert!(chunks.len() >= 3, "test raw should create multiple chunks");
    translation::write_raw(&ws, 1, &raw).unwrap();
    let h0 = translation::source_chunk_hash(
        &chunks[0].text,
        &translation::ChunkResumeKey {
            chunk_index: 0,
            translator_model: &super::commit::translator_model_id(
                &crate::model::ModelSet::default().translator,
            ),
            style_fingerprint: &super::commit::resume_style_fingerprint(&ws, TargetLanguage::Thai),
            target_language: TargetLanguage::Thai,
            source_code: &super::commit::resume_source_code_for_code(
                crate::model::LanguageCode::DE,
            ),
            effort: super::commit::resume_effort(&crate::model::ModelSet::default().translator),
            prompt_version: &super::commit::resume_prompt_version(
                TargetLanguage::Thai,
                SourceLanguage::German,
                crate::model::DomainProfile::Literary,
            ),
        },
    );
    translation::append_chunk_with_hash(&ws, 1, 0, "ข้อความเดิม", &h0)
        .await
        .unwrap();
    let client = std::sync::Arc::new(CountingClient::default());
    let (ctx, mut rx) = chapter_resume_ctx(
        &ws,
        cfg,
        client.clone(),
        SourceLanguage::German,
        TargetLanguage::Thai,
    );
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");
    // Expected calls derive from the pipeline's own chunking (its
    // DE-profile packing of this Japanese text differs from the
    // fixture's chunk count); chunk 0 is the pre-committed one.
    let mut total_chunks = 0usize;
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::ChapterChunked {
            total_chunks: n, ..
        } = event
        {
            total_chunks = n;
        }
    }
    assert!(total_chunks >= 2, "pipeline should chunk the chapter");
    assert_eq!(
        client.schema_calls("translation_result"),
        total_chunks - 1,
        "known de binding resumes the pre-committed chunk despite Japanese text"
    );
    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("ข้อความเดิม"));
    let _ = std::fs::remove_dir_all(&base);
}

/// Delegates to `CountingClient` but stamps a served tier onto the usage,
/// mimicking the OpenRouter `service_tier` response echo.
struct TierEchoClient {
    inner: CountingClient,
    tier: Option<crate::llm::ServedTier>,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for TierEchoClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let mut resp = self.inner.chat(req).await?;
        if let Some(u) = resp.usage.as_mut() {
            u.served_tier = self.tier;
        }
        Ok(resp)
    }
}

async fn run_with_tier_echo(
    tag: &str,
    served: Option<crate::llm::ServedTier>,
) -> Vec<(LogLevel, String)> {
    let (base, ws) = temp_ws(tag);
    // Eight distinct paragraphs (~2800 tokens): above the short-chapter
    // rule so the run spans several chunks. No katakana names, so the
    // orchestrator prefilter still skips its turn.
    let raw: String = (1..=8)
        .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
        .collect::<Vec<_>>()
        .join("\n\n");
    translation::write_raw(&ws, 1, &raw).unwrap();

    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        service_tier: Some(ServiceTier::Flex),
        // Tier matching is asserted on the serial translator+reviewer
        // turns, so pin the Always review mode here.
        review_mode: crate::model::ReviewMode::Always,
        ..crate::model::AppConfig::default()
    };
    let chunks = chunk_chapter(&raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
    assert!(
        chunks.len() >= 2,
        "need several chunks to prove per-model dedup"
    );

    let client = std::sync::Arc::new(TierEchoClient {
        inner: CountingClient::default(),
        tier: served,
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client as std::sync::Arc<dyn crate::llm::client::LlmClient>),
        ws,
        models: crate::model::ModelSet::default(),
        cfg,
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    let mut tier_logs = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { level, msg } = ev
            && msg.starts_with("service tier")
        {
            tier_logs.push((level, msg));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    tier_logs
}

#[tokio::test]
async fn service_tier_fallback_warns_once_per_model() {
    let logs = run_with_tier_echo("tier_fallback", None).await;
    // One notice per called model (translator/reviewer — the Orchestrator
    // turn is skipped by the prefilter, so it never logs), not per chunk.
    assert_eq!(logs.len(), 2, "{logs:?}");
    assert!(
        logs.iter()
            .all(|(level, msg)| matches!(level, LogLevel::Warn)
                && msg.contains("flex not applied")
                && msg.contains("standard rate")),
        "{logs:?}"
    );
}

#[tokio::test]
async fn service_tier_match_confirms_once_per_model() {
    let logs = run_with_tier_echo("tier_match", Some(crate::llm::ServedTier::Flex)).await;
    // Translator + reviewer only; the Orchestrator turn is skipped by the
    // prefilter and logs nothing.
    assert_eq!(logs.len(), 2, "{logs:?}");
    assert!(
        logs.iter()
            .all(|(level, msg)| matches!(level, LogLevel::Info) && msg.contains("flex active")),
        "{logs:?}"
    );
}

/// The reference context injected per chunk must scope to terms/characters the
/// chunk actually uses — otherwise it balloons with the whole accumulated
/// roster as a volume progresses.
#[test]
fn orchestrator_prefilter_skips_fully_indexed_chunks() {
    let (base, ws) = temp_ws("orch_prefilter");
    glossary::upsert(&ws, term("Nighthawk", "Nachtschwinge")).unwrap();
    characters::upsert(&ws, character("klein", "Klein", "Klein")).unwrap();

    // Every name-like token already indexed -> covered.
    assert!(chunk_proper_nouns_covered(&ws, "Klein met the Nighthawks."));
    // One unknown proper noun -> orchestrator turn stays necessary.
    assert!(!chunk_proper_nouns_covered(
        &ws,
        "Klein met the Nighthawks and Lyra."
    ));
    // No name-like tokens at all -> nothing to record.
    assert!(chunk_proper_nouns_covered(&ws, "the rain kept falling."));
    // Katakana names route through the same cover check.
    assert!(!chunk_proper_nouns_covered(&ws, "アリスが笑った。"));

    let _ = std::fs::remove_dir_all(&base);
}

/// Sentence-initial English function words are capitalization noise, not
/// new names: they must not trigger an Orchestrator turn on their own.
#[test]
fn orchestrator_prefilter_ignores_sentence_initial_stopwords() {
    let (base, ws) = temp_ws("orch_stopwords");
    // No roster at all: pure function-word sentences need no turn.
    assert!(chunk_proper_nouns_covered(&ws, "The rain kept falling."));
    assert!(chunk_proper_nouns_covered(
        &ws,
        "He walked home. She smiled."
    ));
    // A mid-sentence capitalized new name still triggers.
    assert!(!chunk_proper_nouns_covered(
        &ws,
        "He met Lyra by the river."
    ));
    assert!(!chunk_proper_nouns_covered(
        &ws,
        "Then Klein drew his sword."
    ));
    // A stopword that is genuinely on the roster stays covered either way.
    glossary::upsert(&ws, term("They", "Sie")).unwrap();
    assert!(chunk_proper_nouns_covered(&ws, "They marched at dawn."));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn reference_ctx_scopes_to_chunk() {
    let (base, ws) = temp_ws("ref");
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    glossary::upsert(&ws, term("王都", "ราชธานี")).unwrap();
    characters::upsert(
        &ws,
        Character {
            id: "subaru".into(),
            jp_name: "スバル".into(),
            translated_name: "สบารุ".into(),
            romaji: None,
            gender: None,
            honorific: None,
            speech_style: None,
            relationships: Vec::new(),
            aliases: Vec::new(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
            ..Default::default()
        },
    )
    .unwrap();

    // The chunk references 聖剣 and スバル, but never 王都.
    let ctx = build_reference_ctx(&ws, "スバルは聖剣を抜いた。", None);
    assert!(
        ctx.contains("聖剣"),
        "in-chunk term must be injected:\n{ctx}"
    );
    assert!(
        ctx.contains("スバル"),
        "in-chunk character must be injected"
    );
    assert!(
        !ctx.contains("王都") && !ctx.contains("ราชธานี"),
        "absent term must NOT balloon the context:\n{ctx}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// English term matching is case-insensitive and tolerates inflections, so a
/// glossary entry for "sword" also fires on "Swords", "swords" or "drawing".
#[test]
fn reference_ctx_matches_case_and_inflections() {
    let (base, ws) = temp_ws("ref_infl");
    glossary::upsert(&ws, term("sword", "Schwert")).unwrap();

    for chunk in [
        "He drew his SWORD.",
        "The swords clashed.",
        "The sword's hilt broke.",
    ] {
        let ctx = build_reference_ctx(&ws, chunk, None);
        assert!(
            ctx.contains("sword"),
            "inflected/cased mention must inject the term ({chunk}):\n{ctx}"
        );
    }
    let ctx = build_reference_ctx(&ws, "He drew his knife.", None);
    assert!(
        !ctx.contains("sword"),
        "unrelated chunk must not inject the term:\n{ctx}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn streaming_flush_commits_contiguous_prefix_only() {
    use std::collections::BTreeMap;
    let mut buf: BTreeMap<usize, &str> = BTreeMap::from([(0, "a"), (3, "d")]);
    let expected = [0usize, 2, 3];
    let mut next = 0usize;
    let first = pop_contiguous_ready(&mut buf, &expected, &mut next);
    assert_eq!(first, vec!["a"]);
    assert_eq!(next, 1);
    assert!(buf.contains_key(&3));
    buf.insert(2, "c");
    let second = pop_contiguous_ready(&mut buf, &expected, &mut next);
    assert_eq!(second, vec!["c", "d"]);
    assert_eq!(next, 3);
    assert!(buf.is_empty());
}

#[test]
fn streaming_flush_skips_clean_committed_middle_hole() {
    use std::collections::BTreeMap;
    // Chunk 1 already clean-committed on disk, so the pending set is
    // [0, 2, 3] and index-ordered popping must not stall at the hole.
    let mut buf: BTreeMap<usize, &str> = BTreeMap::from([(2, "c"), (3, "d")]);
    let expected = [0usize, 2, 3];
    let mut next = 0usize;
    assert!(pop_contiguous_ready(&mut buf, &expected, &mut next).is_empty());
    assert_eq!(next, 0);
    buf.insert(0, "a");
    let ready = pop_contiguous_ready(&mut buf, &expected, &mut next);
    assert_eq!(ready, vec!["a", "c", "d"]);
    assert_eq!(next, 3);
    assert!(buf.is_empty());
    // Leading hole: chunk 0 clean-committed, pending starts at 1.
    let mut buf: BTreeMap<usize, &str> = BTreeMap::from([(1, "b"), (2, "c")]);
    let expected = [1usize, 2];
    let mut next = 0usize;
    assert_eq!(
        pop_contiguous_ready(&mut buf, &expected, &mut next),
        vec!["b", "c"]
    );
    assert_eq!(next, 2);
    assert!(buf.is_empty());
}

fn predecessor_result(translated: Option<&str>, guard_errors: Vec<String>) -> ParallelChunkResult {
    ParallelChunkResult {
        chunk: std::sync::Arc::new(Chunk {
            index: 0,
            text: "source".to_string(),
            est_tokens: 1,
            start: Default::default(),
        }),
        out: translated.map(|t| TranslatorOut {
            thought_process: ThoughtProcess::default(),
            translated_text: t.to_string(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        }),
        usage: Usage::default(),
        translator_model: ModelSet::default().translator.clone(),
        guard_errors,
        aborted: None,
        pressure: None,
    }
}

#[test]
fn approved_predecessor_tail_only_chains_finished_approved_results() {
    let text = "Eins. Zwei. Drei. Vier. Fünf.";
    let approved = predecessor_result(Some(text), Vec::new());
    assert_eq!(
        approved_predecessor_tail(&approved, 3, TargetLanguage::German),
        Some(vec![
            "Drei.".to_string(),
            "Vier.".to_string(),
            "Fünf.".to_string()
        ]),
        "last continuity_sentences sentences of the predecessor"
    );
    // Guard-failed drafts land as needs-review, never chapter text: no chain.
    let failed = predecessor_result(Some(text), vec!["paragraphs mismatch".to_string()]);
    assert_eq!(
        approved_predecessor_tail(&failed, 3, TargetLanguage::German),
        None
    );
    // Nothing usable came back: no chain.
    let empty = predecessor_result(None, Vec::new());
    assert_eq!(
        approved_predecessor_tail(&empty, 3, TargetLanguage::German),
        None
    );
    // Continuity off or empty text: no chain (snapshot fallback stays empty too).
    assert_eq!(
        approved_predecessor_tail(&approved, 0, TargetLanguage::German),
        None
    );
    let blank = predecessor_result(Some(""), Vec::new());
    assert_eq!(
        approved_predecessor_tail(&blank, 3, TargetLanguage::German),
        None
    );
}

#[test]
fn predecessor_continuity_chains_direct_predecessor_only() {
    use std::collections::BTreeMap;
    // Chunk 1 is clean-committed (hole in pending index space).
    let chunks: Vec<Chunk> = [0usize, 2, 3]
        .into_iter()
        .map(|index| Chunk {
            index,
            text: "source".to_string(),
            est_tokens: 1,
            start: Default::default(),
        })
        .collect();
    let tail0 = vec!["Tail von Chunk null.".to_string()];
    let tails: BTreeMap<usize, Vec<String>> = BTreeMap::from([(0, tail0.clone())]);
    // No predecessor at position 0.
    assert_eq!(predecessor_continuity(&chunks, 0, &tails), None);
    // Direct predecessor (chunk 0) finished: chain its tail.
    assert_eq!(
        predecessor_continuity(&chunks, 1, &tails),
        Some(tail0.clone())
    );
    // Direct predecessor (chunk 2) unfinished: no skipping ahead to chunk 0.
    assert_eq!(predecessor_continuity(&chunks, 2, &tails), None);
    let tail2 = vec!["Tail von Chunk zwei.".to_string()];
    let tails: BTreeMap<usize, Vec<String>> = BTreeMap::from([(0, tail0), (2, tail2.clone())]);
    assert_eq!(predecessor_continuity(&chunks, 2, &tails), Some(tail2));
}

#[test]
fn zero_call_commit_skips_presync_and_empty_discoveries() {
    use crate::model::OrchestratorMode;
    assert!(should_skip_orchestrator_turn(
        OrchestratorMode::PerChunk,
        false
    ));
    assert!(should_skip_orchestrator_turn(
        OrchestratorMode::ChapterPreSync,
        true
    ));
    assert!(should_skip_orchestrator_turn(
        OrchestratorMode::ChapterPreSync,
        false
    ));
    assert!(!should_skip_orchestrator_turn(
        OrchestratorMode::PerChunk,
        true
    ));
}

#[test]
fn term_in_chunk_covers_case_and_inflections() {
    assert!(term_in_chunk(&"he drew his SWORD".to_lowercase(), "sword"));
    assert!(term_in_chunk(&"they walked home".to_lowercase(), "walk"));
    assert!(term_in_chunk(&"he makes bread".to_lowercase(), "make"));
    assert!(term_in_chunk(&"she is making tea".to_lowercase(), "make"));
    assert!(term_in_chunk(&"the boxes are full".to_lowercase(), "box"));
    // Spec probes: genitive and plural of known names.
    assert!(term_in_chunk(&"klein's decision".to_lowercase(), "klein"));
    assert!(term_in_chunk(&"klein’s decision".to_lowercase(), "klein"));
    assert!(term_in_chunk(
        &"the nighthawks gather".to_lowercase(),
        "nighthawk"
    ));
    assert!(!term_in_chunk(&"he drew his knife".to_lowercase(), "sword"));
    // Token rule (W8): a term occurring only inside a foreign word is no hit.
    assert!(!term_in_chunk(&"he partly agreed".to_lowercase(), "art"));
    assert!(!term_in_chunk(&"nearly there".to_lowercase(), "near"));
    assert!(!term_in_chunk(
        &"the swordfish swam".to_lowercase(),
        "sword"
    ));
    assert!(term_in_chunk(&"the art of war".to_lowercase(), "art"));
    // Irregular plurals are not token variants (no s/es/ed/ing): substring
    // acceptance of "ox" in "oxen" was the old false-positive contract.
    assert!(!term_in_chunk(&"oxen graze".to_lowercase(), "ox"));
    assert!(term_in_chunk(&"oxen graze".to_lowercase(), "oxen"));
    assert!(term_in_chunk(&"スバルは立った".to_lowercase(), "スバル"));
    // Multi-word terms match as token sequences; last-token flexion counts.
    assert!(term_in_chunk(
        &"the night shift ended".to_lowercase(),
        "night shift"
    ));
    assert!(term_in_chunk(
        &"the night shifts ended".to_lowercase(),
        "night shift"
    ));
    assert!(!term_in_chunk(
        &"the nightshift ended".to_lowercase(),
        "night shift"
    ));
    // Hyphen and space are both separators, on needle and haystack alike.
    assert!(term_in_chunk(
        &"a well known fact".to_lowercase(),
        "well-known"
    ));
}

/// A chunk that uses only a character's alias (bare given name) must still pull
/// in the one canonical entry, so the agents don't see them as a new person.
#[test]
fn reference_ctx_matches_alias() {
    let (base, ws) = temp_ws("ref_alias");
    let yuu = Character {
        id: "yuu".into(),
        jp_name: "有月勇".into(),
        translated_name: "อาริทสึกิ ยู".into(),
        romaji: Some("Aritsuki Yuu".into()),
        gender: None,
        honorific: None,
        speech_style: None,
        relationships: Vec::new(),
        aliases: vec!["勇".into()],
        also_called: Vec::new(),
        notes: None,
        first_seen_chapter: None,
        ..Default::default()
    };
    // Persist the canonical entry with its alias.
    characters::upsert(&ws, yuu).unwrap();

    // The chunk only ever says 勇, never the full 有月勇.
    let ctx = build_reference_ctx(&ws, "勇は立ち上がった。", None);
    assert!(
        ctx.contains("อาริทสึกิ ยู"),
        "alias match must inject the canonical character:\n{ctx}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Carry-forward: a character present only in the PREVIOUS chunk (referred to in
/// this chunk by pronoun only) must stay in the injected roster, so POV/pronoun
/// guidance doesn't silently drop across a chunk boundary.
#[test]
fn reference_ctx_carries_previous_chunk_character() {
    let (base, ws) = temp_ws("ref_carry");
    characters::upsert(
        &ws,
        Character {
            id: "hikari".into(),
            jp_name: "ひかり".into(),
            translated_name: "ฮิคาริ".into(),
            romaji: None,
            gender: None,
            honorific: None,
            speech_style: Some("สรรพนามตัวเอง: ฉัน".into()),
            relationships: Vec::new(),
            aliases: Vec::new(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
            ..Default::default()
        },
    )
    .unwrap();

    // The current chunk never names ひかり; only the previous chunk did.
    let without = build_reference_ctx(&ws, "そして彼女は歩き出した。", None);
    assert!(
        !without.contains("ฮิคาริ"),
        "no carry → not injected:\n{without}"
    );

    let with = build_reference_ctx(
        &ws,
        "そして彼女は歩き出した。",
        Some("ひかりは振り返った。"),
    );
    assert!(
        with.contains("ฮิคาริ"),
        "previous-chunk character carried into scope:\n{with}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// The scoped bundle is the string-test bundle: a character the chunk only
/// implies (pronoun reference, no previous chunk) is not injected, and the
/// snapshot-backed bundle matches the live-file one byte for byte.
#[test]
fn scoped_ctx_matches_string_test() {
    let (base, ws) = temp_ws("scoped_string_test");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    characters::upsert(
        &ws,
        crate::model::Character {
            id: "hikari".into(),
            jp_name: "ひかり".into(),
            translated_name: "ฮิคาริ".into(),
            romaji: None,
            gender: Some("female".into()),
            honorific: None,
            speech_style: Some("สรรพนามตัวเอง: ฉัน".into()),
            relationships: Vec::new(),
            aliases: Vec::new(),
            also_called: Vec::new(),
            notes: None,
            first_seen_chapter: None,
            ..Default::default()
        },
    )
    .unwrap();

    let chunk = "彼女はそっと窓を開けた。";
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);
    let scoped = build_scoped_reference_ctx(&snap, chunk, None, TargetLanguage::Thai, None);
    assert!(
        !scoped.contains("ฮิคาริ"),
        "pronoun-only reference stays out of the string-test bundle:\n{scoped}"
    );
    assert_eq!(scoped, build_reference_ctx(&ws, chunk, None));

    let _ = std::fs::remove_dir_all(&base);
}

/// Volume style exemplars are injected as a few-shot block into every chunk's
/// reference context.
#[test]
fn reference_ctx_injects_style_examples() {
    use crate::model::StyleExample;
    let (base, ws) = temp_ws("ref_style");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    volume::add_style_examples(
        &ws,
        vec![StyleExample {
            jp: "彼は笑った。".into(),
            translated_text: "เขาหัวเราะออกมา".into(),
            note: Some("น้ำเสียงสบาย ๆ".into()),
        }],
    )
    .unwrap();

    let ctx = build_reference_ctx(&ws, "無関係なテキスト", None);
    assert!(
        ctx.contains("STYLE_EXAMPLES"),
        "exemplar section present:\n{ctx}"
    );
    assert!(
        ctx.contains("เขาหัวเราะออกมา"),
        "exemplar Thai injected:\n{ctx}"
    );
    // KV-Ordnung: the full STYLE.md lives in the system prompt, never in
    // the user-side reference context.
    for marker in ["<<STYLE>>", "<<STYLE:", "<<END_STYLE>>"] {
        assert!(!ctx.contains(marker), "no {marker} in user ctx:\n{ctx}");
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// KV-cache contract (AGENT.md §2.4): chunk-invariant reference blocks
/// (style exemplars, volume synopsis, project body) must form the longest
/// common prefix over differently-scoped chunks, with the per-chunk glossary
/// and character sections after them. Content is unchanged — only order.
#[test]
fn reference_ctx_static_blocks_form_common_prefix() {
    use crate::model::StyleExample;
    let (base, ws) = temp_ws("ref_prefix");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    for (jp, th) in [
        ("聖剣", "ดาบศักดิ์สิทธิ์"),
        ("王都", "ราชธานี"),
        ("魔導書", "คัมภีร์เวทมนตร์"),
        ("竜", "มังกร"),
        ("鍵", "กุญแจทองคำ"),
    ] {
        glossary::upsert(&ws, term(jp, th)).unwrap();
    }
    for (id, jp, th) in [
        ("subaru", "スバル", "สบารุผู้กล้าหาญ"),
        ("emilia", "エミリア", "เอมิเลียผู้น่ารัก"),
        ("rem", "レム", "เรมผู้ซื่อสัตย์"),
        ("ram", "ラム", "แรมผู้รอบคอบ"),
        ("beatrice", "ベアトリス", "เบียทริซผู้ฉลาด"),
    ] {
        characters::upsert(&ws, character(id, jp, th)).unwrap();
    }
    volume::add_style_examples(
        &ws,
        vec![
            StyleExample {
                jp: "彼は剣を抜き、朝日の中で静かに微笑んだ。風が彼の髪を揺らした。".into(),
                translated_text: "เขาชักดาบออกมาและยิ้มอย่างเงียบสงบท่ามกลางแสงยามเช้า ลมพัดผมของเขาปลิวไสว"
                    .into(),
                note: Some("น้ำเสียงสงบและมั่นคง".into()),
            },
            StyleExample {
                jp: "城下町は夕暮れに染まり、鐘の音が遠くまで響いて人々は家路を急いだ。".into(),
                translated_text: "เมืองใต้ปราสาทถูกย้อมด้วยแสงยามเย็น เสียงระฆังดังไกลผู้คนรีบกลับบ้าน".into(),
                note: None,
            },
        ],
    )
    .unwrap();
    let synopsis =
        "剣を巡る少年と少女の旅を描く物語。失われた王国の謎を解きながら、二人は成長していく。"
            .repeat(3);
    volume::set_synopsis(&ws, "あらすじ", &synopsis).unwrap();
    let project = format!("# Project\n{}", "A long-running story about a cursed sword, a fallen kingdom, and the knight who swore to restore it. ".repeat(5));
    std::fs::write(ws.project_md(), &project).unwrap();

    let chunks = [
        ("スバルは聖剣を抜いた。", "聖剣", "スバル"),
        ("エミリアは王都へ行った。", "王都", "エミリア"),
        ("レムは魔導書を読んだ。", "魔導書", "レム"),
        ("ラムは竜と戦った。", "竜", "ラム"),
        ("ベアトリスは鍵を開けた。", "鍵", "ベアトリス"),
    ];
    let ctxs: Vec<String> = chunks
        .iter()
        .map(|(text, _, _)| build_reference_ctx(&ws, text, None))
        .collect();
    let mut common_prefix = ctxs[0].len();
    for ctx in &ctxs[1..] {
        let n = ctxs[0]
            .as_bytes()
            .iter()
            .zip(ctx.as_bytes())
            .take_while(|(a, b)| a == b)
            .count();
        common_prefix = common_prefix.min(n);
    }
    eprintln!(
        "PREFIX_CACHE common_prefix_bytes={common_prefix} over {} chunks (lens {:?})",
        ctxs.len(),
        ctxs.iter().map(String::len).collect::<Vec<_>>()
    );
    for (ctx, (_, jp_term, jp_name)) in ctxs.iter().zip(&chunks) {
        let pos = |marker: &str| {
            ctx.find(marker)
                .unwrap_or_else(|| panic!("{marker} missing:\n{ctx}"))
        };
        assert!(
            pos("<<STYLE_EXAMPLES") < pos("<<VOLUME_SYNOPSIS")
                && pos("<<VOLUME_SYNOPSIS") < pos("<<PROJECT:")
                && pos("<<PROJECT:") < pos("<<GLOSSARY")
                && pos("<<GLOSSARY") < pos("<<CHARACTERS"),
            "static blocks must precede per-chunk blocks:\n{ctx}"
        );
        assert!(
            ctx.contains(jp_term) && ctx.contains(jp_name),
            "scoped entries present:\n{ctx}"
        );
        assert!(
            ctx.contains("เขาชักดาบออกมา"),
            "style exemplar present:\n{ctx}"
        );
    }
    assert!(
        common_prefix >= 1000,
        "chunk-invariant prefix must cover the static blocks, got {common_prefix} bytes"
    );
    assert!(
        ctxs[0].starts_with("<<STYLE_EXAMPLES"),
        "static first:\n{}",
        ctxs[0]
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn english_target_neutralizes_stale_thai_reference_values() {
    let mut locked = term("聖剣", "ดาบศักดิ์สิทธิ์");
    locked.romaji = Some("Seiken".to_string());
    locked.policy = Some(crate::model::TermPolicy::HardLocked);
    locked.forbidden_translations = vec!["ดาบเทพ".to_string()];
    let terms = target_glossary_terms(vec![locked], TargetLanguage::English);
    assert_eq!(terms[0].translated_term, "Seiken");
    assert_eq!(terms[0].policy, Some(crate::model::TermPolicy::Preferred));
    assert!(terms[0].forbidden_translations.is_empty());

    let mut character = character("amana", "天野", "อามาโนะ");
    character.romaji = Some("Amano".to_string());
    character.speech_style = Some("ใช้สรรพนาม ผม".to_string());
    let characters = target_characters(vec![character], TargetLanguage::English);
    assert_eq!(characters[0].translated_name, "Amano");
    assert!(characters[0].speech_style.is_none());

    let (base, ws) = temp_ws("english_style_override");
    std::fs::write(
        ws.style_md(),
        "# Style\n2. หลีกเลี่ยงการแปลตรงตัว เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ\n",
    )
    .unwrap();
    let style = target_style_context(&ws, TargetLanguage::English);
    assert!(style.contains("publication-ready English"));
    assert!(!style.contains("เรียบเรียงให้เป็นภาษาไทย"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn german_target_neutralizes_stale_thai_reference_values() {
    let mut locked = term("聖剣", "ดาบศักดิ์สิทธิ์");
    locked.romaji = Some("Seiken".to_string());
    locked.policy = Some(crate::model::TermPolicy::HardLocked);
    locked.forbidden_translations = vec!["ดาบเทพ".to_string()];
    let terms = target_glossary_terms(vec![locked], TargetLanguage::German);
    assert_eq!(terms[0].translated_term, "Seiken");
    assert_eq!(terms[0].policy, Some(crate::model::TermPolicy::Preferred));
    assert!(terms[0].forbidden_translations.is_empty());

    let mut character = character("amana", "天野", "อามาโนะ");
    character.romaji = Some("Amano".to_string());
    character.speech_style = Some("ใช้สรรพนาม ผม".to_string());
    let characters = target_characters(vec![character], TargetLanguage::German);
    assert_eq!(characters[0].translated_name, "Amano");
    assert!(characters[0].speech_style.is_none());
}

/// A client whose translator always succeeds but whose reviewer always errors
/// (a transient hard failure), to exercise the resilience path.
struct ReviewerErrorClient;

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for ReviewerErrorClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        // The reviewer hard-errors every time (e.g. transport / empty choices).
        if schema_name == Some("review_result") {
            return Err(crate::llm::client::LlmError::EmptyChoices);
        }
        let content = match schema_name {
            Some("translation_result") => serde_json::json!({
                "thought_process": {"scene_analysis": "(t)", "glossary_check": "(t)"},
                "translated_text": "ข้อความแปลภาษาไทย",
                "new_characters": [],
                "new_terms": [],
                "continuity_notes": []
            })
            .to_string(),
            _ => "(orchestrator: no tools)".to_string(),
        };
        Ok(crate::llm::ChatResponse {
            id: Some("reviewer-error-client".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
                cost: 0.0,
                cost_details: None,
                ..Default::default()
            }),
            service_tier: None,
        })
    }
}

/// Regression: a single-chunk chapter whose only chunk hits a transient hard
/// Reviewer error must NOT fail the whole chapter. The translation we already
/// produced is committed flagged `NeedsReview` so the chapter completes (and
/// the Thai is on disk) instead of showing ✗ Failed.
#[tokio::test]
async fn reviewer_hard_error_degrades_to_needs_review_not_failed() {
    let (base, ws) = temp_ws("reviewer_err");
    let raw = "# 第一章\n\nこれは短い章です。";
    translation::write_raw(&ws, 1, raw).unwrap();
    // Sanity: this raw really is a single chunk.
    let cfg = crate::model::AppConfig::default();
    assert_eq!(
        chunk_chapter(raw, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens).len(),
        1,
        "test fixture must produce exactly one chunk"
    );
    // The reviewer-error path only runs in the serial review loop.
    let cfg = crate::model::AppConfig {
        review_mode: crate::model::ReviewMode::Always,
        ..cfg
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(std::sync::Arc::new(ReviewerErrorClient)
            as std::sync::Arc<dyn crate::llm::client::LlmClient>),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg,
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    let mut saw_failed = false;
    let mut final_state = None;
    let mut finished = None;
    let mut retries = 0u32;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::ChapterFailed { .. } => saw_failed = true,
            AppEvent::ChapterStateChanged { state, .. } => final_state = Some(state),
            AppEvent::ChunkRetry { .. } => retries += 1,
            AppEvent::PipelineFinished {
                chapters_done,
                chapters_failed,
                chapters_need_review,
                ..
            } => finished = Some((chapters_done, chapters_failed, chapters_need_review)),
            _ => {}
        }
    }

    assert!(
        !saw_failed,
        "a transient reviewer error must not fail the chapter"
    );
    assert_eq!(
        final_state,
        Some(ChapterStatus::NeedsReview),
        "chapter should complete flagged NeedsReview"
    );
    assert_eq!(
        finished,
        Some((1, 0, 1)),
        "1 done (completed), 0 failed, 1 needs review"
    );
    assert!(
        retries >= 1,
        "the reviewer error should be retried before degrading (got {retries})"
    );

    // The translation we produced is on disk, flagged for manual review.
    let translated = translation::read_translated(&ws, 1).await;
    assert!(
        translated.contains("ข้อความแปลภาษาไทย"),
        "the produced translation must be committed, not discarded"
    );
    assert!(
        translated.contains(translation::REVIEW_NEEDED_MARKER),
        "the committed chunk must carry the review-needed marker"
    );

    let _ = std::fs::remove_dir_all(&base);
}

struct EnglishPipelineClient {
    saw_english_prompt: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for EnglishPipelineClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        if req
            .messages
            .first()
            .and_then(|m| m.content.as_deref())
            .is_some_and(|s| s.contains("Japanese-to-English"))
        {
            self.saw_english_prompt.store(true, Ordering::Relaxed);
        }
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        let content = match schema_name {
            Some("translation_result") => serde_json::json!({
                "thought_process": {"scene_analysis": "", "glossary_check": ""},
                "translated_text": "She laughed.",
                "pov": "third-person",
                "new_characters": [],
                "new_terms": [],
                "continuity_notes": []
            })
            .to_string(),
            Some("review_result") => {
                serde_json::json!({"status": "approve", "feedback": []}).to_string()
            }
            _ => "metadata complete".to_string(),
        };
        Ok(crate::llm::ChatResponse {
            id: Some("english-pipeline".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
                ..Default::default()
            }),
            service_tier: None,
        })
    }
}

#[tokio::test]
async fn english_pipeline_uses_english_prompts_and_commits_english() {
    let (base, ws) = temp_ws("english_pipeline");
    translation::write_raw(&ws, 1, "彼女は笑った。").unwrap();
    let saw_english_prompt = Arc::new(AtomicBool::new(false));
    let client = EnglishPipelineClient {
        saw_english_prompt: Arc::clone(&saw_english_prompt),
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(Arc::new(client) as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            prepass_extract: false,
            coherence_check: false,
            // The English-prompt signal fires on the serial reviewer call,
            // so this legacy-path test pins the Always review mode.
            review_mode: ReviewMode::Always,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::English,
        // Concrete Japanese (U5): an undetected Auto source now composes
        // through the generic `und` profile, so legacy JP projects are
        // modelled with their persisted concrete `ja` source.
        source_language: SourceLanguage::Japanese,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };

    run_pipeline(ctx, vec![1]).await.unwrap();

    assert!(saw_english_prompt.load(Ordering::Relaxed));
    let translated = translation::read_translated(&ws, 1).await;
    assert!(translated.contains("She laughed."));
    assert!(!translated.contains(translation::REVIEW_NEEDED_MARKER));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn synopsis_injected_into_context_and_round_trips() {
    let (base, ws) = temp_ws("syn");
    volume::set_synopsis(&ws, "原文のあらすじ", "เรื่องย่อสำหรับบริบท").unwrap();

    // Round-trips both fields on disk.
    let loaded = volume::load(&ws);
    assert_eq!(loaded.synopsis_raw, "原文のあらすじ");
    assert_eq!(loaded.translated_synopsis, "เรื่องย่อสำหรับบริบท");

    // The Thai synopsis is injected into every chunk's reference context.
    let ctx = build_reference_ctx(&ws, "無関係なテキスト", None);
    assert!(
        ctx.contains("VOLUME_SYNOPSIS") && ctx.contains("เรื่องย่อสำหรับบริบท"),
        "synopsis must be injected as context:\n{ctx}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn repetition_detector_flags_char_cycle() {
    let looped = "ก็ได้ครับ".repeat(20);
    assert!(
        looks_like_degenerate_repetition(&looped, 0),
        "a phrase repeated 20× must read as a loop"
    );
}

#[test]
fn repetition_detector_allows_faithful_source_echo() {
    // Literary beat: SOURCE_JP itself repeats a short apology many times.
    // The Thai echo must not be treated as a model loop.
    let source = "ごめん".repeat(17);
    let translated = "ขอโทษ ".repeat(17);
    let budget = source_repetition_budget(&source);
    assert!(
        budget >= 17,
        "source budget should count the JP literary run, got {budget}"
    );
    assert!(
        !looks_like_degenerate_repetition(&translated, budget),
        "faithful echo of SOURCE_JP repetition must not trip"
    );
    assert!(
        looks_like_degenerate_repetition(&translated, 0),
        "the same Thai without a source budget must still look like a loop"
    );
}

#[test]
fn repetition_detector_still_flags_runaway_beyond_source() {
    let source = "ごめん".repeat(8);
    let runaway = "ขอโทษ ".repeat(20);
    let budget = source_repetition_budget(&source);
    assert!(
        looks_like_degenerate_repetition(&runaway, budget),
        "a stream that far exceeds the source run must still trip"
    );
}

#[test]
fn watchdog_begin_chunk_budgets_source_repetition() {
    let wd = Watchdog::with_stall(Some(Duration::from_secs(30)));
    wd.begin_chunk(&"ごめん".repeat(17));
    for _ in 0..20 {
        wd.feed_stream("ขอโทษ ");
    }
    assert!(
        !wd.repetition_triggered(),
        "watchdog must honor the SOURCE_JP repetition budget"
    );

    wd.begin_chunk("これは短い文です。");
    for _ in 0..20 {
        wd.feed_stream("ก็ได้ครับ");
    }
    assert!(
        wd.repetition_triggered(),
        "ordinary source must still trip on a streamed loop"
    );
}

#[test]
fn repetition_detector_flags_repeated_lines() {
    let looped = "เขาเดินเข้ามาในห้อง\n".repeat(8);
    assert!(
        looks_like_degenerate_repetition(&looped, 0),
        "the same line repeated 8× must read as a loop"
    );
}

#[test]
fn repetition_detector_passes_normal_prose() {
    let prose = "เช้าวันนั้นแสงแดดสาดส่องเข้ามาทางหน้าต่าง เธอลุกขึ้นจากเตียงอย่างเชื่องช้า \
        แล้วเดินไปชงกาแฟสักแก้ว กลิ่นหอมอบอวลไปทั่วทั้งห้องครัวเล็ก ๆ ของเธอ \
        เสียงนกร้องดังมาจากต้นไม้ใหญ่หน้าบ้าน วันใหม่ได้เริ่มต้นขึ้นอีกครั้ง";
    assert!(
        !looks_like_degenerate_repetition(prose, 0),
        "ordinary varied prose must not read as a loop"
    );
}

#[test]
fn repetition_detector_allows_elongated_thai_shout() {
    let shout = format!("โว้ย{}\nเธอสูดหายใจแล้วพูดต่อ", "ย".repeat(80));
    assert!(
        !looks_like_degenerate_repetition(&shout, 0),
        "an elongated single Thai character followed by another line is not a loop"
    );
}

#[test]
fn repetition_detector_allows_streaming_elongated_tail() {
    let shout = format!("โว้ย{}", "ย".repeat(80));
    assert!(
        !looks_like_degenerate_repetition(&shout, 0),
        "a stretched single-character tail should not trip before the next line arrives"
    );
}

#[test]
fn repetition_detector_flags_mono_char_spam() {
    let spam = "ด".repeat(200);
    assert!(
        looks_like_degenerate_repetition(&spam, 0),
        "a mono-character stream past REP_MONO_MAX must read as a loop"
    );
    let with_prefix = format!("เอลด์ตะโกนว่า{}", "ด".repeat(200));
    assert!(
        looks_like_degenerate_repetition(&with_prefix, 0),
        "mono spam after a short prefix must still trip"
    );
}

#[test]
fn watchdog_feed_stream_trips_on_mono_char_spam() {
    let wd = Watchdog::with_stall(Some(Duration::from_secs(30)));
    wd.begin_chunk("これは短い文です。");
    // Stream in chunks smaller than REP_CHECK_EVERY so the throttle must
    // eventually scan — mirrors real token deltas of a stuck model.
    for _ in 0..8 {
        wd.feed_stream(&"ด".repeat(20));
    }
    assert!(
        wd.repetition_triggered(),
        "watchdog must abandon ดดดด… spam mid-stream instead of waiting for a stall"
    );
}

#[test]
fn repetition_detector_ignores_short_text() {
    assert!(
        !looks_like_degenerate_repetition("สั้น", 0),
        "too little text to judge must not trip"
    );
}

#[tokio::test]
async fn disabled_watchdog_never_trips() {
    // loop_stall_secs = 0 is the global off-switch: neither arm may fire.
    let cfg = crate::model::AppConfig {
        loop_stall_secs: 0,
        ..crate::model::AppConfig::default()
    };
    let wd = Watchdog::new(&cfg);
    for _ in 0..40 {
        wd.feed_stream("ก็ได้ครับ");
    }
    assert!(
        !wd.repetition.load(Ordering::Relaxed),
        "repetition arm must stay off when the watchdog is disabled"
    );
    let ctl = RunControl::new();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), wd.watch(&ctl))
            .await
            .is_err(),
        "a disabled watchdog must never trip"
    );
}

#[tokio::test]
async fn stall_watchdog_trips_plain_idle_work_at_configured_window() {
    let wd = Watchdog::with_stall(Some(Duration::from_millis(120)));
    let ctl = RunControl::new();

    let reason = tokio::time::timeout(Duration::from_millis(260), wd.watch(&ctl))
        .await
        .expect("plain idle work should trip");

    assert_eq!(reason, LoopReason::Stall);
}

#[tokio::test]
async fn stall_watchdog_graces_active_external_call_once() {
    let wd = Watchdog::with_stall(Some(Duration::from_millis(120)));
    let ctl = RunControl::new();
    let _wait = wd.external_wait();

    assert!(
        tokio::time::timeout(Duration::from_millis(170), wd.watch_active_call_stall(&ctl))
            .await
            .is_err(),
        "an active model call should not trip during the first quiet window"
    );

    let reason = tokio::time::timeout(Duration::from_millis(180), wd.watch_active_call_stall(&ctl))
        .await
        .expect("a still-silent model call should trip after the grace window");
    assert_eq!(reason, LoopReason::Stall);
}

#[tokio::test]
async fn chapter_watchdog_ignores_active_external_call() {
    let wd = Watchdog::with_stall(Some(Duration::from_millis(80)));
    let ctl = RunControl::new();
    let _wait = wd.external_wait();

    assert!(
        tokio::time::timeout(Duration::from_millis(260), wd.watch(&ctl))
            .await
            .is_err(),
        "chapter-level recovery must not race ahead of chunk-level call recovery"
    );
}

/// Stall-fix mock: every presync-path structured call (window scan,
/// union classification, scanner enrichment, structured pre-sync)
/// sleeps 150ms — individually short, in sum far beyond a 100ms
/// chapter stall window. Translator/reviewer calls answer instantly.
struct SlowPresyncMock {
    presync_calls: AtomicU32,
    translator_calls: AtomicU32,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for SlowPresyncMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                self.translator_calls.fetch_add(1, Ordering::SeqCst);
                let body = serde_json::json!({
                    "translated_text": "เขาเดินเข้าไปในป่าลึกอย่างเงียบเชียบ",
                    "thought_process": "stall-fix",
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(PoolMockClient::response(&body.to_string()))
            }
            Some("review_result") => Ok(PoolMockClient::response(
                "{\"status\":\"approve\",\"feedback\":[]}",
            )),
            Some(
                s @ ("window_scan" | "union_classification" | "scanner_delta" | "presync_delta"),
            ) => {
                self.presync_calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(150)).await;
                let content = match s {
                    "union_classification" => echo_classification_answers(req),
                    "scanner_delta" | "presync_delta" => {
                        r#"{"new_characters":[{"name":"アリステア","translated_name":"Aristea","aliases":[],"register":"unknown","kind":"character","gender":"female","romaji":"Aristea","honorific":"","speech_style":"","notes":"test note","confidence":0.9}],"new_terms":[]}"#.to_string()
                    }
                    _ => r#"{"new_characters":[],"new_terms":[]}"#.to_string(),
                };
                Ok(NoToolOrchestrator::response(&content))
            }
            _ => Ok(PoolMockClient::response("{}")),
        }
    }
}

/// Regression (stall-fix): a legitimate foreground presync whose calls
/// are individually short but sum beyond the chapter stall window must
/// not trip the chapter watchdog mid-presync. Pre-fix the presync ran
/// without the watchdog's external-wait guard, so the stall arm fired
/// deterministically and the chapter looped/aborted before translating.
#[tokio::test]
async fn slow_foreground_presync_does_not_trip_chapter_watchdog() {
    let (base, ws) = temp_ws("stall_fix_presync");
    volume::set_prepass_done(&ws, true).unwrap();
    translation::write_raw(
        &ws,
        1,
        "# 第一章\n\nアリステアが現れた。アリステアは静かに笑った。アリステアは森へ歩いた。",
    )
    .unwrap();
    let client = Arc::new(SlowPresyncMock {
        presync_calls: AtomicU32::new(0),
        translator_calls: AtomicU32::new(0),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            max_chapter_retranslates: 1,
            coherence_check: false,
            review_mode: ReviewMode::GuardFallback,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![(1, 1)]),
    };
    // 100ms stall window << the multi-call presync total (3+ x 150ms).
    let wd = Watchdog::with_stall(Some(Duration::from_millis(100)));
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&ctx.cfg);

    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;

    assert!(
        matches!(halt, Halt::Completed),
        "slow-but-legitimate presync must not halt the run"
    );
    assert_eq!(totals.failed, 0, "presync stall must not fail the chapter");
    assert_eq!(totals.done, 1, "chapter completes through presync + pool");
    assert!(
        client.presync_calls.load(Ordering::SeqCst) >= 2,
        "presync really ran multiple delayed calls ({}), exceeding the stall window in sum",
        client.presync_calls.load(Ordering::SeqCst)
    );
    assert!(
        client.translator_calls.load(Ordering::SeqCst) >= 1,
        "translation happened after the presync"
    );
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.jp_name == "アリステア"),
        "presync seeded the roster to completion (not abandoned mid-call)"
    );
    let mut saw_looping = false;
    let mut presync_started_at: Option<usize> = None;
    let mut presync_finished_at: Option<usize> = None;
    let mut translator_requested_at: Option<usize> = None;
    let mut idx = 0;
    while let Ok(ev) = rx.try_recv() {
        match &ev {
            AppEvent::ChapterLooping { .. } => saw_looping = true,
            AppEvent::PresyncStarted {
                chapter: Some(1), ..
            } => {
                presync_started_at.get_or_insert(idx);
            }
            AppEvent::PresyncFinished {
                chapter: Some(1), ..
            } => {
                presync_finished_at.get_or_insert(idx);
            }
            AppEvent::TranslatorRequested { .. } => {
                translator_requested_at.get_or_insert(idx);
            }
            _ => {}
        }
        idx += 1;
    }
    assert!(
        !saw_looping,
        "chapter watchdog must never trip during the guarded presync"
    );
    assert!(
        presync_started_at.is_some_and(|s| presync_finished_at.is_some_and(|f| s < f)),
        "foreground presync must emit a paired Started/Finished phase marker (started={presync_started_at:?}, finished={presync_finished_at:?})"
    );
    assert!(
        presync_finished_at.is_some_and(|f| translator_requested_at.is_some_and(|t| f < t)),
        "translation starts only after the presync phase closed"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A Translator whose every call hangs far longer than the watchdog's stall
/// window — used to exercise the active-call stall arm.
struct HangingClient;

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for HangingClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        // E3: structured presync-path calls (window extraction,
        // classification, enrichment, structured pre-sync) answer
        // instantly with an empty payload — the union window call now
        // precedes the chunk phase even for covered chapters. Only the
        // translator's `translation_result` calls hang.
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if matches!(schema_name, Some(name) if name != "translation_result") {
            return Ok(NoToolOrchestrator::response("{}"));
        }
        // Far longer than the test's stall window; the watchdog cancels it.
        tokio::time::sleep(Duration::from_secs(30)).await;
        Err(crate::llm::client::LlmError::EmptyChoices)
    }
}

#[tokio::test]
async fn watchdog_retries_stuck_chunk_before_chapter_retranslate() {
    let (base, ws) = temp_ws("watchdog_chunk_stall");
    // S5/E3: the chapter text carries one scanner candidate (アリス) that
    // is already indexed; the union's structured presync calls answer
    // instantly on this client (see HangingClient), so no presync call
    // hangs before the chunk stall machinery runs. This test targets
    // chunk-level stall recovery, not presync ordering.
    translation::write_raw(&ws, 1, "# 第一章\n\nこれは短い章です。アリスが来た。").unwrap();
    characters::upsert(&ws, character("alice", "アリス", "Alice")).unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            std::sync::Arc::new(HangingClient) as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig {
            max_attempts: 2,
            max_chapter_retranslates: 1,
            coherence_check: false,
            // The stuck-chunk retranslate is serial machinery: pin Always.
            review_mode: crate::model::ReviewMode::Always,
            ..crate::model::AppConfig::default()
        },
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![(1, 1)]),
    };
    // A sub-second stall so the stall arm fires without a real multi-second wait.
    let wd = Watchdog::with_stall(Some(Duration::from_millis(100)));
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&ctx.cfg);

    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;

    assert!(
        matches!(halt, Halt::Completed),
        "a stuck model call should resolve at chunk scope, not halt the run"
    );
    assert_eq!(
        totals.failed, 0,
        "chunk-level stalls must not fail the chapter"
    );
    assert_eq!(
        totals.need_review, 1,
        "the unresolved chunk should be committed for review"
    );
    assert!(
        !ctx.ctl.is_stopped(),
        "chunk-level stall recovery must not stop the run control"
    );

    let mut chunk_retries = 0u32;
    let mut saw_needs_review = false;
    let mut saw_chapter_loop = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::ChunkRetry {
                attempt,
                max,
                feedback,
                ..
            } if feedback.contains("made no progress") => {
                chunk_retries += 1;
                assert_eq!((attempt, max), (1, 2));
            }
            AppEvent::ChunkNeedsReview { reason, .. } if reason.contains("translator stalled") => {
                saw_needs_review = true;
            }
            AppEvent::ChapterLooping { .. } => saw_chapter_loop = true,
            _ => {}
        }
    }
    assert_eq!(chunk_retries, 1, "first stall should retry the chunk once");
    assert!(
        saw_needs_review,
        "final stalled chunk should be visible as NeedsReview"
    );
    assert!(
        !saw_chapter_loop,
        "active-call stalls must not retranslate the whole chapter first"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// GuardFallback partial repro (Q1 = R4 Stufe A): stops the run on the
/// first translator call, so the pool flush gate closes and the pass
/// returns `Partial`. Counts reviewer-schema calls separately — the
/// pool must never issue one, on any pass.
struct StopOnFirstTranslateClient {
    ctl: RunControl,
    translator_calls: AtomicU32,
    reviewer_calls: AtomicU32,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for StopOnFirstTranslateClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    self.ctl.stop();
                }
                let body = serde_json::json!({
                    "translated_text": "เขาเดินเข้าไปในป่าลึกอย่างเงียบเชียบ",
                    "thought_process": "stop-test",
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(PoolMockClient::response(&body.to_string()))
            }
            Some("review_result") => {
                self.reviewer_calls.fetch_add(1, Ordering::SeqCst);
                Ok(PoolMockClient::response(
                    "{\"status\":\"approve\",\"feedback\":[]}",
                ))
            }
            _ => Ok(PoolMockClient::response("metadata complete")),
        }
    }
}

#[tokio::test]
async fn guard_fallback_pool_partial_stop_never_enters_serial_reviewer() {
    // Q1 = R4 Stufe A: a Partial pool pass in GuardFallback mode must not
    // fall through to the serial reviewer loop. Stopping the run during
    // the first translator call closes the pool flush gate (Partial);
    // the chapter must end Stopped with zero reviewer calls and no
    // serial retranslation of the remainder.
    let (base, ws) = temp_ws("pool_partial_stop");
    let sentence = "彼は深い森の中を静かに歩いていった。";
    let para = sentence.repeat(12);
    translation::write_raw(&ws, 1, &format!("# 第一章\n\n{para}\n\n{para}\n\n{para}")).unwrap();
    let ctl = RunControl::new();
    let client = Arc::new(StopOnFirstTranslateClient {
        ctl: ctl.clone(),
        translator_calls: AtomicU32::new(0),
        reviewer_calls: AtomicU32::new(0),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        review_mode: ReviewMode::GuardFallback,
        parallel_workers: 1,
        worker_stagger_ms: 0,
        chunk_target_tokens: 60,
        chunk_hard_cap_tokens: 200,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl,
        queue: ChapterQueue::new(vec![(1, 1)]),
    };
    let wd = Watchdog::new(&cfg);
    let mut acc = Acc::default();
    let mut totals = Totals::default();
    let mut lookahead = LookaheadState::new(&cfg);
    let halt = run_volume_chapters(&ctx, None, &wd, &mut acc, &mut totals, &mut lookahead).await;
    assert!(
        matches!(halt, Halt::Stopped),
        "a stopped pool-partial chapter must halt the run as stopped"
    );
    assert_eq!(
        client.reviewer_calls.load(Ordering::SeqCst),
        0,
        "GuardFallback partial must never call the LLM reviewer"
    );
    assert_eq!(totals.done, 0, "the stopped chapter must not complete");
    let mut total_chunks = 0usize;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChapterChunked {
            total_chunks: t, ..
        } = ev
        {
            total_chunks = t;
        }
    }
    assert!(
        total_chunks >= 2,
        "fixture must chunk into >=2 chunks, got {total_chunks}"
    );
    let translator_calls = client.translator_calls.load(Ordering::SeqCst);
    assert!(
        translator_calls >= 1 && translator_calls as usize <= total_chunks,
        "at most one pool pass over the chunks, no serial retranslate: {translator_calls} calls for {total_chunks} chunks"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn attempt_state_after_translator_fail_covers_all_verdicts() {
    use super::attempt::{AttemptState, TranslatorFail, state_after_translator_fail};
    assert_eq!(
        state_after_translator_fail(&TranslatorFail::RateLimited),
        AttemptState::Aborted
    );
    // Pool semantics: an infra hold aborts (the serial worker unwraps it
    // after its hold and never reaches this mapping with a hold).
    assert_eq!(
        state_after_translator_fail(&TranslatorFail::InfraHold {
            then: Box::new(TranslatorFail::SalvageNeedsReview)
        }),
        AttemptState::Aborted
    );
    assert_eq!(
        state_after_translator_fail(&TranslatorFail::Retry {
            feedback: "fb".to_string(),
            cause: "partial_retry",
            store_feedback: true,
        }),
        AttemptState::Retry {
            feedback: "fb".to_string(),
            cause: "partial_retry",
            store_feedback: true,
        }
    );
    assert_eq!(
        state_after_translator_fail(&TranslatorFail::SalvageNeedsReview),
        AttemptState::NeedsReview { salvaged: true }
    );
    assert_eq!(
        state_after_translator_fail(&TranslatorFail::EmptyNeedsReview),
        AttemptState::NeedsReview { salvaged: false }
    );
}

#[test]
fn attempt_state_after_assessment_covers_guard_verdicts() {
    use super::attempt::{AttemptState, state_after_assessment};
    assert_eq!(state_after_assessment(true, true), AttemptState::Draft);
    assert_eq!(state_after_assessment(true, false), AttemptState::Draft);
    assert!(matches!(
        state_after_assessment(false, true),
        AttemptState::Retry { .. }
    ));
    assert_eq!(
        state_after_assessment(false, false),
        AttemptState::NeedsReview { salvaged: true }
    );
}

#[tokio::test]
async fn project_pipeline_runs_every_volume() {
    let base = std::env::temp_dir().join(format!("shoya_proj_run_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    // Two volumes, one prose chapter each.
    let ws1 = Workspace::new(base.clone(), 1);
    let ws2 = Workspace::new(base.clone(), 2);
    translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
    translation::write_raw(&ws2, 1, "# 第一章\n\n別の短い章です。").unwrap();

    let client = std::sync::Arc::new(CountingClient::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws1.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    let plan = vec![
        VolumePlan {
            vol: 1,
            label: Some("一巻".to_string()),
            chapters: vec![1],
        },
        VolumePlan {
            vol: 2,
            label: None,
            chapters: vec![1],
        },
    ];

    run_project_pipeline(ctx, plan).await.expect("project run");

    let mut vols_started = Vec::new();
    let mut finished = None;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::VolumeStarted { vol, .. } => vols_started.push(vol),
            AppEvent::PipelineFinished {
                chapters_done,
                stopped,
                ..
            } => finished = Some((chapters_done, stopped)),
            _ => {}
        }
    }
    assert_eq!(
        vols_started,
        vec![1, 2],
        "each volume must announce its start"
    );
    assert_eq!(
        finished,
        Some((2, false)),
        "both volumes' chapters complete under one PipelineFinished"
    );
    // Both volumes were actually written.
    assert!(
        translation::read_translated(&ws1, 1)
            .await
            .contains("ข้อความแปลต่อ")
    );
    assert!(
        translation::read_translated(&ws2, 1)
            .await
            .contains("ข้อความแปลต่อ")
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn live_enqueue_is_drained_in_the_same_run() {
    let base = std::env::temp_dir().join(format!("shoya_liveadd_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let ws = Workspace::new(base.clone(), 1);
    // Anti-frag rule: a fixture must exceed both 2200 tokens and 6
    // paragraphs to span multiple chunks. Distinct paragraphs keep the
    // repetition guard quiet.
    let paras_a: Vec<String> = (1..=8)
        .map(|i| format!("第{i}段落。{}", "短い章の本文がここに続きます。".repeat(20)))
        .collect();
    let raw_ch1 = format!(
        "# 第一章\n\n## 第一節\n\n{}\n\n## 第二節\n\n{}",
        paras_a[..4].join("\n\n"),
        paras_a[4..].join("\n\n")
    );
    let paras_b: Vec<String> = (1..=8)
        .map(|i| {
            format!(
                "第{i}段落。{}",
                "別の短い章の本文がここに続きます。".repeat(20)
            )
        })
        .collect();
    let raw_ch2 = format!(
        "# 第二章\n\n## 続編\n\n{}\n\n## 結末\n\n{}",
        paras_b[..4].join("\n\n"),
        paras_b[4..].join("\n\n")
    );
    translation::write_raw(&ws, 1, &raw_ch1).unwrap();
    translation::write_raw(&ws, 2, &raw_ch2).unwrap();

    let cfg = crate::model::AppConfig {
        chunk_target_tokens: 6,
        chunk_hard_cap_tokens: 12,
        ..crate::model::AppConfig::default()
    };
    let chunks_ch1 = chunk_chapter(&raw_ch1, cfg.chunk_target_tokens, cfg.chunk_hard_cap_tokens);
    assert!(
        chunks_ch1.len() >= 2,
        "fixture must span multiple chunks to exercise streaming ordered commit: {chunks_ch1:?}"
    );

    let client = std::sync::Arc::new(CountingClient::default());
    let queue = ChapterQueue::new(vec![]);
    assert!(queue.push_back(1, 2));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: crate::model::ModelSet::default(),
        cfg,
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: queue.clone(),
    };

    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    let mut completed = Vec::new();
    let mut finished = 0u32;
    let mut done_count = None;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::ChapterCompleted { chapter } => completed.push(chapter),
            AppEvent::PipelineFinished { chapters_done, .. } => {
                finished += 1;
                done_count = Some(chapters_done);
            }
            _ => {}
        }
    }
    completed.sort_unstable();
    assert_eq!(completed, vec![1, 2], "the live-added chapter must run too");
    assert_eq!(
        finished, 1,
        "exactly one PipelineFinished for the whole run"
    );
    assert_eq!(done_count, Some(2));
    assert!(
        queue.snapshot().1.is_empty(),
        "the queue drains fully by the end of the run"
    );

    for ch in [1, 2] {
        let translated = translation::read_translated(&ws, ch).await;
        assert!(
            translated.contains("## หัวข้อจำลอง"),
            "ch {ch} must preserve Markdown headings: {translated}"
        );
        assert!(
            !translated.contains(translation::REVIEW_NEEDED_MARKER),
            "ch {ch} must pass audit/guard without false-positive NeedsReview: {translated}"
        );
        let p0 = translated
            .find("<!-- honya:chunk 0 -->")
            .expect("chunk 0 marker");
        let p1 = translated
            .find("<!-- honya:chunk 1 -->")
            .expect("chunk 1 marker");
        assert!(p0 < p1, "ch {ch} chunks must commit in streaming order");
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn cross_volume_enqueue_runs_in_its_own_volume() {
    let base = std::env::temp_dir().join(format!("shoya_xvol_add_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let ws1 = Workspace::new(base.clone(), 1);
    let ws2 = Workspace::new(base.clone(), 2);
    translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
    translation::write_raw(&ws2, 1, "# 第一章\n\n別の短い章です。").unwrap();
    translation::write_raw(&ws2, 2, "# 第二章\n\nさらに別の章です。").unwrap();

    let client = std::sync::Arc::new(CountingClient::default());
    let queue = ChapterQueue::new(vec![]);
    assert!(queue.push_back(2, 2));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws1.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: queue.clone(),
    };
    let plan = vec![
        VolumePlan {
            vol: 1,
            label: None,
            chapters: vec![1],
        },
        VolumePlan {
            vol: 2,
            label: None,
            chapters: vec![1],
        },
    ];

    run_project_pipeline(ctx, plan).await.expect("project run");

    let mut finished = None;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::PipelineFinished { chapters_done, .. } = ev {
            finished = Some(chapters_done);
        }
    }
    assert_eq!(
        finished,
        Some(3),
        "Vol.1 ch1 + Vol.2 ch1 + the live-added Vol.2 ch2 all complete in one run"
    );
    assert!(
        translation::read_translated(&ws2, 2)
            .await
            .contains("ข้อความแปลต่อ"),
        "the cross-volume add was translated under its own volume"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn enqueue_to_a_volume_absent_from_the_plan_is_swept() {
    let base = std::env::temp_dir().join(format!("shoya_sweep_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let ws1 = Workspace::new(base.clone(), 1);
    let ws3 = Workspace::new(base.clone(), 3);
    translation::write_raw(&ws1, 1, "# 第一章\n\n短い章です。").unwrap();
    translation::write_raw(&ws3, 1, "# 第一章\n\n三巻の章です。").unwrap();

    let client = std::sync::Arc::new(CountingClient::default());
    let queue = ChapterQueue::new(vec![]);
    assert!(queue.push_back(3, 1));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws1.clone(),
        models: crate::model::ModelSet::default(),
        cfg: crate::model::AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: crate::model::EventTx(tx),
        ctl: RunControl::new(),
        queue: queue.clone(),
    };
    let plan = vec![VolumePlan {
        vol: 1,
        label: None,
        chapters: vec![1],
    }];

    run_project_pipeline(ctx, plan).await.expect("project run");

    let mut vols_started = Vec::new();
    let mut finished = None;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::VolumeStarted { vol, .. } => vols_started.push(vol),
            AppEvent::PipelineFinished { chapters_done, .. } => finished = Some(chapters_done),
            _ => {}
        }
    }
    assert_eq!(
        finished,
        Some(2),
        "both Vol.1 ch1 and the swept Vol.3 ch1 ran"
    );
    assert_eq!(
        vols_started,
        vec![1, 3],
        "the sweep announces Vol.3 after the plan's Vol.1"
    );
    assert!(
        translation::read_translated(&ws3, 1)
            .await
            .contains("ข้อความแปลต่อ"),
        "the orphan was translated under Vol.3's workspace, not lost"
    );
    assert!(
        queue.snapshot().1.is_empty(),
        "nothing is left stranded in the queue"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn parallel_guard_passes_clean_and_catches_blocks() {
    let base = std::env::temp_dir().join("shoya_guard_test");
    let _ = std::fs::remove_dir_all(&base);
    let ws = Workspace::new(base.clone(), 1);
    let thai = "เขายิ้มอย่างเงียบๆ";
    let src = "彼は静かに微笑んだ。";
    assert!(
        guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::Thai, src),
            &[],
            TargetLanguage::Thai,
            src,
            thai
        )
        .errors
        .is_empty()
    );
    let leftover = format!("{thai} <<SOURCE_JP>>");
    assert!(
        !guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::Thai, src),
            &[],
            TargetLanguage::Thai,
            src,
            &leftover
        )
        .errors
        .is_empty()
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// The stem guard fails a translation that drops a glossary stem but passes
/// an inflected form of the same stem.
#[test]
fn parallel_guard_reports_missing_glossary_stem() {
    let (base, ws) = temp_ws("stem_guard");
    let mut locked = term("夜鷹", "Nachtschwinge");
    locked.protected = Some(true);
    glossary::upsert(&ws, locked).unwrap();
    let src = "夜鷹が空を舞った。";
    let dropped = guard_parallel_translation(
        &guard_terms_for(&ws, TargetLanguage::German, src),
        &[],
        TargetLanguage::German,
        src,
        "Ein Vogel tanzte am Himmel.",
    )
    .errors;
    assert!(
        dropped.iter().any(|e| e.contains("Nachtschwinge")),
        "a dropped stem must fail with the term list: {dropped:?}"
    );
    let inflected = guard_parallel_translation(
        &guard_terms_for(&ws, TargetLanguage::German, src),
        &[],
        TargetLanguage::German,
        src,
        "Die Nachtschwingen tanzten am Himmel.",
    )
    .errors;
    assert!(
        !inflected.iter().any(|e| e.contains("Nachtschwinge")),
        "an inflected stem must pass: {inflected:?}"
    );
    // ß/ss spelling swaps satisfy the stem as well.
    let mut road = term("街道", "Straße");
    road.protected = Some(true);
    glossary::upsert(&ws, road).unwrap();
    let src_road = "街道を歩いた。";
    let swapped = guard_parallel_translation(
        &guard_terms_for(&ws, TargetLanguage::German, src_road),
        &[],
        TargetLanguage::German,
        src_road,
        "Er ging die Strasse entlang.",
    )
    .errors;
    assert!(
        !swapped.iter().any(|e| e.contains("Straße")),
        "a ß/ss swap must pass: {swapped:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Minimal translator mock for the pool: canned Thai text for
/// `translation_result`, plain prose otherwise.
struct PoolMockClient {
    translator_calls: AtomicU32,
    first: String,
    second: String,
}

impl PoolMockClient {
    fn response(text: &str) -> crate::llm::ChatResponse {
        crate::llm::ChatResponse {
            id: Some("pool-mock".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(text.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage::default()),
            service_tier: None,
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for PoolMockClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                let pick = if n == 0 { &self.first } else { &self.second };
                let body = serde_json::json!({
                    "translated_text": pick,
                    "thought_process": "pool",
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(Self::response(&body.to_string()))
            }
            _ => Ok(Self::response("metadata complete")),
        }
    }
}

#[tokio::test]
async fn parallel_pool_commits_two_chunks_in_order() {
    let (base, ws) = temp_ws("pool_order");
    let first = "เขายิ้มอย่างเงียบๆ".to_string();
    let second = "เธอพยักหน้าเบาๆ".to_string();
    let client = Arc::new(PoolMockClient {
        translator_calls: AtomicU32::new(0),
        first: first.clone(),
        second: second.clone(),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        review_mode: ReviewMode::GuardFallback,
        parallel_workers: 2,
        worker_stagger_ms: 0,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks = vec![
        Chunk {
            index: 0,
            text: "彼は静かに微笑んだ。".to_string(),
            est_tokens: 8,
            start: Default::default(),
        },
        Chunk {
            index: 1,
            text: "彼女は小さくうなずいた。".to_string(),
            est_tokens: 8,
            start: Default::default(),
        },
    ];
    let mut acc = Acc::default();
    let wd = Watchdog::new(&cfg);
    let empty: BTreeSet<u32> = BTreeSet::new();
    let done = process_chapter_parallel(
        &ctx,
        1,
        &chunks,
        &mut acc,
        &wd,
        "",
        &empty,
        2,
        std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        done,
        super::commit::PoolOutcome::Drained,
        "pool commits all pending chunks"
    );
    let text = translation::read_translated(&ws, 1).await;
    let pos_first = text.find(&first).expect("first chunk text committed");
    let pos_second = text.find(&second).expect("second chunk text committed");
    assert!(pos_first < pos_second, "commit order follows chunk index");
    assert_eq!(client.translator_calls.load(Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&base);
    let _ = rx.try_recv();
}

/// B6 repro mock: one chunk's translator is rate-limited (worker abort),
/// the sibling chunks answer slowly but cleanly.
struct AbortSiblingMock {
    sources: Vec<String>,
    abort_idx: usize,
    delays_ms: Vec<u64>,
}

impl AbortSiblingMock {
    fn response(text: &str) -> crate::llm::ChatResponse {
        PoolMockClient::response(text)
    }
    fn source_idx(&self, req: &crate::llm::ChatRequest) -> Option<usize> {
        let body = req
            .messages
            .iter()
            .filter_map(|m| m.content.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        let raw = body
            .split("<<SOURCE_JP>>\n")
            .nth(1)
            .and_then(|tail| tail.split("\n<<END_SOURCE_JP>>").next())
            .unwrap_or("")
            .trim();
        self.sources.iter().position(|s| s == raw)
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for AbortSiblingMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema != Some("translation_result") {
            return Ok(Self::response("metadata complete"));
        }
        let idx = self.source_idx(req).unwrap_or(usize::MAX);
        if idx == self.abort_idx {
            return Err(crate::llm::client::LlmError::RateLimited {
                retry_after: 0,
                message: "mock limit".to_string(),
                limit_source: None,
                reset_after_secs: None,
            });
        }
        let delay = self.delays_ms.get(idx).copied().unwrap_or(0);
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        let payload = serde_json::json!({
            "translated_text": format!("Deutsche Uebersetzung Nummer {idx} mit sauberem Satzbau."),
            "thought_process": "abort-sibling",
            "pov": "",
            "new_characters": [],
            "new_terms": [],
            "continuity_notes": []
        });
        Ok(Self::response(&payload.to_string()))
    }

    async fn chat_stream(
        &self,
        req: &crate::llm::ChatRequest,
        _on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        self.chat(req).await
    }
}

#[tokio::test]
async fn b6_worker_abort_preserves_finished_siblings() {
    // Chunk 1's worker aborts (rate limit) while chunks 0 and 2 finish
    // cleanly after it. The abort must become a controlled chapter abort:
    // finished siblings stay committed in order, the aborted chunk lands
    // as a visible needs-review shell — never a discarded done buffer.
    let (base, ws) = temp_ws("b6_abort_siblings");
    let sources: Vec<String> = (0..3)
        .map(|i| format!("Clean source chunk {i} for ordering."))
        .collect();
    let client = Arc::new(AbortSiblingMock {
        sources: sources.clone(),
        abort_idx: 1,
        delays_ms: vec![80, 0, 80],
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        review_mode: ReviewMode::GuardFallback,
        parallel_workers: 2,
        worker_stagger_ms: 0,
        prepass_extract: false,
        coherence_check: false,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks: Vec<Chunk> = sources
        .iter()
        .enumerate()
        .map(|(index, text)| Chunk {
            index,
            text: text.clone(),
            est_tokens: 8,
            start: Default::default(),
        })
        .collect();
    let mut acc = Acc::default();
    let wd = Watchdog::new(&cfg);
    let res = process_chapter_parallel(
        &ctx,
        1,
        &chunks,
        &mut acc,
        &wd,
        "",
        &BTreeSet::new(),
        chunks.len(),
        std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
        None,
    )
    .await;
    assert!(
        matches!(&res, Ok(super::commit::PoolOutcome::Aborted { reason }) if reason.contains("rate-limited")),
        "worker abort must surface as controlled chapter abort: {res:?}"
    );
    let text = translation::read_translated(&ws, 1).await;
    let pos0 = text
        .find("Deutsche Uebersetzung Nummer 0")
        .unwrap_or_else(|| panic!("finished sibling 0 discarded:\n{text}"));
    let pos2 = text
        .find("Deutsche Uebersetzung Nummer 2")
        .unwrap_or_else(|| panic!("finished sibling 2 discarded:\n{text}"));
    assert!(pos0 < pos2, "siblings committed in index order:\n{text}");
    assert!(
        text.contains(translation::REVIEW_NEEDED_MARKER),
        "aborted chunk must land as a visible needs-review shell:\n{text}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Slow translator mock for watchdog-Starvation repros: every translation
/// call sleeps `delay_ms` before answering, so a pool chapter runs far
/// longer than a sub-second chapter stall window while actively streaming.
struct SlowPoolMockClient {
    translator_calls: AtomicU32,
    delay_ms: u64,
    first: String,
    second: String,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for SlowPoolMockClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                let pick = if n == 0 { &self.first } else { &self.second };
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                let body = serde_json::json!({
                    "translated_text": pick,
                    "thought_process": "slow-pool",
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(PoolMockClient::response(&body.to_string()))
            }
            _ => Ok(PoolMockClient::response("metadata complete")),
        }
    }
}

#[tokio::test]
async fn pool_activity_does_not_trip_chapter_watchdog() {
    let (base, ws) = temp_ws("pool_chapter_wd");
    let client = Arc::new(SlowPoolMockClient {
        translator_calls: AtomicU32::new(0),
        delay_ms: 250,
        first: "เขายิ้มอย่างเงียบๆ".to_string(),
        second: "เธอพยักหน้าเบาๆ".to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        max_attempts: 1,
        review_mode: ReviewMode::GuardFallback,
        parallel_workers: 1,
        worker_stagger_ms: 0,
        prepass_extract: false,
        coherence_check: false,
        loop_stall_secs: 1,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::Thai,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunks = vec![
        Chunk {
            index: 0,
            text: "彼は静かに微笑んだ。".to_string(),
            est_tokens: 8,
            start: Default::default(),
        },
        Chunk {
            index: 1,
            text: "彼女は小さくうなずいた。".to_string(),
            est_tokens: 8,
            start: Default::default(),
        },
    ];
    let mut acc = Acc::default();
    // Chapter stall window far below the pool's total runtime (~500ms):
    // only pool-progress wiring (not luck) can keep this from tripping.
    let wd = Watchdog::with_stall(Some(Duration::from_millis(120)));
    let empty: BTreeSet<u32> = BTreeSet::new();
    let pool = process_chapter_parallel(
        &ctx,
        1,
        &chunks,
        &mut acc,
        &wd,
        "",
        &empty,
        2,
        std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
        None,
    );
    tokio::pin!(pool);
    let watch = wd.watch(&ctx.ctl);
    tokio::pin!(watch);
    let done = tokio::select! {
        biased;
        reason = &mut watch => {
            panic!("chapter watchdog tripped while the pool was actively translating: {reason:?}")
        }
        res = &mut pool => res.expect("pool run"),
    };
    assert_eq!(
        done,
        super::commit::PoolOutcome::Drained,
        "slow pool drains both chunks"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Style section labels follow the target language: German runs get a
/// German label, English keeps its own, Thai stays for legacy volumes.
#[test]
fn reference_ctx_style_label_follows_target_language() {
    use crate::model::StyleExample;
    let (base, ws) = temp_ws("ref_style_label");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    volume::add_style_examples(
        &ws,
        vec![StyleExample {
            jp: "彼は笑った。".into(),
            translated_text: "Er lachte.".into(),
            note: None,
        }],
    )
    .unwrap();

    let de =
        build_reference_ctx_for_language(&ws, "無関係なテキスト", None, TargetLanguage::German);
    assert!(de.contains("STYLE_EXAMPLES"), "section present:\n{de}");
    assert!(
        de.contains("Japanisch→Deutsch"),
        "German label for German runs:\n{de}"
    );
    assert!(
        !contains_thai_script(&de),
        "no Thai residue in the German section:\n{de}"
    );

    let en =
        build_reference_ctx_for_language(&ws, "無関係なテキスト", None, TargetLanguage::English);
    assert!(
        en.contains("Japanese→English examples"),
        "English label kept for English runs:\n{en}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// The exact paragraph-count check fires before any fuzzy bound: a
/// dropped paragraph is an omission, never a ratio judgement call.
#[test]
fn parallel_guard_catches_dropped_paragraph() {
    let (_base, ws) = temp_ws("guard_paras");
    let source = "夜鷹が暗い夜空を高く舞っていた。\n\n彼女は丘の上で立ち止まっていた。\n\n遠くで鐘の音が響いていた。";
    let full = "Die Nachtschwinge tanzte hoch am dunklen Himmel.\n\nSie blieb auf dem Hügel stehen.\n\nFern läutete eine Glocke.";
    let dropped =
        "Die Nachtschwinge tanzte hoch am dunklen Himmel.\n\nSie blieb auf dem Hügel stehen.";
    assert!(
        !guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::German, source),
            &[],
            TargetLanguage::German,
            source,
            full
        )
        .errors
        .iter()
        .any(|e| e.contains("paragraph count")),
        "matching paragraphs pass the exact check"
    );
    assert!(
        guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::German, source),
            &[],
            TargetLanguage::German,
            source,
            dropped
        )
        .errors
        .iter()
        .any(|e| e.contains("paragraph count")),
        "a dropped paragraph must fail, not fuzzy-match through"
    );
}

/// Source-free stem check for the direct guard tests below (no
/// ContextDependent branch is triggered without a source).
fn missing_glossary_stems(translated: &str, terms: &[GlossaryTerm]) -> Vec<String> {
    missing_glossary_stems_for_source("", translated, terms)
}

#[test]
fn compound_stems_accept_german_compounds_but_not_false_friends() {
    // Direct stem-guard checks (default policy is Preferred, so stems bind).
    let falcon = term("nightfalcon", "Nachtfalke");
    // Valid compounds of the FULL stem pass — including a hyphenated form
    // whose head word only survives as a fragment token.
    assert!(
        missing_glossary_stems(
            "das Nachtfalkenmitglied erschien",
            std::slice::from_ref(&falcon),
        )
        .is_empty(),
        "compound member keeps the stem"
    );
    assert!(
        missing_glossary_stems(
            "der Nachtfalken-Hauptmann grüßte",
            std::slice::from_ref(&falcon),
        )
        .is_empty(),
        "hyphenated compound keeps the stem"
    );
    // A bare head word or a mere prefix word still fails.
    assert!(
        !missing_glossary_stems("der Falke kreiste", std::slice::from_ref(&falcon)).is_empty(),
        "bare head word misses the stem"
    );
    assert!(
        !missing_glossary_stems("der Nachtfalter flog vorbei", std::slice::from_ref(&falcon),)
            .is_empty(),
        "prefix lookalike misses the stem"
    );
    assert!(
        !missing_glossary_stems("nichts davon hier", &[falcon]).is_empty(),
        "absent term still misses"
    );

    // Fugen-s compounds of an e-stem pass ("hilfsbereit", "Hilfs-Bereitschaft"
    // for "Hilfe") while a lookalike without the stem fails.
    let help = term("help", "Hilfe");
    assert!(
        missing_glossary_stems("er war hilfsbereit", std::slice::from_ref(&help)).is_empty(),
        "Fugen-s compound keeps the stem"
    );
    assert!(
        missing_glossary_stems("die Hilfs-Bereitschaft war groß", &[help],).is_empty(),
        "hyphenated Fugen-s fragment keeps the stem"
    );
    let situation = term("situation", "Lage");
    assert!(
        !missing_glossary_stems("die Lagune war still", &[situation]).is_empty(),
        "Lagune is not Lage: e-drop needs Fugen-s"
    );
}

#[test]
fn missing_stems_skip_substring_only_source_terms() {
    // W8: the stem guard re-checks the source with the token gate. A term
    // occurring only inside a foreign word demands no stem; the same term
    // as a whole (or inflected) token with an absent rendering still misses.
    // The empty-source contract (caller-scoped terms) is unchanged.
    let art = term("art", "Kunst");
    let absent = "Er stimmte teils zu.";
    let terms = std::slice::from_ref(&art);
    assert!(
        missing_glossary_stems_for_source("He partly agreed.", absent, terms).is_empty(),
        "substring-only source term must not demand a stem"
    );
    assert_eq!(
        missing_glossary_stems_for_source("The art of war.", absent, terms).len(),
        1,
        "token source term with absent rendering must miss"
    );
    assert_eq!(
        missing_glossary_stems_for_source("The arts of war.", absent, terms).len(),
        1,
        "inflected token source term must still miss"
    );
    assert!(
        missing_glossary_stems_for_source("The art of war.", "Die Kunst zählt.", terms).is_empty(),
        "present rendering satisfies the stem"
    );
    assert_eq!(
        missing_glossary_stems_for_source("", absent, &[art]).len(),
        1,
        "empty source keeps the source-free contract"
    );
}

#[test]
fn german_stem_guard_accepts_umlaut_plural_and_singular() {
    // (a) in the hard stem guard: umlaut plurals/singulars and multi-word
    // inflection satisfy the stem (today: substring only, "Häuser" misses
    // a "Haus" stem), while lookalikes still miss.
    let house = term("家", "Haus");
    assert!(
        missing_glossary_stems("Die Häuser standen am Hang.", std::slice::from_ref(&house))
            .is_empty(),
        "umlaut plural satisfies singular stem"
    );
    let houses = term("家々", "Häuser");
    assert!(
        missing_glossary_stems("Das Haus am Hang war leer.", std::slice::from_ref(&houses))
            .is_empty(),
        "singular satisfies umlaut-plural stem"
    );
    let sword = term("聖剣", "Heiliges Schwert");
    assert!(
        missing_glossary_stems(
            "Mit dem Heiligen Schwertes Glanz.",
            std::slice::from_ref(&sword)
        )
        .is_empty(),
        "inflected multi-word rendering satisfies stem"
    );
    assert!(
        !missing_glossary_stems("Die Hütte stand am Hang.", std::slice::from_ref(&house))
            .is_empty(),
        "unrelated word still misses"
    );
}

#[tokio::test]
async fn assess_draft_german_stem_miss_blocks_like_parallel_guard() {
    // (b) Serial/parallel parity: a DE Preferred stem miss is a hard error
    // in the parallel guard today; the serial path must block identically
    // instead of only advising, while an umlaut-inflected rendering passes.
    let (dir, ws) = temp_ws("assess_de_stem");
    let mut preferred = term("家", "Haus");
    preferred.policy = Some(crate::model::TermPolicy::Preferred);
    glossary::upsert(&ws, preferred).unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::default(),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig::default(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let snap = chapter_snapshot(&ws, TargetLanguage::German);
    let source = chunk_of("家を見た。");

    let miss = assess_draft(
        &ctx,
        &snap,
        &source,
        "Die Hütte stand am Hang.",
        &[],
        &[],
        None,
    );
    assert!(
        miss.blocking
            .iter()
            .any(|f| f.contains("missing glossary stem")),
        "DE Preferred stem miss must block serially (parallel parity): {:?}",
        miss.blocking
    );

    let ok = assess_draft(
        &ctx,
        &snap,
        &source,
        "Die Häuser standen am Hang.",
        &[],
        &[],
        None,
    );
    assert!(
        !ok.blocking
            .iter()
            .any(|f| f.contains("missing glossary stem") || f.contains("hard-locked glossary")),
        "umlaut plural must pass the serial DE stem guard: {:?}",
        ok.blocking
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guard_enforces_compound_stems_for_german_only() {
    let (dir, ws) = temp_ws("guard_compound");
    // The guard only checks terms the chunk actually uses, so the JP side
    // must appear in the source text.
    let mut locked = term("ナイトファルコン", "Nachtfalke");
    locked.policy = Some(crate::model::TermPolicy::HardLocked);
    glossary::upsert(&ws, locked).unwrap();
    let source = "ナイトファルコンが現れた。";
    // A Locked compound rendering passes the German stem guard ...
    assert!(
        guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::German, source),
            &[],
            TargetLanguage::German,
            source,
            "das Nachtfalkenmitglied erschien"
        )
        .errors
        .iter()
        .all(|e| !e.contains("missing glossary stem")),
        "Locked compound must satisfy the stem guard"
    );
    // ... a true miss still fails ...
    assert!(
        guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::German, source),
            &[],
            TargetLanguage::German,
            source,
            "der Falke erschien"
        )
        .errors
        .iter()
        .any(|e| e.contains("missing glossary stem")),
        "Locked true miss must still fail"
    );
    // ... and a non-German target never runs the stem guard at all.
    assert!(
        guard_parallel_translation(
            &guard_terms_for(&ws, TargetLanguage::Thai, source),
            &[],
            TargetLanguage::Thai,
            source,
            "เหยี่ยวปรากฏตัว"
        )
        .errors
        .iter()
        .all(|e| !e.contains("missing glossary stem")),
        "stem guard is German-only"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parallel_guard_canonical_hard_alias_advisory() {
    let character = Character {
        jp_name: "雨野景太".to_string(),
        translated_name: "อามาโนะ เคย์ตะ".to_string(),
        also_called: vec![crate::model::AltName {
            jp: "雨野君".to_string(),
            translated_name: "อามาโนะคุง".to_string(),
            by: None,
        }],
        ..Default::default()
    };
    // Canonical present: no hard error (and no alias surface in source).
    let ok = guard_parallel_translation(
        &[],
        std::slice::from_ref(&character),
        TargetLanguage::Thai,
        "雨野景太は慌てた。",
        "อามาโนะ เคย์ตะลนลาน",
    );
    assert!(
        ok.errors.is_empty(),
        "canonical present passes: {:?}",
        ok.errors
    );
    // Canonical missing: hard error, enters Guard→Repair→Re-Guard.
    let missing = guard_parallel_translation(
        &[],
        std::slice::from_ref(&character),
        TargetLanguage::Thai,
        "雨野景太は慌てた。",
        "เขาลนลาน",
    );
    assert!(
        missing
            .errors
            .iter()
            .any(|e| e.contains("canonical surface `雨野景太`") && e.contains("อามาโนะ เคย์ตะ")),
        "missing canonical must hard-fail: {:?}",
        missing.errors
    );
    // Alias surface used but alias rendering absent: advisory only, never hard.
    let alias = guard_parallel_translation(
        &[],
        std::slice::from_ref(&character),
        TargetLanguage::Thai,
        "雨野景太は来た。雨野君は慌てた。",
        "อามาโนะ เคย์ตะมาแล้ว เขาลนลาน",
    );
    assert!(
        alias.errors.is_empty(),
        "alias must not block: {:?}",
        alias.errors
    );
    assert!(
        alias
            .advisory
            .iter()
            .any(|a| a.contains("雨野君") && a.contains("อามาโนะคุง") && a.contains("confidence")),
        "alias flagged advisory with confidence: {:?}",
        alias.advisory
    );
}

#[test]
fn parallel_guard_preferred_advisory_and_german_stem_suppression() {
    let mut preferred = term("聖剣", "ดาบศักดิ์สิทธิ์");
    preferred.policy = Some(crate::model::TermPolicy::Preferred);
    let verdict = guard_parallel_translation(
        std::slice::from_ref(&preferred),
        &[],
        TargetLanguage::Thai,
        "聖剣が光った。",
        "มันส่องแสง",
    );
    assert!(
        verdict.errors.is_empty(),
        "Preferred must not hard-fail: {:?}",
        verdict.errors
    );
    assert!(
        verdict
            .advisory
            .iter()
            .any(|a| a.contains("preferred glossary term `聖剣`")),
        "Preferred deviation is advisory: {:?}",
        verdict.advisory
    );
    // German: the hard DE stem guard already covers Preferred misses, so
    // no duplicate advisory copy is emitted.
    let mut de_preferred = term("聖剣", "Heiliges Schwert");
    de_preferred.policy = Some(crate::model::TermPolicy::Preferred);
    let de = guard_parallel_translation(
        std::slice::from_ref(&de_preferred),
        &[],
        TargetLanguage::German,
        "聖剣が光った。",
        "Es glänzte hell.",
    );
    assert!(
        de.errors
            .iter()
            .any(|e| e.contains("missing glossary stem")),
        "DE stem miss stays hard: {:?}",
        de.errors
    );
    assert!(
        !de.advisory
            .iter()
            .any(|a| a.contains("preferred glossary term")),
        "DE Preferred advisory suppressed (stem superset): {:?}",
        de.advisory
    );
    // Forbidden regression: still a hard mechanical error in the pool guard.
    let mut forbidden = term("黒炎", "ไฟดำ");
    forbidden.policy = Some(crate::model::TermPolicy::Forbidden);
    forbidden.forbidden_translations = vec!["เปลวไฟทมิฬ".to_string()];
    let bad = guard_parallel_translation(
        std::slice::from_ref(&forbidden),
        &[],
        TargetLanguage::Thai,
        "黒炎が燃えた。",
        "เปลวไฟทมิฬลุกไหม้",
    );
    assert!(
        bad.errors.iter().any(|e| e.contains("forbidden glossary")),
        "Forbidden stays hard: {:?}",
        bad.errors
    );
}

/// Minimal orchestrator mock for the pre-sync overlap test: answers the
/// scanner-chain schemas (`window_scan`, `union_classification`,
/// `scanner_delta`) with evidenced entries and every other request
/// with prose, always with fixed usage. `presync_delta` (the removed
/// G8 single-shot) is counted separately and answered with a ghost
/// entry no other path returns, so a regression is observable.
struct NoToolOrchestrator {
    calls: AtomicU32,
    presync_calls: AtomicU32,
}

impl NoToolOrchestrator {
    fn response(content: &str) -> crate::llm::ChatResponse {
        crate::llm::ChatResponse {
            id: Some("no-tool-orchestrator".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(content.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage {
                prompt_tokens: 4,
                completion_tokens: 2,
                total_tokens: 6,
                cost: 0.0,
                cost_details: None,
                ..Default::default()
            }),
            service_tier: None,
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for NoToolOrchestrator {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let schema_name = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.clone())
            }
            _ => None,
        };
        let content = match schema_name.as_deref() {
            Some("window_scan") => e1_window_payload(&[("アリステア", "アリステア")]),
            Some("union_classification") => echo_classification_answers(req),
            Some("scanner_delta") => {
                r#"{"new_characters":[{"name":"アリステア","translated_name":"Aristea","aliases":[],"register":"unknown","kind":"character","gender":"female","romaji":"Aristea","honorific":"","speech_style":"","notes":"test note","confidence":0.9}],"new_terms":[]}"#.to_string()
            }
            Some("presync_delta") => {
                self.presync_calls.fetch_add(1, Ordering::SeqCst);
                r#"{"new_characters":[{"name":"GhostG8","translated_name":"GhostG8","aliases":[],"register":"unknown","kind":"character","gender":"","romaji":"","honorific":"","speech_style":"","notes":"","confidence":0.9}],"new_terms":[]}"#.to_string()
            }
            _ => "(test orchestrator: no tools)".to_string(),
        };
        Ok(Self::response(&content))
    }
}

#[tokio::test]
async fn background_presync_warms_next_chapter_without_touching_live_acc() {
    // N runs while N+1's pre-sync happens beside it: covered names mean
    // 0 calls, so the join must be immediate and N's acc stays zero.
    let (dir, ws) = temp_ws("presync_overlap_covered");
    let raw_next = "これはてすとです。";
    std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
    std::fs::write(ws.raw(1), "これはてすとです。").unwrap();
    std::fs::write(ws.raw(2), raw_next).unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::default(),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    // Simulate chapter 1 running: pop it so the snapshot's head is next.
    ctx.queue.seed(vec![(1, 1), (1, 2)]);
    assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
    let mut live_acc = Acc::default();
    let handle = spawn_next_chapter_presync(&ctx, 1).expect("chapter 2 waits in the same volume");
    let outcome = handle.await.expect("background pre-sync joins");
    assert_eq!(outcome.chapter, 2, "overlap targets the next chapter");
    assert!(!outcome.spent, "covered names cost 0 calls");
    assert!(live_acc.run.is_zero(), "N's live acc is untouched");
    // Folding at N+1 start is a no-op for a 0-call outcome.
    fold_presync_outcome(&ctx, &mut live_acc, outcome);
    assert!(live_acc.run.is_zero());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn background_presync_spend_folds_when_next_chapter_starts() {
    // Uncovered names spend scanner-chain calls in the background; the
    // mock answers window_scan/scanner_delta with evidenced entries, so
    // the outcome is spent. Nothing folds into N's acc until N+1 starts.
    let (dir, ws) = temp_ws("presync_overlap_spent");
    std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
    std::fs::write(ws.raw(1), "これはてすとです。").unwrap();
    std::fs::write(ws.raw(2), "アリステアが現れた。").unwrap();
    let client = std::sync::Arc::new(NoToolOrchestrator {
        calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    ctx.queue.seed(vec![(1, 1), (1, 2)]);
    assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
    let mut live_acc = Acc::default();
    let handle = spawn_next_chapter_presync(&ctx, 1).expect("chapter 2 waits in the same volume");
    // The outcome is ready before chapter 2 starts; N's acc is still zero.
    let outcome = handle.await.expect("background pre-sync joins");
    assert!(live_acc.run.is_zero(), "nothing folds into N's live acc");
    assert_eq!(outcome.chapter, 2);
    assert!(outcome.spent, "uncovered names spend the bundled call");
    assert!(outcome.usage.total_tokens > 0);
    // Chapter 2 starts: fold the spend into the run total, never the chapter meter.
    fold_presync_outcome(&ctx, &mut live_acc, outcome);
    assert!(
        live_acc.run.tokens.total > 0,
        "N+1 start folds the background spend"
    );
    assert!(live_acc.chapter.is_zero(), "chapter meter stays clean");
    let calls = client.calls.load(std::sync::atomic::Ordering::SeqCst);
    // E3 union bound: empty-roster seed attempt + window extraction +
    // classification + enrichment/structured — still a bounded handful,
    // never a call storm. (Was 1..=4 before the union added its calls.)
    assert!(
        (1..=8).contains(&calls),
        "bounded background calls (seed + window + classification + enrichment), got {calls}"
    );
    assert_eq!(
        client
            .presync_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "R1: background presync uses the scanner chain only (no G8 presync_delta)"
    );
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.jp_name == "アリステア"),
        "window/scanner chain seeded the roster (not the removed G8 path)"
    );
    assert!(
        !characters::load(&ws).iter().any(|c| c.jp_name == "GhostG8"),
        "ghost entry only the removed presync_delta arm returns stays absent"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn background_presync_spawns_only_for_a_real_next_chapter() {
    let (dir, ws) = temp_ws("presync_overlap_none");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::default(),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    // No next chapter queued: no spawn.
    ctx.queue.seed(vec![(1, 1)]);
    assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
    assert!(spawn_next_chapter_presync(&ctx, 1).is_none());
    // A next chapter in ANOTHER volume is not this run's N+1.
    ctx.queue.seed(vec![(2, 5)]);
    assert!(spawn_next_chapter_presync(&ctx, 1).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// E3 echo classification: answers every prompted candidate.
/// E3 echo classification: answers `true` with `span = candidate` for
/// every prompted candidate (the span is verbatim in the excerpt by
/// construction, since the excerpt contains the candidate's sentence).
fn echo_classification_answers(req: &crate::llm::ChatRequest) -> String {
    let body = req
        .messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    let candidates: Vec<&str> = body
        .split("candidate=\"")
        .skip(1)
        .map(|tail| tail.split('"').next().unwrap_or(""))
        .filter(|s| !s.is_empty())
        .collect();
    let answers: Vec<_> = candidates
        .iter()
        .map(|s| serde_json::json!({"candidate": s, "entity": true, "span": s}))
        .collect();
    serde_json::json!({ "answers": answers }).to_string()
}

/// Scanner-B mock: counts `scanner_delta` / `presync_delta` calls and
/// answers both with one evidenced character entry.
struct ScannerPresyncMock {
    scanner_calls: AtomicU32,
    presync_calls: AtomicU32,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for ScannerPresyncMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        let content: String = match schema {
            Some("scanner_delta") => {
                self.scanner_calls.fetch_add(1, Ordering::SeqCst);
                r#"{"new_characters":[{"name":"アリステア","translated_name":"Aristea","aliases":[],"register":"unknown","kind":"character","gender":"female","romaji":"Aristea","honorific":"","speech_style":"","notes":"test note","confidence":0.9}],"new_terms":[]}"#.to_string()
            }
            Some("presync_delta") => {
                self.presync_calls.fetch_add(1, Ordering::SeqCst);
                r#"{"new_characters":[{"name":"アリステア","aliases":[],"register":"unknown"}],"new_terms":[]}"#.to_string()
            }
            Some("union_classification") => echo_classification_answers(req),
            _ => "{}".to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

fn scanner_presync_ctx(ws: Workspace, client: std::sync::Arc<ScannerPresyncMock>) -> PipelineCtx {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    PipelineCtx {
        clients: ClientSet::single(client as std::sync::Arc<dyn crate::llm::client::LlmClient>),
        ws,
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    }
}

#[tokio::test]
async fn scanner_b_enrichment_seeds_and_second_run_is_covered() {
    let (dir, ws) = temp_ws("scanner_b_inner");
    volume::set_prepass_done(&ws, true).unwrap();
    let client = std::sync::Arc::new(ScannerPresyncMock {
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut ctx = scanner_presync_ctx(ws.clone(), client.clone());
    ctx.tx = EventTx(tx);
    let raw = "アリステアが現れた。アリステアは静かに笑った。";
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    assert_eq!(client.scanner_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "scanner seeded the legacy candidate: covered gate costs 0 structured calls"
    );
    assert!(
        acc.run.tokens.total > 0,
        "scanner spend folds into the run total"
    );
    let roster = characters::load(&ws);
    let c = roster
        .iter()
        .find(|c| c.jp_name == "アリステア")
        .expect("scanner seeded the roster");
    assert_eq!(c.gender.as_deref(), Some("female"));
    assert_eq!(c.notes.as_deref(), Some("test note"));
    let mut saw_batch_log = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = ev
            && msg.contains("scanner-enrichment batch 1")
            && msg.contains("applied=1")
        {
            saw_batch_log = true;
        }
    }
    assert!(
        saw_batch_log,
        "per-batch reconciliation counters are logged"
    );
    // Second run: the surface is known, so dedup costs 0 LLM calls.
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    assert_eq!(client.scanner_calls.load(Ordering::SeqCst), 1);
    assert_eq!(client.presync_calls.load(Ordering::SeqCst), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_b_disabled_gate_makes_zero_scanner_calls() {
    // Kill-switch mapping (env -> enabled) is the pre-existing unit test
    // `structured_path_defaults_on_with_kill_switch`; here the gate result
    // is passed in directly, because mutating process env races the other
    // presync tests in this parallel binary (observed flake, S2).
    let (dir, ws) = temp_ws("scanner_b_killswitch");
    let client = std::sync::Arc::new(ScannerPresyncMock {
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let ctx = scanner_presync_ctx(ws.clone(), client.clone());
    let raw = "アリステアが現れた。アリステアは静かに笑った。";
    let candidates = crate::agents::context::entity_scan::scan_chapter(raw, ctx.source_language, 1);
    let outcome =
        super::presync_structured::scanner::run_scanner_enrichment_for(&ctx, 1, &candidates, false)
            .await;
    assert_eq!(outcome.calls, 0);
    assert_eq!(outcome.applied, 0);
    assert!(!outcome.failed);
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        0,
        "disabled gate: no scanner-enrichment calls"
    );
    assert!(
        characters::load(&ws).is_empty(),
        "nothing seeded with the gate off"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scanner C serial parallel-ahead: the background spawn for N+1 includes
/// the scanner enrichment, and its lexicon writes miss N's frozen snapshot
/// but land in N+1's.
#[tokio::test]
async fn background_scanner_runs_behind_frozen_snapshot_and_hits_next_snapshot() {
    let (dir, ws) = temp_ws("scanner_c_overlap_snapshot");
    volume::set_prepass_done(&ws, true).unwrap();
    std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
    std::fs::write(ws.raw(1), "これはてすとです。").unwrap();
    let raw_next = "アリステアが現れた。アリステアは静かに笑った。";
    std::fs::write(ws.raw(2), raw_next).unwrap();
    let client = std::sync::Arc::new(ScannerPresyncMock {
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let ctx = scanner_presync_ctx(ws.clone(), client.clone());
    ctx.queue.seed(vec![(1, 1), (1, 2)]);
    assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
    // N's snapshot freezes before the background spawn (chapter.rs order:
    // snapshot build, then spawn_next_chapter_presync at drain start).
    let snapshot_n = chapter_snapshot(&ctx.ws, TargetLanguage::German);
    assert!(
        snapshot_n.character_matches(raw_next, None).0.is_empty(),
        "roster empty before the scan"
    );
    let handle = spawn_next_chapter_presync(&ctx, 1).expect("chapter 2 waits in the same volume");
    let outcome = handle.await.expect("background pre-sync joins");
    assert_eq!(outcome.chapter, 2);
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        1,
        "scanner enrichment ran inside the background spawn (parallel-ahead)"
    );
    assert!(
        snapshot_n.character_matches(raw_next, None).0.is_empty(),
        "frozen N snapshot never sees the scanner entry"
    );
    let snapshot_next = chapter_snapshot(&ctx.ws, TargetLanguage::German);
    let named = snapshot_next.character_matches(raw_next, None).0;
    assert!(
        named.iter().any(|c| c.jp_name == "アリステア"),
        "N+1 snapshot sees the scanner entry: {named:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scanner C: a lost background scan (join error) never blocks N+1 — its
/// foreground pre-sync covers the loss and seeds the roster.
#[tokio::test]
async fn background_scanner_join_failure_falls_back_to_foreground_presync() {
    let (dir, ws) = temp_ws("scanner_c_join_failure");
    volume::set_prepass_done(&ws, true).unwrap();
    std::fs::create_dir_all(ws.raw(2).parent().unwrap()).unwrap();
    let raw_next = "アリステアが現れた。アリステアは静かに笑った。";
    std::fs::write(ws.raw(2), raw_next).unwrap();
    let client = std::sync::Arc::new(ScannerPresyncMock {
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let ctx = scanner_presync_ctx(ws.clone(), client.clone());
    ctx.queue.seed(vec![(1, 1), (1, 2)]);
    assert_eq!(ctx.queue.next_for(1), Some((1, 1)));
    let handle = spawn_next_chapter_presync(&ctx, 1).expect("chapter 2 waits in the same volume");
    // No await since the spawn: the abort lands before the task ever polls.
    handle.abort();
    assert!(
        handle.await.is_err(),
        "aborted background scan is a lost join"
    );
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 2, raw_next, None).await;
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.jp_name == "アリステア"),
        "foreground pre-sync seeds after the lost background join"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scanner C kill switch: with the scanner gate off there is no spawn at
/// all; enabled spawns exactly one background presync handle.
#[tokio::test]
async fn chapter_presync_spawn_gated_by_scanner_kill_switch() {
    let (dir, ws) = temp_ws("scanner_c_spawn_gate");
    let client = std::sync::Arc::new(ScannerPresyncMock {
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
    });
    let ctx = scanner_presync_ctx(ws, client);
    assert!(
        super::presync::spawn_chapter_presync(&ctx, 2, false).is_none(),
        "kill switch off: no scanner spawn"
    );
    let handle = super::presync::spawn_chapter_presync(&ctx, 2, true)
        .expect("scanner enabled: exactly one background handle");
    handle.abort();
    assert!(handle.await.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scanner-D echo mock: answers `scanner_delta` by returning every
/// prompted surface as a character entry (the scanner.rs EchoScanner
/// pattern at pipeline level).
struct EchoScannerMock {
    scanner_calls: AtomicU32,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for EchoScannerMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema == Some("union_classification") {
            return Ok(NoToolOrchestrator::response(&echo_classification_answers(
                req,
            )));
        }
        if schema != Some("scanner_delta") {
            return Ok(NoToolOrchestrator::response(
                r#"{"new_characters":[],"new_terms":[]}"#,
            ));
        }
        self.scanner_calls.fetch_add(1, Ordering::SeqCst);
        let body = req
            .messages
            .iter()
            .filter_map(|m| m.content.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        let surfaces: Vec<&str> = body
            .split("surface=\"")
            .skip(1)
            .map(|tail| tail.split('"').next().unwrap_or(""))
            .filter(|s| !s.is_empty())
            .collect();
        let entries: Vec<_> = surfaces
            .iter()
            .map(|s| {
                serde_json::json!({
                    "name": s, "translated_name": s, "kind": "character", "confidence": 0.9
                })
            })
            .collect();
        let content = serde_json::json!({
            "new_characters": entries, "new_terms": []
        })
        .to_string();
        Ok(NoToolOrchestrator::response(&content))
    }
}

/// Item-91 scope mock: `window_scan` answers are content-based — the
/// fixture name of the chapter named in the window user prompt
/// (`Chapter {n} window:`) — so parallel window calls cannot swap
/// payloads, and every window call's chapter is recorded for exact
/// scope assertions. Classification echoes true, `scanner_delta`
/// echoes prompted surfaces (the `EchoScannerMock` patterns).
struct ScopeWindowMock {
    names: std::collections::BTreeMap<u32, String>,
    window_chapters: std::sync::Mutex<Vec<u32>>,
    scanner_calls: AtomicU32,
    classification_calls: AtomicU32,
}

impl ScopeWindowMock {
    fn window_chapters_sorted(&self) -> Vec<u32> {
        let mut seen = self.window_chapters.lock().unwrap().clone();
        seen.sort_unstable();
        seen
    }

    fn window_calls(&self) -> usize {
        self.window_chapters.lock().unwrap().len()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for ScopeWindowMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        let content = match schema {
            Some("window_scan") => {
                let user = req
                    .messages
                    .iter()
                    .filter_map(|m| m.content.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n");
                let chapter: u32 = user
                    .split("Chapter ")
                    .nth(1)
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|digits| digits.parse().ok())
                    .unwrap_or(0);
                self.window_chapters.lock().unwrap().push(chapter);
                match self.names.get(&chapter) {
                    Some(name) => e1_window_payload(&[(name.as_str(), name.as_str())]),
                    None => r#"{"entries":[]}"#.to_string(),
                }
            }
            Some("union_classification") => {
                self.classification_calls.fetch_add(1, Ordering::SeqCst);
                echo_classification_answers(req)
            }
            Some("scanner_delta") => {
                self.scanner_calls.fetch_add(1, Ordering::SeqCst);
                let body = req
                    .messages
                    .iter()
                    .filter_map(|m| m.content.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n");
                let surfaces: Vec<&str> = body
                    .split("surface=\"")
                    .skip(1)
                    .map(|tail| tail.split('"').next().unwrap_or(""))
                    .filter(|s| !s.is_empty())
                    .collect();
                let entries: Vec<_> = surfaces
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "name": s, "translated_name": s, "kind": "character", "confidence": 0.9
                        })
                    })
                    .collect();
                serde_json::json!({
                    "new_characters": entries, "new_terms": []
                })
                .to_string()
            }
            _ => r#"{"new_characters":[],"new_terms":[]}"#.to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

/// Scanner-D failing mock: every `scanner_delta` call errors.
struct FailScannerMock {
    scanner_calls: AtomicU32,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for FailScannerMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema == Some("union_classification") {
            return Ok(NoToolOrchestrator::response(&echo_classification_answers(
                req,
            )));
        }
        if schema == Some("scanner_delta") {
            self.scanner_calls.fetch_add(1, Ordering::SeqCst);
            return Err(crate::llm::client::LlmError::Api {
                status: 500,
                message: "scanner-d mock failure".to_string(),
            });
        }
        Ok(NoToolOrchestrator::response("{}"))
    }
}

fn write_raw_fixture(ws: &Workspace, chapter: u32, text: &str) {
    std::fs::create_dir_all(ws.raw(chapter).parent().unwrap()).unwrap();
    std::fs::write(ws.raw(chapter), text).unwrap();
}

fn volume_scan_ctx(
    ws: Workspace,
    client: std::sync::Arc<dyn crate::llm::client::LlmClient>,
) -> PipelineCtx {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    PipelineCtx {
        clients: ClientSet::single(client),
        ws,
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    }
}

/// Lane probe for the prepass-routing tests: records `(model, schema)` per
/// call and answers `prepass_result` with one character so the real seeding
/// path completes; scanner schemas get empty echoes (like `EchoScannerMock`).
struct LaneProbeMock {
    seen: std::sync::Mutex<Vec<(String, String)>>,
}

impl LaneProbeMock {
    fn new() -> Self {
        Self {
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn seen(&self) -> Vec<(String, String)> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for LaneProbeMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                json_schema.name.clone()
            }
            _ => String::new(),
        };
        self.seen
            .lock()
            .unwrap()
            .push((req.model.clone(), schema.clone()));
        let content = match schema.as_str() {
            "prepass_result" => serde_json::json!({
                "characters": [{"jp_name": "有月勇", "translated_name": "Yuu"}],
                "terms": [],
                "style_examples": []
            })
            .to_string(),
            "union_classification" => echo_classification_answers(req),
            _ => r#"{"new_characters":[],"new_terms":[]}"#.to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

/// Like [`LaneProbeMock`], but every `prepass_result` call fails — the
/// persistently failing prepass of the P2 attempted-marker tests.
struct FailingPrepassMock {
    seen: std::sync::Mutex<Vec<(String, String)>>,
}

impl FailingPrepassMock {
    fn new() -> Self {
        Self {
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn prepass_calls(&self) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| s == "prepass_result")
            .count()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for FailingPrepassMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                json_schema.name.clone()
            }
            _ => String::new(),
        };
        self.seen
            .lock()
            .unwrap()
            .push((req.model.clone(), schema.clone()));
        if schema == "prepass_result" {
            return Err(crate::llm::client::LlmError::EmptyChoices);
        }
        let content = match schema.as_str() {
            "union_classification" => echo_classification_answers(req),
            _ => r#"{"new_characters":[],"new_terms":[]}"#.to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

/// PipelineCtx with the orchestrator on OpenRouter and the translator on
/// Tokenrouter, each served by its own probe mock, so a lane mix-up is
/// observable as a call on the wrong mock (and the wrong model name).
fn prepass_lane_ctx(
    ws: Workspace,
    orch: std::sync::Arc<dyn crate::llm::client::LlmClient>,
    trans: std::sync::Arc<dyn crate::llm::client::LlmClient>,
) -> PipelineCtx {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    PipelineCtx {
        clients: ClientSet::default()
            .with_provider(crate::model::Provider::OpenRouter, orch)
            .with_provider(crate::model::Provider::Tokenrouter, trans),
        ws,
        models: ModelSet {
            orchestrator: crate::model::AgentModel::new(
                crate::model::Provider::OpenRouter,
                "orch-lane-model",
                None,
            ),
            translator: crate::model::AgentModel::new(
                crate::model::Provider::Tokenrouter,
                "trans-lane-model",
                None,
            ),
            ..Default::default()
        },
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            prepass_extract: true,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    }
}

/// Owner decision: the prepass extraction runs on the orchestrator lane —
/// the translator lane timed out on it live (120s deadline). Pin both
/// call sites: `maybe_run_prepass` (volume anchor) and the empty-roster
/// guard `ensure_new_project_seed` must never call the translator client.
#[tokio::test]
async fn prepass_runs_on_orchestrator_lane_not_translator() {
    let (dir, ws) = temp_ws("prepass_orch_lane_volume");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    let orch = std::sync::Arc::new(LaneProbeMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans.clone());
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert!(
        trans.seen().is_empty(),
        "translator lane must not serve the prepass: {:?}",
        trans.seen()
    );
    assert!(
        orch.seen()
            .iter()
            .any(|(m, s)| m == "orch-lane-model" && s == "prepass_result"),
        "prepass must run on the orchestrator client/model: {:?}",
        orch.seen()
    );
    assert!(
        volume::load(&ws).prepass_done,
        "prepass seeded and flagged done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// S2: when the volume scan already seeded the roster AND style
/// exemplars exist (the prepass's unique contribution), `maybe_run_prepass`
/// skips entirely — zero `prepass_result` calls.
#[tokio::test]
async fn prepass_skipped_when_roster_and_style_examples_present() {
    let (dir, ws) = temp_ws("prepass_skip_seeded");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    characters::upsert(&ws, character("yuu", "有月勇", "Yuu")).unwrap();
    volume::add_style_examples(
        &ws,
        vec![crate::model::StyleExample {
            jp: "彼は笑った。".into(),
            translated_text: "Er lachte.".into(),
            note: None,
        }],
    )
    .unwrap();
    let orch = std::sync::Arc::new(LaneProbeMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans.clone());
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert!(
        !orch.seen().iter().any(|(_, s)| s == "prepass_result"),
        "roster + exemplars present: prepass must not run: {:?}",
        orch.seen()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// S2 style guard: roster seeded but NO style exemplars — the scan never
/// seeds exemplars, so the prepass must still run (and flags itself done).
#[tokio::test]
async fn prepass_runs_when_roster_present_without_style_examples() {
    let (dir, ws) = temp_ws("prepass_no_examples");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    characters::upsert(&ws, character("yuu", "有月勇", "Yuu")).unwrap();
    assert!(volume::load(&ws).style_examples.is_empty());
    let orch = std::sync::Arc::new(LaneProbeMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans.clone());
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert!(
        orch.seen()
            .iter()
            .any(|(m, s)| m == "orch-lane-model" && s == "prepass_result"),
        "no exemplars yet: prepass must still run: {:?}",
        orch.seen()
    );
    assert!(
        volume::load(&ws).prepass_done,
        "prepass seeded and flagged done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// P2: a persistently failing prepass with a non-empty roster is
/// attempted twice (each attempt counted before the call), then the
/// attempted-marker gate skips it — run 3 makes zero prepass calls and
/// `prepass_done` stays false (a failure is not "done").
#[tokio::test]
async fn failing_prepass_stops_after_max_attempts_with_seeded_roster() {
    let (dir, ws) = temp_ws("prepass_attempt_gate");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    characters::upsert(&ws, character("yuu", "有月勇", "Yuu")).unwrap();
    let orch = std::sync::Arc::new(FailingPrepassMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans);
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert_eq!(orch.prepass_calls(), 1, "run 1 attempts the prepass");
    assert_eq!(volume::load(&ws).prepass_attempts, 1, "attempt counted");
    maybe_run_prepass(&ctx, &mut acc).await;
    assert_eq!(orch.prepass_calls(), 2, "run 2 attempts the prepass");
    assert_eq!(volume::load(&ws).prepass_attempts, 2, "attempt counted");
    maybe_run_prepass(&ctx, &mut acc).await;
    assert_eq!(
        orch.prepass_calls(),
        2,
        "run 3 skips at the attempt ceiling: {:?}",
        orch.seen.lock().unwrap()
    );
    assert_eq!(
        volume::load(&ws).prepass_attempts,
        2,
        "a skipped run consumes no attempt"
    );
    assert!(
        !volume::load(&ws).prepass_done,
        "failure must not flip prepass_done (seed path stays live)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// P2: the attempt ceiling exempts an empty roster — the prepass keeps
/// being attempted so the new-project seed path retains its chance.
/// (Via `maybe_run_prepass` directly: with no raw-driven seeding the
/// volume scan answers empty, the roster stays empty.)
#[tokio::test]
async fn failing_prepass_keeps_attempting_with_empty_roster() {
    let (dir, ws) = temp_ws("prepass_attempt_exempt");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    let orch = std::sync::Arc::new(FailingPrepassMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans);
    let mut acc = Acc::default();
    for run in 1..=3 {
        maybe_run_prepass(&ctx, &mut acc).await;
        assert_eq!(
            orch.prepass_calls(),
            run,
            "empty roster stays exempt: run {run} still attempts"
        );
    }
    assert!(
        characters::load(&ws).is_empty(),
        "roster stayed empty (exemption precondition): {:?}",
        characters::load(&ws)
    );
    let attempts: u32 = volume::load(&ws).prepass_attempts;
    assert_eq!(attempts, 3, "every attempt counted");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn empty_roster_seed_runs_on_orchestrator_lane_not_translator() {
    let (dir, ws) = temp_ws("prepass_orch_lane_seed");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    let orch = std::sync::Arc::new(LaneProbeMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans.clone());
    super::presync_structured::ensure_new_project_seed(&ctx, 1, true).await;
    assert!(
        trans.seen().is_empty(),
        "translator lane must not serve the seed prepass: {:?}",
        trans.seen()
    );
    assert!(
        orch.seen()
            .iter()
            .any(|(m, s)| m == "orch-lane-model" && s == "prepass_result"),
        "seed prepass must run on the orchestrator client/model: {:?}",
        orch.seen()
    );
    assert!(volume::load(&ws).prepass_done, "seed prepass flagged done");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P0/S1 (Q2): a persistently failing seed shares the
/// `prepass_attempts` budget with `maybe_run_prepass` — over three
/// chapter calls it pays exactly the ceiling (2), the counter
/// persists at 2, and the third chapter makes no seed call even
/// though the roster stays empty (deliberate deviation from the
/// empty-roster exemption; the scanner chain fills the roster).
/// First phase: with the scanner kill switch off (the caller passes
/// `structured_presync_enabled()` as `scanner_enabled`; driven
/// directly here so parallel tests cannot race an env window) the
/// seed makes zero calls and consumes no budget.
#[tokio::test]
async fn failing_seed_stops_at_prepass_attempt_ceiling() {
    let (dir, ws) = temp_ws("seed_attempt_ceiling");
    write_raw_fixture(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。");
    let orch = std::sync::Arc::new(FailingPrepassMock::new());
    let trans = std::sync::Arc::new(LaneProbeMock::new());
    let ctx = prepass_lane_ctx(ws.clone(), orch.clone(), trans);
    super::presync_structured::ensure_new_project_seed(&ctx, 1, false).await;
    assert_eq!(orch.prepass_calls(), 0, "kill switch off: zero seed calls");
    assert_eq!(
        volume::load(&ws).prepass_attempts,
        0,
        "kill switch off: no attempt consumed"
    );
    for chapter in 1..=3 {
        super::presync_structured::ensure_new_project_seed(&ctx, chapter, true).await;
    }
    assert_eq!(
        orch.prepass_calls(),
        2,
        "seed pays at most PREPASS_MAX_ATTEMPTS over 3 chapters"
    );
    assert_eq!(volume::load(&ws).prepass_attempts, 2, "attempts persist");
    assert!(
        !volume::load(&ws).prepass_done,
        "failure must not flip prepass_done"
    );
    assert!(
        characters::load(&ws).is_empty(),
        "roster stayed empty (ceiling applies despite empty roster)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_d_volume_scan_seeds_ch40_name_before_chapter1() {
    let (dir, ws) = temp_ws("scanner_d_ch40");
    write_raw_fixture(&ws, 1, "これはてすとです。アリステアが来た。");
    write_raw_fixture(&ws, 40, "カサンドラが現れた。カサンドラは静かに笑った。");
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert!(client.scanner_calls.load(Ordering::SeqCst) >= 1);
    assert!(outcome.applied >= 2, "both surfaces seeded: {outcome:?}");
    let roster = characters::load(&ws);
    let cassandra = roster
        .iter()
        .find(|c| c.jp_name == "カサンドラ")
        .expect("ch40-only name is in the lexicon before chapter 1 runs");
    assert_eq!(
        cassandra.first_seen_chapter,
        Some(40),
        "volume scan stamps the aggregated first-seen chapter"
    );
    assert!(
        !volume::load(&ws).prepass_done,
        "the volume scan must not set prepass_done"
    );
    assert!(
        acc.run.tokens.total > 0,
        "volume spend folds into the run total"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// S4: a clean volume scan stores its raw fingerprint; an unchanged
/// re-run resolves with zero calls. Editing one raw chapter changes
/// the fingerprint and re-scans (the untouched chapter's window stays
/// S3-cached, so exactly one new window call lands).
#[tokio::test]
async fn scanner_s4_fingerprint_skips_unchanged_rerun_and_rescans_on_edit() {
    let (dir, ws) = temp_ws("scanner_s4_fingerprint");
    write_raw_fixture(&ws, 1, "アリステアが来た。アリステアは笑った。");
    write_raw_fixture(&ws, 40, "カサンドラが現れた。カサンドラは静かに笑った。");
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![
            e1_window_payload(&[("アリステア", "アリステア")]),
            e1_window_payload(&[("カサンドラ", "カサンドラ")]),
        ],
        scanner_response: e1_scanner_char("ゼフィリス"),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let first =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert!(first.applied >= 2, "both chapter windows seeded: {first:?}");
    assert_eq!(client.window_calls.load(Ordering::SeqCst), 2);
    let fp1 = volume::load(&ws).volume_scan_fingerprint;
    assert!(!fp1.is_empty(), "clean scan stores its fingerprint");
    let second =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(second.calls, 0, "unchanged raws: zero calls: {second:?}");
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        2,
        "unchanged raws: no new window calls"
    );
    assert_eq!(volume::load(&ws).volume_scan_fingerprint, fp1);
    // Edit chapter 40 only (new name): fingerprint moves, scan re-runs.
    write_raw_fixture(
        &ws,
        40,
        "カサンドラが現れた。カサンドラは静かに笑った。ゼフィリスが加わった。",
    );
    let third =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        3,
        "edited chapter rescans; untouched chapter stays window-cached: {third:?}"
    );
    let fp2 = volume::load(&ws).volume_scan_fingerprint;
    assert!(
        !fp2.is_empty() && fp2 != fp1,
        "marker updated to edited raws"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Item 91/1: with the queue seeded to a single late chapter, the
/// volume scan plans windows only for that chapter — zero window
/// calls from chapter 1 (or any non-queue chapter), and only the
/// queued chapter's surface is seeded.
#[tokio::test]
async fn scanner_i91_volume_scan_scopes_to_queued_late_chapter() {
    let (dir, ws) = temp_ws("scanner_i91_scope_late");
    let mut names = std::collections::BTreeMap::new();
    for (chapter, name) in [(1u32, "アリステア"), (40, "カサンドラ"), (50, "ゼフィリス")]
    {
        names.insert(chapter, name.to_string());
        write_raw_fixture(
            &ws,
            chapter,
            &format!("{name}が現れた。{name}は静かに笑った。"),
        );
    }
    let client = std::sync::Arc::new(ScopeWindowMock {
        names,
        window_chapters: std::sync::Mutex::new(Vec::new()),
        scanner_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.queue.seed(vec![(1, 50)]);
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        client.window_chapters_sorted(),
        vec![50],
        "windows only from the queued chapter: {outcome:?}"
    );
    let roster = characters::load(&ws);
    assert!(
        roster.iter().any(|c| c.jp_name == "ゼフィリス"),
        "queued chapter surface seeded: {roster:?}"
    );
    assert!(
        !roster
            .iter()
            .any(|c| c.jp_name == "アリステア" || c.jp_name == "カサンドラ"),
        "non-queue chapter surfaces never entered the scan: {roster:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Item 91/2: a volume scan deferred at the 50-window budget persists
/// per-window progress (S3 done-cache in VOLUME.md) without setting
/// the fingerprint; the restart processes only the still-open delta
/// windows (chapters 51..=60) with zero new calls for done chapters,
/// and the deferred-free delta run then sets the fingerprint.
#[tokio::test]
async fn scanner_i91_resume_after_deferred_scans_only_open_delta() {
    let (dir, ws) = temp_ws("scanner_i91_resume_delta");
    let kana: Vec<char> = "アイウエオカキクケコサシスセソタチツテト".chars().collect();
    let mut names = std::collections::BTreeMap::new();
    for chapter in 1..=60u32 {
        let i = (chapter - 1) as usize;
        let name: String = [kana[i % 20], kana[(i / 20) % 20], kana[(i / 400) % 20]]
            .iter()
            .collect();
        names.insert(chapter, name.clone());
        write_raw_fixture(&ws, chapter, &format!("{name}が来た。{name}は笑った。"));
    }
    let client = std::sync::Arc::new(ScopeWindowMock {
        names,
        window_chapters: std::sync::Mutex::new(Vec::new()),
        scanner_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.queue
        .seed((1..=60u32).map(|chapter| (1, chapter)).collect());
    let mut acc = Acc::default();

    let first =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        first.windows_deferred, 10,
        "60 one-window chapters defer past the 50-window budget: {first:?}"
    );
    assert_eq!(
        client.window_chapters_sorted(),
        (1..=50).collect::<Vec<u32>>(),
        "first run windows exactly chapters 1..=50"
    );
    let done = volume::load(&ws);
    assert!(
        done.volume_scan_fingerprint.is_empty(),
        "partial (deferred) progress alone never sets the fingerprint"
    );
    for chapter in 1..=50u32 {
        assert!(
            done.window_scan_done
                .get(&chapter.to_string())
                .is_some_and(|hashes| !hashes.is_empty()),
            "chapter {chapter} window progress persisted"
        );
    }
    for chapter in 51..=60u32 {
        assert!(
            !done.window_scan_done.contains_key(&chapter.to_string()),
            "deferred chapter {chapter} has no done progress"
        );
    }

    // Restart: only the open delta (51..=60) is processed — done
    // chapters cost zero new window/classification/enrichment calls.
    client.window_chapters.lock().unwrap().clear();
    let scanner_before = client.scanner_calls.load(Ordering::SeqCst);
    let second =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        client.window_chapters_sorted(),
        (51..=60).collect::<Vec<u32>>(),
        "resume windows only the deferred delta: {second:?}"
    );
    assert_eq!(second.windows_deferred, 0, "delta fits the budget");
    let scanner_delta_calls = client.scanner_calls.load(Ordering::SeqCst) - scanner_before;
    let roster = characters::load(&ws);
    assert!(
        roster.len() >= 60,
        "all 60 chapter surfaces seeded across both runs: {}",
        roster.len()
    );
    assert!(
        !volume::load(&ws).volume_scan_fingerprint.is_empty(),
        "deferred-free delta completion marks the scope fingerprint (enrichment calls this run: {scanner_delta_calls})"
    );

    // Third run: fingerprint gate resolves with zero calls.
    let calls_before = client.window_calls();
    let third =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(third.calls, 0, "unchanged scope: zero calls: {third:?}");
    assert_eq!(client.window_calls(), calls_before, "no new window calls");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Item 91/3 (owner scenario): coverage persisted up to chapter 20;
/// resuming with queue [9] triggers no volume scan at all, and a
/// queue past the horizon ([25]) scans only that chapter's delta
/// windows — never from chapter 1, never the in-between chapters.
#[tokio::test]
async fn scanner_i91_horizon_resume_inside_coverage_and_delta_beyond() {
    let (dir, ws) = temp_ws("scanner_i91_horizon");
    let kana: Vec<char> = "アイウエオカキクケコサシスセソタチツテト".chars().collect();
    let mut names = std::collections::BTreeMap::new();
    for chapter in 1..=25u32 {
        let i = (chapter - 1) as usize;
        let name: String = [kana[i % 20], kana[(i / 20) % 20], kana[(i / 400) % 20]]
            .iter()
            .collect();
        names.insert(chapter, name.clone());
        write_raw_fixture(&ws, chapter, &format!("{name}が来た。{name}は笑った。"));
    }
    let name_of = |chapter: u32| names[&chapter].clone();
    let client = std::sync::Arc::new(ScopeWindowMock {
        names: names.clone(),
        window_chapters: std::sync::Mutex::new(Vec::new()),
        scanner_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
    });

    // Start with horizon 20: queue 1..=20 scans exactly those windows.
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.queue
        .seed((1..=20u32).map(|chapter| (1, chapter)).collect());
    let mut acc = Acc::default();
    super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        client.window_chapters_sorted(),
        (1..=20).collect::<Vec<u32>>(),
        "initial horizon run windows chapters 1..=20"
    );
    // Coverage/horizon derived from persisted progress alone.
    let persisted_covered: std::collections::HashSet<u32> = volume::load(&ws)
        .window_scan_done
        .iter()
        .filter(|(_, hashes)| !hashes.is_empty())
        .filter_map(|(chapter, _)| chapter.parse().ok())
        .collect();
    assert_eq!(
        super::presync_structured::scan_scope::horizon_prefix(
            &(1..=25u32).collect::<Vec<u32>>(),
            &persisted_covered
        ),
        Some(20),
        "persisted progress derives horizon 20"
    );

    // Resume inside the horizon at chapter 9: zero volume-scan calls
    // of every kind (the scoped fingerprint differs, so this is the
    // coverage skip, not the fingerprint gate).
    client.window_chapters.lock().unwrap().clear();
    let scanner_before = client.scanner_calls.load(Ordering::SeqCst);
    let classification_before = client.classification_calls.load(Ordering::SeqCst);
    let ctx9 = volume_scan_ctx(ws.clone(), client.clone());
    ctx9.queue.seed(vec![(1, 9)]);
    let mut acc9 = Acc::default();
    let resumed =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx9, &mut acc9, true).await;
    assert_eq!(
        resumed.calls, 0,
        "inside horizon: no scan calls: {resumed:?}"
    );
    assert_eq!(client.window_calls(), 0, "inside horizon: no window calls");
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        scanner_before,
        "inside horizon: no enrichment calls"
    );
    assert_eq!(
        client.classification_calls.load(Ordering::SeqCst),
        classification_before,
        "inside horizon: no classification calls"
    );

    // Beyond the horizon: queue [25] scans only chapter 25's delta.
    let ctx25 = volume_scan_ctx(ws.clone(), client.clone());
    ctx25.queue.seed(vec![(1, 25)]);
    let mut acc25 = Acc::default();
    let delta =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx25, &mut acc25, true).await;
    assert_eq!(
        client.window_chapters_sorted(),
        vec![25],
        "beyond horizon: only the delta chapter windows: {delta:?}"
    );
    let roster = characters::load(&ws);
    assert!(
        roster.iter().any(|c| c.jp_name == name_of(25)),
        "delta chapter surface seeded"
    );
    for chapter in 21..=24u32 {
        assert!(
            !roster.iter().any(|c| c.jp_name == name_of(chapter)),
            "in-between non-queue chapter {chapter} not scanned"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_d_volume_scan_kill_switch_off_makes_zero_calls() {
    let (dir, ws) = temp_ws("scanner_d_killswitch");
    write_raw_fixture(&ws, 1, "アリステアが現れた。アリステアは笑った。");
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, false).await;
    assert_eq!(outcome.calls, 0);
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        0,
        "kill switch off: no volume-scan calls"
    );
    assert!(characters::load(&ws).is_empty(), "nothing seeded");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_d_volume_scan_runs_despite_prepass_done() {
    let (dir, ws) = temp_ws("scanner_d_prepass_done");
    volume::set_prepass_done(&ws, true).unwrap();
    write_raw_fixture(&ws, 1, "アリステアが来た。");
    write_raw_fixture(&ws, 40, "カサンドラが現れた。");
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.jp_name == "カサンドラ"),
        "prepass_done=true must not block the volume scan"
    );
    assert!(
        volume::load(&ws).prepass_done,
        "prepass_done stays as seeded (scan does not touch it)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_d_volume_scan_failure_lets_chapter1_proceed() {
    let (dir, ws) = temp_ws("scanner_d_failure");
    write_raw_fixture(&ws, 1, "アリステアが現れた。アリステアは笑った。");
    let client = std::sync::Arc::new(FailScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert!(
        outcome.failed,
        "mock failure resolves failed, not a panic/abort"
    );
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        1,
        "failure aborts enrichment after the first batch (no retry storm)"
    );
    assert!(characters::load(&ws).is_empty());
    assert!(
        !volume::load(&ws).prepass_done,
        "failed volume scan must not set prepass_done"
    );
    assert!(
        volume::load(&ws).volume_scan_fingerprint.is_empty(),
        "S4: failed volume scan must not mark the fingerprint done"
    );
    // Chapter 1 still runs: its foreground presync completes (and also
    // fails soft against the same mock) without aborting the chapter.
    let raw = "アリステアが現れた。アリステアは笑った。";
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_d_volume_deferred_picked_up_at_chapter1_presync() {
    let (dir, ws) = temp_ws("scanner_d_deferred");
    // 520 katakana names at frequency 5 (fill the 13×40 volume ceiling),
    // plus one frequency-1 speech-boosted kanji name: the volume
    // aggregate orders by frequency, so 黒騎士 defers; the chapter scan
    // orders by boost, so chapter 1's presync sends it first.
    let kana: Vec<char> = "アイウエオカキクケコサシスセソタチツテト".chars().collect();
    let mut raw = String::new();
    for i in 0..520usize {
        let surface: String = [kana[i % 20], kana[(i / 20) % 20], kana[(i / 400) % 20]]
            .iter()
            .collect();
        for _ in 0..5 {
            raw.push_str(&format!("{surface}が来た。"));
        }
    }
    raw.push_str("黒騎士つぶやいた。");
    write_raw_fixture(&ws, 1, &raw);
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        outcome.deferred, 1,
        "exactly the surplus candidate defers past the volume ceiling"
    );
    assert!(
        !characters::load(&ws).iter().any(|c| c.jp_name == "黒騎士"),
        "deferred surface is not seeded by the volume scan"
    );
    run_chapter_presync(&ctx, &mut acc, 1, &raw, None).await;
    assert!(
        characters::load(&ws).iter().any(|c| c.jp_name == "黒騎士"),
        "chapter-1 presync re-scan picks the deferred surface up (no silent loss)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// E2: the volume scanner no longer gates on the literary profile — a
/// generic (non-literary) project in ChapterPreSync still gets its
/// volume scan at the `maybe_run_prepass` anchor (the prepass itself
/// stays literary-gated right after the anchor).
#[tokio::test]
async fn scanner_e2_volume_scan_runs_for_generic_profile() {
    let (dir, _ws) = temp_ws("scanner_e2_generic_volume");
    crate::workspace::scaffold::create_project_for_language_domain(
        &dir,
        "Doc",
        &ModelSet::default(),
        1,
        TargetLanguage::German,
        crate::model::DomainProfile::Generic,
    )
    .expect("generic scaffold");
    let ws = Workspace::new(dir.clone(), 1);
    assert!(
        crate::workspace::io::scaffold::read_domain_profile(&ws.root)
            == crate::model::DomainProfile::Generic,
        "fixture is a generic (non-literary) profile"
    );
    write_raw_fixture(&ws, 1, "アリステアが現れた。アリステアは笑った。");
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let mut ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.cfg.prepass_extract = false;
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert!(
        client.scanner_calls.load(Ordering::SeqCst) >= 1,
        "generic profile: volume scan calls the scanner LLM"
    );
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.jp_name == "アリステア"),
        "generic profile: entries seeded without a pre-existing roster file"
    );
    assert!(
        !volume::load(&ws).prepass_done,
        "volume scan must not set prepass_done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// E2: the volume anchor is reached in PerChunk mode too —
/// `maybe_run_prepass` calls it before every prepass gate and the
/// scanner gate no longer excludes PerChunk, so entries land before
/// chapter 1 even though no chapter pre-sync seeding runs there.
#[tokio::test]
async fn scanner_e2_volume_scan_reached_in_perchunk_mode() {
    let (dir, ws) = temp_ws("scanner_e2_perchunk_volume");
    write_raw_fixture(&ws, 1, "これはてすとです。アリステアが来た。");
    write_raw_fixture(&ws, 40, "カサンドラが現れた。カサンドラは静かに笑った。");
    let client = std::sync::Arc::new(EchoScannerMock {
        scanner_calls: AtomicU32::new(0),
    });
    let mut ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.cfg.orchestrator_mode = crate::model::OrchestratorMode::PerChunk;
    ctx.cfg.prepass_extract = false;
    let mut acc = Acc::default();
    maybe_run_prepass(&ctx, &mut acc).await;
    assert!(
        client.scanner_calls.load(Ordering::SeqCst) >= 1,
        "PerChunk: volume anchor reaches the scanner"
    );
    let roster = characters::load(&ws);
    let cassandra = roster
        .iter()
        .find(|c| c.jp_name == "カサンドラ")
        .expect("PerChunk: ch40-only name seeded before chapter 1");
    assert_eq!(cassandra.first_seen_chapter, Some(40));
    let _ = std::fs::remove_dir_all(&dir);
}

/// E2 per-chapter decoupling: in PerChunk mode the chapter presync run
/// is scanner-only — the scanner enrichment still spends its call, but
/// the structured G8 fallback stays gated off (mode/profile), so an
/// uncovered chapter gets no `presync_delta` call.
#[tokio::test]
async fn scanner_e2_chapter_presync_scanner_only_when_structured_inactive() {
    let (dir, ws) = temp_ws("scanner_e2_scanner_only");
    volume::set_prepass_done(&ws, true).unwrap();
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![r#"{"entries":[]}"#.to_string()],
        scanner_response: "{}".to_string(),
    });
    let mut ctx = volume_scan_ctx(ws.clone(), client.clone());
    ctx.cfg.orchestrator_mode = crate::model::OrchestratorMode::PerChunk;
    let raw = "アリステアが現れた。アリステアは静かに笑った。";
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    assert!(
        client.scanner_calls.load(Ordering::SeqCst) >= 1,
        "PerChunk chapter presync still runs the scanner enrichment"
    );
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "G8 structured fallback stays gated off outside ChapterPreSync+literary"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// E2 volume window budget: a synthetic volume past
/// `SCANNER_VOLUME_MAX_WINDOWS` windows spends at most the budget in
/// window calls, counts the surplus as `windows_deferred` (never
/// silent loss), still seeds from the called windows, and chapter 1
/// proceeds with the partial outcome.
#[tokio::test]
async fn scanner_e2_volume_window_budget_defers_surplus_windows() {
    let (dir, ws) = temp_ws("scanner_e2_window_budget");
    // ~70 windows worth of one repeated sentence (6000 chars/window).
    let raw = "Иван вошёл в дом и сел у окна. ".repeat(14_000);
    write_raw_fixture(&ws, 1, &raw);
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![e1_window_payload(&[("Иван", "Иван")])],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    let budget = super::presync_structured::scanner::SCANNER_VOLUME_MAX_WINDOWS;
    assert_eq!(
        outcome.windows, budget,
        "window calls capped at the volume budget: {outcome:?}"
    );
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst) as usize,
        budget,
        "mock saw exactly the budget of window calls"
    );
    assert!(
        outcome.windows_deferred > 0,
        "surplus windows counted as deferred, never silently dropped: {outcome:?}"
    );
    assert!(!outcome.failed, "partial budget outcome is not a failure");
    assert!(
        characters::load(&ws).iter().any(|c| c.jp_name == "Иван"),
        "entries from the called windows are seeded; chapter 1 proceeds"
    );
    assert!(
        volume::load(&ws).volume_scan_fingerprint.is_empty(),
        "S4: deferred windows must not mark the fingerprint done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Scanner-E1 mock: counts `window_scan` / `scanner_delta` /
/// `presync_delta` calls; window answers come from the queued
/// payloads (index clamped), scanner answers from one fixed body.
struct WindowQueueMock {
    window_calls: AtomicU32,
    scanner_calls: AtomicU32,
    presync_calls: AtomicU32,
    classification_calls: AtomicU32,
    window_responses: Vec<String>,
    scanner_response: String,
    /// Fixed classification body; empty means echo-true per candidate.
    classification_response: String,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for WindowQueueMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        let content = match schema {
            Some("window_scan") => {
                let idx = self.window_calls.fetch_add(1, Ordering::SeqCst) as usize;
                self.window_responses
                    .get(idx.min(self.window_responses.len().saturating_sub(1)))
                    .cloned()
                    .unwrap_or_else(|| r#"{"entries":[]}"#.to_string())
            }
            Some("scanner_delta") => {
                self.scanner_calls.fetch_add(1, Ordering::SeqCst);
                self.scanner_response.clone()
            }
            Some("presync_delta") => {
                self.presync_calls.fetch_add(1, Ordering::SeqCst);
                r#"{"new_characters":[],"new_terms":[]}"#.to_string()
            }
            Some("union_classification") => {
                self.classification_calls.fetch_add(1, Ordering::SeqCst);
                if self.classification_response.is_empty() {
                    echo_classification_answers(req)
                } else {
                    self.classification_response.clone()
                }
            }
            _ => "{}".to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

fn e1_window_payload(pairs: &[(&str, &str)]) -> String {
    let entries: Vec<_> = pairs
        .iter()
        .map(|(span, lemma)| {
            serde_json::json!({
                "span": span, "lemma": lemma, "kind": "character",
                "translated_name": lemma, "translated_term": lemma,
                "attrs": {"gender": "female", "aliases": [], "honorific": "", "speech_style": "", "romaji": ""},
                "notes": "", "gloss": "", "confidence": 0.9
            })
        })
        .collect();
    serde_json::json!({ "entries": entries }).to_string()
}

fn e1_scanner_char(surface: &str) -> String {
    serde_json::json!({
        "new_characters": [{"name": surface, "translated_name": surface, "aliases": [], "register": "unknown", "kind": "character", "gender": "female", "romaji": "", "honorific": "", "speech_style": "", "notes": "", "confidence": 0.9}],
        "new_terms": []
    })
    .to_string()
}

#[tokio::test]
async fn scanner_e1_ru_chapter_presync_seeds_lemmas_via_window() {
    let (dir, ws) = temp_ws("scanner_e1_ru_chapter");
    volume::set_prepass_done(&ws, true).unwrap();
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![e1_window_payload(&[
            ("Иван", "Иван"),
            ("Ивана", "Иван"),
            ("Ивану", "Иван"),
            ("Мария", "Мария"),
            ("Марией", "Мария"),
            ("Пётр", "Пётр"),
        ])],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let raw = "Иван вошёл в дом. Мария встретила Ивана с улыбкой. Он дал письмо Ивану. \
               Анна говорила с Марией долго. Пётр стоял у двери.";
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        1,
        "one window call"
    );
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        0,
        "no algorithmic enrichment on the RU path"
    );
    assert_eq!(
        client.classification_calls.load(Ordering::SeqCst),
        0,
        "scannerless RU keeps the E1 window-only path: no classification"
    );
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "clean window seeding covers the chapter (no G8 duplicate)"
    );
    let mut names: Vec<String> = characters::load(&ws)
        .into_iter()
        .map(|c| c.jp_name)
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["Иван", "Мария", "Пётр"],
        "inflected spans collapse to one lemma entry each"
    );
    let ivan = characters::load(&ws)
        .into_iter()
        .find(|c| c.jp_name == "Иван")
        .expect("Иван seeded");
    assert_eq!(ivan.first_seen_chapter, Some(1));
    assert!(
        acc.run.tokens.total > 0,
        "window spend folds into the run total"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// R1 guardrail mock: counts `presync_delta` separately and answers it
/// with a ghost entry no scanner-chain path returns (valid fields, so
/// a reintroduced G8 call would actually seed it). `window_fails`
/// makes every `window_scan` call error.
struct G8RemovalMock {
    window_calls: AtomicU32,
    scanner_calls: AtomicU32,
    presync_calls: AtomicU32,
    classification_calls: AtomicU32,
    window_response: String,
    scanner_response: String,
    window_fails: bool,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for G8RemovalMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        let content = match schema {
            Some("window_scan") => {
                self.window_calls.fetch_add(1, Ordering::SeqCst);
                if self.window_fails {
                    return Err(crate::llm::client::LlmError::Api {
                        status: 500,
                        message: "r1 window failure".to_string(),
                    });
                }
                self.window_response.clone()
            }
            Some("scanner_delta") => {
                self.scanner_calls.fetch_add(1, Ordering::SeqCst);
                self.scanner_response.clone()
            }
            Some("presync_delta") => {
                self.presync_calls.fetch_add(1, Ordering::SeqCst);
                r#"{"new_characters":[{"name":"GhostG8","translated_name":"GhostG8","aliases":[],"register":"unknown","kind":"character","gender":"","romaji":"","honorific":"","speech_style":"","notes":"","confidence":0.9}],"new_terms":[]}"#.to_string()
            }
            Some("union_classification") => {
                self.classification_calls.fetch_add(1, Ordering::SeqCst);
                echo_classification_answers(req)
            }
            _ => "{}".to_string(),
        };
        Ok(NoToolOrchestrator::response(&content))
    }
}

/// R1 guardrail 1: scannerless RU under ChapterPreSync+literary seeds
/// solely via window extraction. The `presync_delta` ghost is the
/// accepted loss — pinned absent, never seeded.
#[tokio::test]
async fn r1_scannerless_ru_seeds_via_window_ghost_absent() {
    let (dir, ws) = temp_ws("r1_ru_window_only");
    volume::set_prepass_done(&ws, true).unwrap();
    let client = std::sync::Arc::new(G8RemovalMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        window_response: e1_window_payload(&[
            ("Иван", "Иван"),
            ("Ивана", "Иван"),
            ("Ивану", "Иван"),
            ("Мария", "Мария"),
            ("Марией", "Мария"),
            ("Пётр", "Пётр"),
        ]),
        scanner_response: "{}".to_string(),
        window_fails: false,
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    assert_eq!(
        ctx.cfg.orchestrator_mode,
        crate::model::OrchestratorMode::ChapterPreSync
    );
    assert!(
        ctx.domain_profile().is_literary(),
        "literary precondition (legacy default)"
    );
    let raw = "Иван вошёл в дом. Мария встретила Ивана с улыбкой. Он дал письмо Ивану. \
               Анна говорила с Марией долго. Пётр стоял у двери.";
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 2, raw, None).await;
    assert!(
        client.window_calls.load(Ordering::SeqCst) >= 1,
        "window extraction ran"
    );
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "R1: no G8 single-shot call in the scannerless RU path"
    );
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        0,
        "scannerless RU keeps the window-only path"
    );
    let roster = characters::load(&ws);
    let mut names: Vec<String> = roster.iter().map(|c| c.jp_name.clone()).collect();
    names.sort();
    assert_eq!(names, ["Иван", "Мария", "Пётр"]);
    for c in &roster {
        assert_eq!(c.first_seen_chapter, Some(2), "{}", c.jp_name);
    }
    assert!(
        !roster.iter().any(|c| c.jp_name == "GhostG8"),
        "accepted loss pinned: ghost only the removed G8 path could seed stays absent"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// R1 guardrail 2: JA algorithmic candidate seeds via `scanner_delta`
/// (union classification + enrichment) with translated name / kind
/// routing into the roster — zero `presync_delta` calls.
#[tokio::test]
async fn r1_ja_scanner_delta_seeds_no_presync_delta() {
    let (dir, ws) = temp_ws("r1_ja_scanner");
    volume::set_prepass_done(&ws, true).unwrap();
    let client = std::sync::Arc::new(G8RemovalMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        window_response: r#"{"entries":[]}"#.to_string(),
        scanner_response: r#"{"new_characters":[{"name":"アリステア","translated_name":"Aristea","aliases":[],"register":"unknown","kind":"character","gender":"female","romaji":"Aristea","honorific":"","speech_style":"","notes":"test note","confidence":0.9}],"new_terms":[]}"#.to_string(),
        window_fails: false,
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let raw = "アリステアが現れた。アリステアは静かに笑った。";
    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "R1: no G8 single-shot call in the JA scanner path"
    );
    assert!(
        client.scanner_calls.load(Ordering::SeqCst) >= 1,
        "algorithmic candidate was enriched via scanner_delta"
    );
    let roster = characters::load(&ws);
    let c = roster
        .iter()
        .find(|c| c.jp_name == "アリステア")
        .expect("scanner_delta seeded the JA candidate");
    assert_eq!(c.translated_name, "Aristea");
    assert_eq!(c.gender.as_deref(), Some("female"));
    assert_eq!(c.first_seen_chapter, Some(1));
    assert!(
        !glossary::load(&ws)
            .iter()
            .any(|t| t.jp_term == "アリステア"),
        "kind=character routes to the roster, not the glossary"
    );
    assert!(
        !roster.iter().any(|c| c.jp_name == "GhostG8"),
        "ghost only the removed G8 path could seed stays absent"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// R1 guardrail 3: a failing window extraction leaves the chapter
/// uncovered (`covered=false`) with zero `presync_delta` calls and
/// the partial roster retained — intentional degradation, no
/// single-shot rescue.
#[tokio::test]
async fn r1_window_failure_uncovered_no_presync_partial_roster() {
    let (dir, ws) = temp_ws("r1_window_failure");
    volume::set_prepass_done(&ws, true).unwrap();
    characters::upsert(&ws, character("ivan", "Иван", "Иван")).unwrap();
    let raw = "Иван вошёл в дом. Мария встретила Ивана с улыбкой. Пётр стоял у двери.";
    write_raw_fixture(&ws, 1, raw);
    let client = std::sync::Arc::new(G8RemovalMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        window_response: "{}".to_string(),
        scanner_response: "{}".to_string(),
        window_fails: true,
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let handle = super::presync::spawn_chapter_presync(&ctx, 1, true)
        .expect("background presync spawns with the scanner enabled");
    let outcome = handle.await.expect("background presync joins");
    assert!(
        !outcome.covered,
        "failed window leaves the chapter uncovered"
    );
    assert_eq!(
        client.presync_calls.load(Ordering::SeqCst),
        0,
        "R1: no G8 single-shot rescue after a window failure"
    );
    assert!(
        client.window_calls.load(Ordering::SeqCst) >= 1,
        "window extraction was attempted (incl. its one retry)"
    );
    let mut names: Vec<String> = characters::load(&ws)
        .into_iter()
        .map(|c| c.jp_name)
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["Иван"],
        "partial roster retained; the chapter proceeds uncovered"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// S3 end-to-end (chapter runner): the first window run persists its
/// successful hashes to VOLUME.md; an identical second run is fully
/// cached — zero new window calls.
#[tokio::test]
async fn scanner_s3_window_done_cache_persists_and_skips_second_run() {
    let (dir, ws) = temp_ws("scanner_s3_done_persist");
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![e1_window_payload(&[("Иван", "Иван")])],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let raw = "Иван вошёл в дом и сел у окна.";
    let first =
        super::presync_structured::window_scan::run_window_scan_for_chapter(&ctx, 1, raw, true)
            .await;
    assert_eq!(client.window_calls.load(Ordering::SeqCst), 1);
    assert_eq!(first.window_done[&1].len(), 1, "{first:?}");
    let data = volume::load(&ws);
    assert_eq!(
        data.window_scan_done["1"].len(),
        1,
        "successful hash persisted to VOLUME.md: {data:?}"
    );
    let second =
        super::presync_structured::window_scan::run_window_scan_for_chapter(&ctx, 1, raw, true)
            .await;
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        1,
        "second identical run makes no window call"
    );
    assert_eq!(second.windows_cached, 1);
    assert_eq!(second.calls, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scanner_e1_ru_volume_scan_seeds_before_chapter1() {
    let (dir, ws) = temp_ws("scanner_e1_ru_volume");
    write_raw_fixture(&ws, 1, "Иван вошёл в дом и сел у окна.");
    write_raw_fixture(
        &ws,
        3,
        "Анна встретила Ивана у ворот. Ольга улыбнулась другу.",
    );
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![
            e1_window_payload(&[("Иван", "Иван")]),
            e1_window_payload(&[("Ивана", "Иван"), ("Анна", "Анна"), ("Ольга", "Ольга")]),
        ],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        2,
        "one window per chapter"
    );
    assert_eq!(
        client.scanner_calls.load(Ordering::SeqCst),
        0,
        "no algorithmic enrichment on the RU path"
    );
    assert_eq!(outcome.applied, 3, "{outcome:?}");
    let roster = characters::load(&ws);
    let olga = roster
        .iter()
        .find(|c| c.jp_name == "Ольга")
        .expect("ch3 name seeded before chapter 1");
    assert_eq!(
        olga.first_seen_chapter,
        Some(3),
        "volume merge stamps the earliest chapter"
    );
    let ivan = roster
        .iter()
        .find(|c| c.jp_name == "Иван")
        .expect("merged across chapters");
    assert_eq!(ivan.first_seen_chapter, Some(1));
    assert!(
        !volume::load(&ws).prepass_done,
        "the volume scan must not set prepass_done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// P0/S3 (Q5): a mixed-script volume (ch. 1 scannerless RU, ch. 2
/// scanner-language JA) must NOT take the scannerless volume branch
/// on chapter-1 text alone — the 3-chapter sample routes it to the
/// union branch, observable via classification + scanner enrichment
/// calls the window-only path never makes. (The pure-scannerless
/// sample stays on the window-only path: see
/// `scanner_e1_ru_volume_scan_seeds_before_chapter1`.)
#[tokio::test]
async fn scanner_mixed_sample_takes_union_branch_not_window_only() {
    let (dir, ws) = temp_ws("scanner_mixed_sample_union");
    write_raw_fixture(&ws, 1, "Иван вошёл в дом и сел у окна.");
    write_raw_fixture(&ws, 2, "アリステアが来た。アリステアは笑った。");
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![r#"{"entries":[]}"#.to_string()],
        scanner_response: e1_scanner_char("アリステア"),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let mut acc = Acc::default();
    let outcome =
        super::presync_structured::scanner::maybe_run_volume_scan(&ctx, &mut acc, true).await;
    assert!(
        client.window_calls.load(Ordering::SeqCst) >= 1,
        "union step 1 (window extraction) ran: {outcome:?}"
    );
    assert!(
        client.classification_calls.load(Ordering::SeqCst) >= 1,
        "mixed sample took the union branch (classification ran): {outcome:?}"
    );
    assert!(
        client.scanner_calls.load(Ordering::SeqCst) >= 1,
        "mixed sample took the union branch (scanner enrichment ran)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// P0/S2 (Q3): a long scannerless chapter window-scans under the
/// per-chapter window cap — at most `SCANNER_CHAPTER_MAX_WINDOWS`
/// window calls, the surplus counts as `windows_deferred` (never
/// called, re-enters via the done-cache on the next run), and the
/// outcome is not failed.
#[tokio::test]
async fn scanner_chapter_window_cap_defers_surplus_windows() {
    let (dir, ws) = temp_ws("scanner_chapter_window_cap");
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![r#"{"entries":[]}"#.to_string()],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    // >20 windows worth of text: distinct sentences, ~20 chars each,
    // 6000-char windows advancing one sentence short of packed.
    let mut raw = String::new();
    for i in 0..7000 {
        raw.push_str(&format!("Предложение номер {i} было длинным. "));
    }
    let outcome =
        super::presync_structured::window_scan::run_window_scan_for_chapter(&ctx, 1, &raw, true)
            .await;
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        20,
        "window calls capped at SCANNER_CHAPTER_MAX_WINDOWS: {outcome:?}"
    );
    assert_eq!(outcome.windows, 20);
    assert!(
        outcome.windows_deferred > 0,
        "surplus windows deferred, not dropped: {outcome:?}"
    );
    assert!(!outcome.failed, "cap surplus is deferral, not failure");
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn scanner_e3_en_de_chapters_also_call_window_extraction() {
    let cases = [
        (
            "en",
            SourceLanguage::English,
            "Yesterday Mary Jane Watson arrived. Nobody saw her leave. Mary Jane Watson smiled at noon.",
            "Mary Jane Watson",
        ),
        (
            "de",
            SourceLanguage::German,
            "Er traf Hoffmann gestern am Bahnhof. Hoffmann sagte laut kein Wort. Niemand sah weg.",
            "Hoffmann",
        ),
    ];
    for (tag, source, raw, surface) in cases {
        let (dir, ws) = temp_ws(&format!("scanner_e1_regression_{tag}"));
        volume::set_prepass_done(&ws, true).unwrap();
        let client = std::sync::Arc::new(WindowQueueMock {
            window_calls: AtomicU32::new(0),
            scanner_calls: AtomicU32::new(0),
            presync_calls: AtomicU32::new(0),
            classification_calls: AtomicU32::new(0),
            classification_response: String::new(),
            window_responses: vec![r#"{"entries":[]}"#.to_string()],
            scanner_response: e1_scanner_char(surface),
        });
        let mut ctx = volume_scan_ctx(ws.clone(), client.clone());
        ctx.source_language = source;
        let mut acc = Acc::default();
        run_chapter_presync(&ctx, &mut acc, 1, raw, None).await;
        // E3 design change (was E1: never window for scanner languages):
        // the union runs window extraction first for EN/DE too; the
        // empty window payload leaves the candidate unconfirmed, the
        // echo classification accepts it, enrichment seeds it.
        assert_eq!(
            client.window_calls.load(Ordering::SeqCst),
            1,
            "{tag}: window extraction now also runs for scanner languages (E3 union)"
        );
        assert!(
            client.classification_calls.load(Ordering::SeqCst) >= 1,
            "{tag}: unconfirmed candidate went through classification"
        );
        assert!(
            client.scanner_calls.load(Ordering::SeqCst) >= 1,
            "{tag}: algorithmic scanner enrichment ran"
        );
        assert!(
            characters::load(&ws).iter().any(|c| c.jp_name == surface),
            "{tag}: scanner candidate seeded via the existing path"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn scanner_e1_kill_switch_off_makes_zero_window_calls_both_paths() {
    let (dir, ws) = temp_ws("scanner_e1_killswitch");
    let client = std::sync::Arc::new(WindowQueueMock {
        window_calls: AtomicU32::new(0),
        scanner_calls: AtomicU32::new(0),
        presync_calls: AtomicU32::new(0),
        classification_calls: AtomicU32::new(0),
        classification_response: String::new(),
        window_responses: vec![e1_window_payload(&[("Иван", "Иван")])],
        scanner_response: "{}".to_string(),
    });
    let ctx = volume_scan_ctx(ws.clone(), client.clone());
    let raw = "Иван вошёл в дом.";
    let chapter_outcome =
        super::presync_structured::window_scan::run_window_scan_for_chapter(&ctx, 1, raw, false)
            .await;
    assert_eq!(chapter_outcome.calls, 0);
    let volume_outcome = super::presync_structured::window_scan::run_window_scan_volume(
        &ctx,
        false,
        &[(1, raw.to_string())],
    )
    .await;
    assert_eq!(volume_outcome.calls, 0);
    // E3 union chapter path is gated by the same kill switch.
    let jp_raw = "鈴木花子は笑った。鈴木花子は歩いた。";
    let jp_candidates =
        crate::agents::context::entity_scan::scan_chapter(jp_raw, ctx.source_language, 1);
    let union_outcome = super::presync_structured::union_scan::run_union_scan_for_chapter(
        &ctx,
        1,
        jp_raw,
        &jp_candidates,
        false,
    )
    .await;
    assert_eq!(union_outcome.calls, 0);
    assert_eq!(
        client.window_calls.load(Ordering::SeqCst),
        0,
        "kill switch off: zero window calls on both paths"
    );
    assert_eq!(client.scanner_calls.load(Ordering::SeqCst), 0);
    assert_eq!(client.presync_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        client.classification_calls.load(Ordering::SeqCst),
        0,
        "kill switch off: zero classification calls on every path"
    );
    assert!(
        characters::load(&ws).is_empty(),
        "nothing seeded with the gate off"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Counting mock for the repair/commit tests: the translator serves the
/// bad draft first and the repaired text after; every other schema counts
/// as a non-translator (metadata) call and gets benign prose.
struct RepairMockClient {
    translator_calls: AtomicU32,
    other_calls: AtomicU32,
    bad: String,
    good: String,
}

impl RepairMockClient {
    fn response(text: &str) -> crate::llm::ChatResponse {
        crate::llm::ChatResponse {
            id: Some("repair-mock".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(text.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage::default()),
            service_tier: None,
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for RepairMockClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                let pick = if n == 0 { &self.bad } else { &self.good };
                let body = serde_json::json!({
                    "translated_text": pick,
                    "thought_process": {
                        "scene_analysis": "repair-mock",
                        "glossary_check": "repair-mock"
                    },
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(Self::response(&body.to_string()))
            }
            _ => {
                self.other_calls.fetch_add(1, Ordering::SeqCst);
                Ok(Self::response("metadata complete"))
            }
        }
    }
}

/// A clean chunk passes with no reviewer call anywhere: the first attempt
/// clears the guard, so there is no repair and no metadata turn.
#[tokio::test]
async fn parallel_worker_passes_clean_without_reviewer_call() {
    let (base, ws) = temp_ws("worker_clean");
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "unused".to_string(),
        good: "Die Nachtschwinge tanzte hoch am dunklen Himmel.".to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        review_mode: ReviewMode::GuardFallback,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: "夜鷹が暗い夜空を高く舞っていた。".to_string(),
        est_tokens: 20,
        start: Default::default(),
    };
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let context = std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language));
    let res = translate_chunk_parallel_worker(
        ctx,
        1,
        std::sync::Arc::new(chunk),
        None,
        None,
        None,
        snapshot,
        0,
        semaphore,
        context,
        std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    )
    .await;
    assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
    assert!(
        res.guard_errors.is_empty(),
        "clean chunk clears the guard: {:?}",
        res.guard_errors
    );
    assert_eq!(
        client.translator_calls.load(Ordering::SeqCst),
        1,
        "no repair attempt on a clean chunk"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        0,
        "no reviewer call on the parallel path"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Dropped paragraph + missing glossary stem → exactly one targeted
/// repair carrying the concrete error list, and the repair passes.
#[tokio::test]
async fn parallel_worker_repairs_once_on_guard_fail() {
    let (base, ws) = temp_ws("worker_repair");
    let mut locked = term("夜鷹", "Nachtschwinge");
    locked.protected = Some(true);
    glossary::upsert(&ws, locked).unwrap();
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "Ein Vogel flog hoch durch die dunkle Nacht.\n\nSie stand allein auf dem Hügel.".to_string(),
        good: "Die Nachtschwingen tanzten hoch am dunklen Himmel.\n\nSie stand allein auf dem Hügel.\n\nFern läutete eine Glocke.".to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        review_mode: ReviewMode::GuardFallback,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk { index: 0, text: "夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。\n\n彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。\n\n遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。".to_string(), est_tokens: 60, start: Default::default() };
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let context = std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language));
    let res = translate_chunk_parallel_worker(
        ctx,
        1,
        std::sync::Arc::new(chunk),
        None,
        None,
        None,
        snapshot,
        0,
        semaphore,
        context,
        std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    )
    .await;
    assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
    assert!(
        res.guard_errors.is_empty(),
        "repair clears paragraph + stem errors: {:?}",
        res.guard_errors
    );
    assert_eq!(
        client.translator_calls.load(Ordering::SeqCst),
        2,
        "exactly one targeted repair, not a re-review loop"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        0,
        "no reviewer call on the parallel path"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Request-inspecting mock for the pool span-repair tests: first
/// translator call serves the bad draft; the repair call answers with the
/// window echo when the pool sent the narrowed span window (marker
/// present), else with the full corrected text. Every repair request is
/// captured for assertions.
struct SpanWindowMockClient {
    translator_calls: AtomicU32,
    other_calls: AtomicU32,
    bad: String,
    window_reply: String,
    full_reply: String,
    repair_requests: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for SpanWindowMockClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema != Some("translation_result") {
            self.other_calls.fetch_add(1, Ordering::SeqCst);
            return Ok(RepairMockClient::response("metadata complete"));
        }
        let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
        let pick: &str = if n == 0 {
            &self.bad
        } else {
            let text = req
                .messages
                .iter()
                .filter_map(|m| m.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            let window = text.contains("FIX ONLY THIS PARA");
            self.repair_requests.lock().unwrap().push(text);
            if window {
                &self.window_reply
            } else {
                &self.full_reply
            }
        };
        let body = serde_json::json!({
            "translated_text": pick,
            "thought_process": {
                "scene_analysis": "span-window-mock",
                "glossary_check": "span-window-mock"
            },
            "pov": "",
            "new_characters": [],
            "new_terms": [],
            "continuity_notes": []
        });
        Ok(RepairMockClient::response(&body.to_string()))
    }
}

/// Run one chunk through the parallel worker with a span-window mock;
/// `locked_term` is upserted before the snapshot when given.
async fn run_pool_span_worker(
    name: &str,
    client: Arc<dyn LlmClient>,
    chunk_text: &str,
    locked_term: Option<GlossaryTerm>,
) -> ParallelChunkResult {
    let (base, ws) = temp_ws(name);
    if let Some(mut locked) = locked_term {
        locked.protected = Some(true);
        glossary::upsert(&ws, locked).unwrap();
    }
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        review_mode: ReviewMode::GuardFallback,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk {
        index: 0,
        text: chunk_text.to_string(),
        est_tokens: 60,
        start: Default::default(),
    };
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let context = std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language));
    let res = translate_chunk_parallel_worker(
        ctx,
        1,
        std::sync::Arc::new(chunk),
        None,
        None,
        None,
        snapshot,
        0,
        semaphore,
        context,
        std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    )
    .await;
    let _ = std::fs::remove_dir_all(&base);
    res
}

/// Pool-path activation: a missing-stem defect in one paragraph routes
/// through `span_repair_plan` — the repair request carries ONLY the
/// window (draft predecessor + failing source + failing draft), and the
/// spliced result is byte-identical to the full-text repair with the
/// same (clean) guard verdict.
#[tokio::test]
async fn parallel_worker_span_repair_window_parity() {
    let src: [&str; 6] = [
        "彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。",
        "遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。",
        "夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。",
        "川のせせらぎは岩の間を縫って静かに流れ、月明かりが水面を照らしていた。",
        "森の奥では梟の声が遠く近くに響き、村の人々はもう眠りについていた。",
        "夜明け前の空は深い藍色に沈み、星々は静かに瞬きを続けていた。",
    ];
    let dst_bad: [&str; 6] = [
        "Sie stand allein auf dem Hügel.",
        "Fern läutete eine Glocke.",
        "Ein Vogel flog hoch durch die dunkle Nacht.",
        "Der Bach floss ruhig zwischen Felsen im Mondlicht.",
        "Eine Eule rief im Wald, die Menschen schliefen.",
        "Der Himmel war vor der Dämmerung tiefblau.",
    ];
    let fixed_para = "Die Nachtschwinge flog hoch durch die dunkle Nacht.";
    let mut dst_good = dst_bad;
    dst_good[2] = fixed_para;
    let full_good = dst_good.join("\n\n");
    // Window the pool ships for p_idx 2: [draft prev, source failing, draft failing].
    let window_reply = format!("{}\n\n{}\n\n{}", dst_bad[1], src[2], fixed_para);
    let client = Arc::new(SpanWindowMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: dst_bad.join("\n\n"),
        window_reply,
        full_reply: full_good.clone(),
        repair_requests: std::sync::Mutex::new(Vec::new()),
    });
    let res = run_pool_span_worker(
        "worker_span_window",
        client.clone() as Arc<dyn LlmClient>,
        &src.join("\n\n"),
        Some(term("夜鷹", "Nachtschwinge")),
    )
    .await;
    assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
    assert!(
        res.guard_errors.is_empty(),
        "span repair clears the guard: {:?}",
        res.guard_errors
    );
    let out = res.out.expect("worker must produce output");
    assert_eq!(
        out.translated_text, full_good,
        "spliced window repair is byte-identical to the full-text repair"
    );
    // Guard verdict parity vs the full repair, judged directly.
    let terms = vec![term("夜鷹", "Nachtschwinge")];
    let full_errors = guard_parallel_translation(
        &terms,
        &[],
        TargetLanguage::German,
        &src.join("\n\n"),
        &full_good,
    )
    .errors;
    assert_eq!(
        res.guard_errors, full_errors,
        "pool span verdict == full-repair verdict"
    );
    assert!(
        full_errors.is_empty(),
        "full repair is clean: {full_errors:?}"
    );
    assert_eq!(client.translator_calls.load(Ordering::SeqCst), 2);
    assert_eq!(client.other_calls.load(Ordering::SeqCst), 0);
    let requests = client.repair_requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "exactly one repair call");
    let req = &requests[0];
    assert!(
        req.contains("FIX ONLY THIS PARA"),
        "repair request must carry the span window marker"
    );
    assert!(
        req.contains(dst_bad[1]),
        "window carries the draft predecessor as context"
    );
    assert!(
        !req.contains(dst_bad[0]) && !req.contains(dst_bad[5]),
        "window must NOT ship far draft paragraphs (sentinels)"
    );
    assert!(
        req.contains(dst_bad[2]),
        "window ships the failing draft paragraph as the marked block"
    );
}

/// Pool-path fallback: a defect localizing to TWO paragraphs
/// (`<b>` tags in paras 1 and 3) yields no span plan, so the pool keeps
/// the full-draft repair and still clears the guard.
#[tokio::test]
async fn parallel_worker_span_fallback_full_repair_parity() {
    let src: [&str; 6] = [
        "彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。",
        "遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。",
        "夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。",
        "川のせせらぎは岩の間を縫って静かに流れ、月明かりが水面を照らしていた。",
        "森の奥では梟の声が遠く近くに響き、村の人々はもう眠りについていた。",
        "夜明け前の空は深い藍色に沈み、星々は静かに瞬きを続けていた。",
    ];
    let dst_bad: [&str; 6] = [
        "Sie stand allein auf dem Hügel.",
        "Fern <b>läutete</b> eine Glocke.",
        "Die Nachtschwinge flog hoch durch die dunkle Nacht.",
        "Der Bach floss <b>ruhig</b> zwischen Felsen im Mondlicht.",
        "Eine Eule rief im Wald, die Menschen schliefen.",
        "Der Himmel war vor der Dämmerung tiefblau.",
    ];
    let dst_good: [&str; 6] = [
        dst_bad[0],
        "Fern läutete eine Glocke.",
        dst_bad[2],
        "Der Bach floss ruhig zwischen Felsen im Mondlicht.",
        dst_bad[4],
        dst_bad[5],
    ];
    let full_good = dst_good.join("\n\n");
    let client = Arc::new(SpanWindowMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: dst_bad.join("\n\n"),
        // No window is expected; if one were sent the mock would answer
        // with this single block and the splice would corrupt the text.
        window_reply: dst_good[1].to_string(),
        full_reply: full_good.clone(),
        repair_requests: std::sync::Mutex::new(Vec::new()),
    });
    let res = run_pool_span_worker(
        "worker_span_fallback",
        client.clone() as Arc<dyn LlmClient>,
        &src.join("\n\n"),
        Some(term("夜鷹", "Nachtschwinge")),
    )
    .await;
    assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
    assert!(
        res.guard_errors.is_empty(),
        "full repair clears the guard: {:?}",
        res.guard_errors
    );
    let out = res.out.expect("worker must produce output");
    assert_eq!(out.translated_text, full_good);
    assert_eq!(client.translator_calls.load(Ordering::SeqCst), 2);
    let requests = client.repair_requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "exactly one repair call");
    let req = &requests[0];
    assert!(
        !req.contains("FIX ONLY THIS PARA"),
        "two-paragraph defect must keep the full-draft repair"
    );
    assert!(
        req.contains(dst_bad[0]) && req.contains("<b>läutete</b>"),
        "full repair ships the whole bad draft"
    );
}

/// A3 mock: first translator call loops (repetition guard trips), the
/// retry answers clean. Prompts are captured to prove the repetition
/// feedback reached attempt 2.
struct RepetitionThenCleanClient {
    translator_calls: AtomicU32,
    prompts: std::sync::Mutex<Vec<String>>,
    clean: String,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for RepetitionThenCleanClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        if schema != Some("translation_result") {
            return Ok(RepairMockClient::response("metadata complete"));
        }
        let call = self.translator_calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.prompts.lock().unwrap().push(
            req.messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let translated = if call == 1 {
            "Sie ging noch ein Stück weiter und weiter. ".repeat(20)
        } else {
            self.clean.clone()
        };
        let body = serde_json::json!({
            "thought_process": {
                "scene_analysis": "mock",
                "glossary_check": "mock"
            },
            "translated_text": translated,
            "pov": "",
            "new_characters": [],
            "new_terms": [],
            "continuity_notes": []
        });
        Ok(RepairMockClient::response(&body.to_string()))
    }
}

/// A3: pool repetition retries with `REPETITION_RETRY_FEEDBACK` while
/// attempts remain (serial parity) instead of returning needs-review
/// after the first loop; the clean second draft passes the guard.
#[tokio::test]
async fn pool_repetition_retries_with_feedback_then_cleans() {
    let src = "彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。\n\n遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。\n\n夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。\n\n川のせせらぎは岩の間を縫って静かに流れ、月明かりが水面を照らしていた。\n\n森の奥では梟の声が遠く近くに響き、村の人々はもう眠りについていた。\n\n夜明け前の空は深い藍色に沈み、星々は静かに瞬きを続けていた。";
    let clean = "Sie stand allein auf dem Hügel.\n\nFern läutete eine Glocke.\n\nEin Vogel flog hoch durch die dunkle Nacht.\n\nDer Bach floss ruhig zwischen Felsen im Mondlicht.\n\nEine Eule rief im Wald, die Menschen schliefen.\n\nDer Himmel war vor der Dämmerung tiefblau.";
    let client = Arc::new(RepetitionThenCleanClient {
        translator_calls: AtomicU32::new(0),
        prompts: std::sync::Mutex::new(Vec::new()),
        clean: clean.to_string(),
    });
    let res = run_pool_span_worker(
        "pool_repetition_retry",
        client.clone() as Arc<dyn LlmClient>,
        src,
        None,
    )
    .await;
    assert!(res.aborted.is_none(), "worker aborted: {:?}", res.aborted);
    assert!(
        res.guard_errors.is_empty(),
        "second draft must pass the guard: {:?}",
        res.guard_errors
    );
    assert!(res.is_clean(), "clean retry result must count as clean");
    let out = res.out.expect("worker must produce output");
    assert_eq!(out.translated_text, clean);
    assert_eq!(
        client.translator_calls.load(Ordering::SeqCst),
        2,
        "repetition retries once, then succeeds"
    );
    let prompts = client.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("started repeating inside this chunk"),
        "attempt 2 must carry the repetition retry feedback"
    );
}

#[test]
fn phase3_metadata_turn_capped_at_three_rounds() {
    // Two tool batches (upserts, optional recap) plus the closing
    // tool-call-free round `run_tool_loop` needs to return Ok. The old
    // cap of 2 forgot the stop round, so the documented recap flow
    // could never finish.
    assert_eq!(metadata_tool_rounds(), 3);
    assert!(
        metadata_tool_rounds() < ORCHESTRATOR_MAX_TOOL_ROUNDS,
        "metadata turn stays well below the orchestrator budget"
    );
}

/// A model that never stops calling tools must hit the hard break after
/// exactly the budgeted number of chat rounds on the capped metadata
/// loop (round counter on the loop).
#[tokio::test]
async fn phase3_metadata_tool_loop_hard_breaks_after_budget_rounds() {
    use crate::llm::tool_loop::ToolExecutor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct AlwaysToolClient {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for AlwaysToolClient {
        async fn chat(
            &self,
            _req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(crate::llm::ChatResponse {
                id: None,
                model: None,
                service_tier: None,
                usage: None,
                choices: vec![crate::llm::Choice {
                    index: 0,
                    finish_reason: Some("tool_calls".to_string()),
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: None,
                        tool_calls: Some(vec![crate::llm::ToolCall {
                            id: "call_1".to_string(),
                            kind: "function".to_string(),
                            function: crate::llm::FunctionCall {
                                name: "upsert_glossary_term".to_string(),
                                arguments: "{}".to_string(),
                            },
                        }]),
                    },
                }],
            })
        }
    }

    struct NoopTools;
    #[async_trait::async_trait]
    impl ToolExecutor for NoopTools {
        async fn execute(&self, _name: &str, _args: &str) -> anyhow::Result<String> {
            Ok("{\"ok\":true}".to_string())
        }
    }

    let rounds = metadata_tool_rounds();
    let client = AlwaysToolClient {
        calls: AtomicUsize::new(0),
    };
    let err = match run_tool_loop(&client, ChatRequest::default(), &NoopTools, rounds).await {
        Ok(_) => panic!("never-settling tool caller must hit the hard break"),
        Err(e) => e,
    };
    assert_eq!(
        client.calls.load(Ordering::SeqCst),
        rounds,
        "hard break after exactly the budgeted number of tool rounds"
    );
    assert!(
        format!("{err:?}").contains(&format!("exceeded {rounds} rounds")),
        "hard-break error names the round cap: {err:?}"
    );
}

/// The documented metadata flow needs exactly 3 loop rounds at the
/// current budget: upsert batch, recap call, tool-call-free stop. A
/// scripted client replaying that sequence must finish Ok — with the
/// old budget of 2 it fell out of the loop as "exceeded 2 rounds".
#[tokio::test]
async fn phase3_metadata_flow_needs_third_round_to_finish() {
    use crate::llm::tool_loop::ToolExecutor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecapFlowClient {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for RecapFlowClient {
        async fn chat(
            &self,
            _req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let turn = self.calls.fetch_add(1, Ordering::SeqCst);
            let (finish_reason, content, tool_calls) = match turn {
                0 => (
                    "tool_calls",
                    None,
                    Some(vec![crate::llm::ToolCall {
                        id: "call_1".to_string(),
                        kind: "function".to_string(),
                        function: crate::llm::FunctionCall {
                            name: "upsert_glossary_term".to_string(),
                            arguments: "{}".to_string(),
                        },
                    }]),
                ),
                1 => (
                    "tool_calls",
                    None,
                    Some(vec![crate::llm::ToolCall {
                        id: "call_2".to_string(),
                        kind: "function".to_string(),
                        function: crate::llm::FunctionCall {
                            name: "update_volume_recap".to_string(),
                            arguments: "{}".to_string(),
                        },
                    }]),
                ),
                _ => ("stop", Some("done".to_string()), None),
            };
            Ok(crate::llm::ChatResponse {
                id: None,
                model: None,
                service_tier: None,
                usage: None,
                choices: vec![crate::llm::Choice {
                    index: 0,
                    finish_reason: Some(finish_reason.to_string()),
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content,
                        tool_calls,
                    },
                }],
            })
        }
    }

    struct SequenceNoopTools;
    #[async_trait::async_trait]
    impl ToolExecutor for SequenceNoopTools {
        async fn execute(&self, _name: &str, _args: &str) -> anyhow::Result<String> {
            Ok("{\"ok\":true}".to_string())
        }
    }

    let rounds = metadata_tool_rounds();
    assert_eq!(rounds, 3, "budget covers upserts + recap + stop round");
    let client = RecapFlowClient {
        calls: AtomicUsize::new(0),
    };
    let out = run_tool_loop(&client, ChatRequest::default(), &SequenceNoopTools, rounds)
        .await
        .expect("documented 3-round flow must finish Ok");
    assert_eq!(client.calls.load(Ordering::SeqCst), 3);
    assert_eq!(out.tool_calls, 2, "upsert batch + recap both executed");
}

#[test]
fn phase3_stopword_prefilter_needs_repeat_or_speech_verb() {
    let once = proper_noun_candidates("Klein walked away.");
    assert!(
        !once.iter().any(|c| c == "Klein"),
        "single sentence-initial Klein is noise: {once:?}"
    );
    let repeated = proper_noun_candidates("Klein walked away. Klein returned.");
    assert!(
        repeated.iter().any(|c| c == "Klein"),
        "repeated Klein is a name: {repeated:?}"
    );
    let said = proper_noun_candidates("Klein said hello.");
    assert!(
        said.iter().any(|c| c == "Klein"),
        "speech-verb-adjacent Klein is a name: {said:?}"
    );
    let the = proper_noun_candidates("The dog ran.");
    assert!(
        !the.iter().any(|c| c == "The"),
        "sentence-initial The is never a name: {the:?}"
    );
    let mid = proper_noun_candidates("Er traf Klein gestern.");
    assert!(
        mid.iter().any(|c| c == "Klein"),
        "mid-sentence German nouns still count: {mid:?}"
    );
    let kana = proper_noun_candidates("ヒカリは静かに微笑んだ。");
    assert!(
        kana.iter().any(|c| c == "ヒカリ"),
        "katakana behavior unchanged: {kana:?}"
    );
}

/// U9: a German source must not flood the prefilter with article-bound
/// nouns — capitalization is no name signal there. Baseline (generic
/// legacy profile on the same text): 25 candidates incl. `Der` x3.
#[test]
fn u9_german_source_no_candidate_flood() {
    use super::presync::proper_noun_candidates_for_source;
    let text = "Der Mann öffnete die Tür und sah den Garten. Die Frau kam in das Zimmer und stellte die Lampe auf den Tisch. Der Mann setzte sich an den Tisch und las das Buch. Die Frau brachte dem Kind das Brot und die Milch. Klein sagte, dass der Mann kommen solle. Er traf Klein gestern im Hof. Der Hund lag unter dem Baum und die Katze schlief in der Küche.";
    let legacy = proper_noun_candidates(text);
    assert!(
        legacy.len() >= 20 && legacy.iter().any(|c| c == "Der"),
        "legacy baseline floods: {} {legacy:?}",
        legacy.len()
    );
    let cands = proper_noun_candidates_for_source(text, SourceLanguage::German);
    assert_eq!(
        cands.len(),
        2,
        "DE profile bounds the flood to the two bare Klein hits: {cands:?}"
    );
    for banned in [
        "Der", "Die", "Das", "Mann", "Tür", "Garten", "Frau", "Zimmer", "Tisch", "Buch",
    ] {
        assert!(
            !cands.iter().any(|c| c.eq_ignore_ascii_case(banned)),
            "{banned} must never be a DE candidate: {cands:?}"
        );
    }
    assert!(
        cands.iter().any(|c| c == "Klein"),
        "bare repeated/speech-adjacent name survives: {cands:?}"
    );
}

/// U9 DE: one bare mid-sentence name is not guessed (indistinguishable
/// from a noun), but a speech-verb neighbour still identifies a speaker.
#[test]
fn u9_german_single_bare_name_needs_speech_verb() {
    use super::presync::proper_noun_candidates_for_source;
    let once = proper_noun_candidates_for_source(
        "Er traf Hoffmann gestern im Hof.",
        SourceLanguage::German,
    );
    assert!(
        !once.iter().any(|c| c == "Hoffmann"),
        "single bare DE name is not guessed: {once:?}"
    );
    let said =
        proper_noun_candidates_for_source("Hoffmann sagte gestern laut.", SourceLanguage::German);
    assert!(
        said.iter().any(|c| c == "Hoffmann"),
        "speech-adjacent DE name counts: {said:?}"
    );
    let bound = proper_noun_candidates_for_source(
        "Der Mann kam herein. Der Mann ging wieder. Er sah den Mann dort.",
        SourceLanguage::German,
    );
    assert!(
        bound.is_empty(),
        "article-bound nouns never count: {bound:?}"
    );
}

/// U9 wiring, migrated in S5: the Curator-R8 prefilter
/// (`flow::chapter::finish_chapter`) now reads the SCANNER candidate
/// source via `chunk_proper_nouns_covered_for_source`. The scanner is
/// recall-first (DE article-bound nouns stay candidates at low
/// priority), so this German chapter is NOT covered even with Klein
/// indexed — the curator is no longer skipped on junk candidates.
/// The legacy U9 profile behavior survives only where it belongs now:
/// the per-chunk metadata-turn prefilter (`..._legacy_for_source`),
/// asserted true below unchanged.
#[test]
fn u9_r8_prefilter_german_chapter_now_scanner_fed() {
    use super::presync::{
        chunk_proper_nouns_covered_for_source, chunk_proper_nouns_covered_legacy_for_source,
    };
    let text = "Der Mann öffnete die Tür und sah den Garten. Die Frau kam in das Zimmer und stellte die Lampe auf den Tisch. Der Mann setzte sich an den Tisch und las das Buch. Die Frau brachte dem Kind das Brot und die Milch. Klein sagte, dass der Mann kommen solle. Er traf Klein gestern im Hof. Der Hund lag unter dem Baum und die Katze schlief in der Küche.";
    let (base, ws) = temp_ws("u9_r8_de");
    characters::upsert(&ws, character("klein", "Klein", "Klein")).unwrap();
    assert!(
        !chunk_proper_nouns_covered_for_source(&ws, text, SourceLanguage::German),
        "S5: scanner-sourced covered keeps article-bound DE nouns as candidates"
    );
    assert!(
        chunk_proper_nouns_covered_legacy_for_source(&ws, text, SourceLanguage::German),
        "legacy DE profile (metadata-turn source): only the indexed Klein remains"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// U10 wiring: callers that know the source (`chunk_chapter_with_profile`
/// under `profile_for(resolve_for_text(..))`, as in `flow::chapter` and
/// the app callers) must not change chunks or budgets versus script
/// detection for JP/EN/DE known sources.
#[test]
fn u10_explicit_profile_chunking_matches_detection_jp_en_de() {
    use crate::agents::chunk::{chunk_chapter, chunk_chapter_with_profile};
    use crate::model::SourceLanguage;
    let ja = "古い家は通りの終わりに立っていた。雨が一晩中窓を叩いた。マルタは台所にランプを持ち込み、テーブルに置いた。\n\n\
              彼は椅子に座って本を読んだ。外では犬が吠え、風が木々を揺らした。彼女はパンを切り、熱いお茶を注いだ。";
    let en = "The old house stood at the end of the lane. Rain tapped against the windows all night. Marta carried a lamp into the kitchen and set it on the table.\n\n\
              He sat down in a chair and read a book. Outside a dog barked and the wind shook the trees. She cut the bread and poured hot tea.";
    let de = "Das alte Haus stand am Ende der Gasse. Regen trommelte die ganze Nacht gegen die Fenster. Marta trug eine Lampe in die Küche und stellte sie auf den Tisch.\n\n\
              Er setzte sich auf einen Stuhl und las ein Buch. Draußen bellte ein Hund und der Wind schüttelte die Bäume. Sie schnitt das Brot und schenkte heißen Tee ein.";
    for (label, text) in [("ja", ja), ("en", en), ("de", de)] {
        let detected = chunk_chapter(text, 25, 35);
        let code = SourceLanguage::Auto.resolve_for_text(text);
        let explicit = chunk_chapter_with_profile(text, 25, 35, &crate::model::profile_for(&code));
        assert!(
            detected.len() > 1,
            "{label}: fixture must split (code={code})"
        );
        assert_eq!(
            explicit, detected,
            "{label}: explicit profile (code={code}) must keep chunks and budgets identical to detection"
        );
    }
}

/// U9: EN and JP (incl. legacy Auto) expectations are unchanged.
#[test]
fn u9_english_japanese_and_french_profile_expectations() {
    use super::presync::proper_noun_candidates_for_source;
    let en = SourceLanguage::English;
    let repeated =
        proper_noun_candidates_for_source("Klein opened the door. Klein stepped inside.", en);
    assert!(
        repeated.iter().any(|c| c == "Klein"),
        "EN repeated: {repeated:?}"
    );
    let once = proper_noun_candidates_for_source("Klein walked away.", en);
    assert!(
        !once.iter().any(|c| c == "Klein"),
        "EN single sentence-initial is noise: {once:?}"
    );
    let the = proper_noun_candidates_for_source("The dog ran.", en);
    assert!(!the.iter().any(|c| c == "The"), "EN The never: {the:?}");
    let said = proper_noun_candidates_for_source("Klein said hello.", en);
    assert!(
        said.iter().any(|c| c == "Klein"),
        "EN speech verb: {said:?}"
    );

    for source in [SourceLanguage::Japanese, SourceLanguage::Auto] {
        let kana = proper_noun_candidates_for_source("ヒカリは静かに微笑んだ。", source);
        assert!(
            kana.iter().any(|c| c == "ヒカリ"),
            "JP katakana unchanged for {source:?}: {kana:?}"
        );
        let mid = proper_noun_candidates_for_source("Er traf Klein gestern.", source);
        assert!(
            mid.iter().any(|c| c == "Klein"),
            "JP legacy mid-sentence capital unchanged for {source:?}: {mid:?}"
        );
    }

    let fr = SourceLanguage::known(crate::model::LanguageCode::FR);
    let marie = proper_noun_candidates_for_source(
        "Marie entra dans la chambre. Marie sourit. Le chat dormait.",
        fr,
    );
    assert!(marie.iter().any(|c| c == "Marie"), "FR repeated: {marie:?}");
    assert!(
        !marie.iter().any(|c| c.eq_ignore_ascii_case("le")),
        "FR article never: {marie:?}"
    );
}

/// U9 DE: `Herr Klein` phrases stay whole; the bare word is suppressed.
#[test]
fn u9_german_title_phrase_stays_whole() {
    use super::presync::proper_noun_candidates_for_source;
    let text = "Herr Klein kam gestern. Alle grüßten Herr Klein am Tor. Er traf Klein dort.";
    let cands = proper_noun_candidates_for_source(text, SourceLanguage::German);
    assert!(
        cands.iter().any(|c| c == "Herr Klein"),
        "full DE title phrase: {cands:?}"
    );
    assert!(
        !cands.iter().any(|c| c == "Klein"),
        "bare Klein suppressed behind the title phrase: {cands:?}"
    );
}

/// U9: with a German source the coverage prefilter sees no candidates in
/// noun-only text (covered, 0 calls), where the generic legacy profile
/// floods. S5 migration: this pins the per-chunk METADATA-TURN prefilter,
/// which keeps the legacy source (`..._legacy_for_source` /
/// `..._legacy`); the scanner-sourced covered functions are pinned in
/// `u9_r8_prefilter_german_chapter_now_scanner_fed` instead.
#[test]
fn u9_german_coverage_prefilter_skips_noun_only_text() {
    use super::presync::{
        chunk_proper_nouns_covered_legacy, chunk_proper_nouns_covered_legacy_for_source,
    };
    let (base, ws) = temp_ws("u9_de_covered");
    let text = "Der Mann sah die Frau. Die Frau sah den Mann.";
    assert!(
        chunk_proper_nouns_covered_legacy_for_source(&ws, text, SourceLanguage::German),
        "DE noun-only text needs no metadata turn"
    );
    assert!(
        !chunk_proper_nouns_covered_legacy(&ws, text),
        "generic legacy profile still floods on the same text"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// S0 (Scanner A) pin, migrated in S5: script-blind TH text yields zero
/// LEGACY-profile candidates, so the legacy covered check is vacuously
/// true even on an empty roster — that pin survives on the legacy
/// (metadata-turn) source. The scanner-sourced covered check flipped
/// deliberately: `scan_th` surfaces candidates here, so on an empty
/// roster the chapter is uncovered and enrichment/G8 get their chance
/// instead of a vacuous skip.
#[test]
fn scanner_a_vacuous_covered_th_text_empty_roster() {
    use super::presync::{
        chunk_proper_nouns_covered_for_source, chunk_proper_nouns_covered_legacy_for_source,
        proper_noun_candidates_for_source,
    };
    let (base, ws) = temp_ws("scanner_a_vacuous_th");
    assert!(
        crate::agents::context::prepass::roster_is_empty(&ws),
        "precondition: empty roster"
    );
    let th = SourceLanguage::known(crate::model::LanguageCode::TH);
    let text = "สมชายเดินเข้าไปในห้องแล้วนั่งลงที่โต๊ะ เขาพูดช้าๆ ว่าวันนี้อากาศดี";
    let candidates = proper_noun_candidates_for_source(text, th);
    assert!(
        candidates.is_empty(),
        "legacy profile is script-blind for TH: {candidates:?}"
    );
    assert!(
        chunk_proper_nouns_covered_legacy_for_source(&ws, text, th),
        "legacy source: empty candidate list is vacuously covered on an empty roster"
    );
    let scanned = crate::agents::context::entity_scan::scan_chapter(text, th, 1);
    assert!(
        !scanned.is_empty(),
        "S5: the scanner surfaces TH candidates where the legacy profile saw none"
    );
    assert!(
        !chunk_proper_nouns_covered_for_source(&ws, text, th),
        "S5: scanner-sourced covered is false on an empty roster (no vacuous skip)"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn phase3_aimd_slots() {
    // Slot policy lives in `crate::agents::aimd` (unit-tested there);
    // here pin the pipeline wiring: start at the configured worker
    // ceiling, halve on provider pressure, regrow on clean streaks.
    use crate::agents::aimd::AimdLimiter;
    let limiter = AimdLimiter::new(8);
    assert_eq!(limiter.slots(), 8, "starts at parallel_workers");
    assert_eq!(limiter.on_pressure(), Some((8, 4)));
    assert_eq!(limiter.slots(), 4);
    for _ in 0..3 {
        assert_eq!(limiter.on_clean_chunk(), None);
    }
    assert_eq!(limiter.on_clean_chunk(), Some((4, 5)));
    assert_eq!(PressureKind::RateLimited429.label(), "429");
    assert_eq!(PressureKind::Stall.label(), "stall");
}

#[test]
fn phase3_span_repair_marks_failing_paragraph() {
    let draft = "Erste Zeile hier.\n\nZweite Zeile mit <b>Tag</b> drin.\n\nDritte Zeile hier.";
    let errors = vec!["remove HTML tag `<b>` from translated_text; keep Markdown only".to_string()];
    assert_eq!(
        span_repair_plan("eins\n\nzwei\n\ndrei", draft, &errors).map(|p| p.p_idx),
        Some(1)
    );
    let paras = paragraph_blocks(draft);
    assert_eq!(paras.len(), 3);
    let msg =
        crate::agents::prompts::build_span_repair_user_for_draft(&paras, 1, &errors.join("\n"));
    assert!(msg.contains("<<PARA 2/3 — FIX ONLY THIS PARA>>"), "{msg}");
    assert_eq!(msg.matches("FIX ONLY THIS PARA").count(), 1);
    assert!(msg.contains("Erste Zeile hier."), "context kept: {msg}");
    assert!(msg.contains("Dritte Zeile hier."), "context kept: {msg}");
    // Chunk-wide errors keep the full-draft repair.
    let wide = vec!["length ratio 0.50 outside 0.85-1.45: extend the translation".to_string()];
    assert_eq!(
        span_repair_plan("eins\n\nzwei", draft, &wide).map(|p| p.p_idx),
        None
    );
    // Single-paragraph drafts need no span.
    assert_eq!(
        span_repair_plan("eins", "solo", &errors).map(|p| p.p_idx),
        None
    );
    // Markers in two paragraphs: full draft.
    let split_draft = "eins zwei\n\nx\n\ndrei vier";
    let split = vec![
        "remove `eins` from translated_text".to_string(),
        "remove `drei` from translated_text".to_string(),
    ];
    assert_eq!(
        span_repair_plan("a\n\nb\n\nc", split_draft, &split).map(|p| p.p_idx),
        None
    );
    // Missing-stem errors resolve through the source paragraph.
    let src = "夜鷹が飛んだ。\n\n彼女は丘に立った。";
    let dst = "Die Nachtschwinge flog.\n\nSie stand auf dem Hügel.";
    let stem = vec![
        "missing glossary stem(s) in translated_text (inflected forms are fine): `夜鷹` → `Nachtschwinge`; use the listed rendering(s)".to_string(),
    ];
    assert_eq!(span_repair_plan(src, dst, &stem).map(|p| p.p_idx), Some(0));
}

#[test]
fn dialogue_span_plan_builds_source_neighbour_window() {
    let src = "夜鷹が飛んだ。\n\n彼女は丘に立った。\n\n風が吹いた。";
    let dst = "Die Nachtschwinge flog.\n\nSie stand auf dem Hügel.\n\nDer Wind wehte.";
    let violations = vec![audit::SpanViolation {
        p_idx: 1,
        message: "speaker uses Sie where du was established".to_string(),
        kind: audit::FindingKind::Mechanical,
    }];
    let plan = dialogue_span_plan(src, dst, &violations).unwrap();
    assert_eq!(plan.p_idx, 1);
    assert_eq!(
        plan.paras,
        vec![
            "夜鷹が飛んだ。".to_string(),
            "彼女は丘に立った。".to_string(),
            "Sie stand auf dem Hügel.".to_string(),
        ]
    );
    assert_eq!(plan.failing, 2);
    assert!(plan.finding.contains("du was established"));
    // First paragraph has no p_idx-1 neighbour.
    let first = dialogue_span_plan(
        src,
        dst,
        &[audit::SpanViolation {
            p_idx: 0,
            message: "x".to_string(),
            kind: audit::FindingKind::Mechanical,
        }],
    )
    .unwrap();
    assert_eq!(first.paras.len(), 2);
    assert_eq!(first.failing, 1);
    // Violations across paragraphs keep the full-draft fallback.
    let split = dialogue_span_plan(
        src,
        dst,
        &[
            audit::SpanViolation {
                p_idx: 0,
                message: "a".to_string(),
                kind: audit::FindingKind::Mechanical,
            },
            audit::SpanViolation {
                p_idx: 2,
                message: "b".to_string(),
                kind: audit::FindingKind::Mechanical,
            },
        ],
    );
    assert!(split.is_none());
    // Out-of-range p_idx cannot build a window.
    let oob = dialogue_span_plan(
        src,
        dst,
        &[audit::SpanViolation {
            p_idx: 9,
            message: "c".to_string(),
            kind: audit::FindingKind::Mechanical,
        }],
    );
    assert!(oob.is_none());
}

#[test]
fn pool_speaker_gate_is_register_driven_fr_flags_tu_and_en_resolves_none() {
    use super::pool::resolve_pool_speaker;
    use super::repair::guard_parallel_translation_with_speaker;

    let formal = Character {
        speech_style: Some("Register: formal".to_string()),
        ..character("marie", "マリー", "Marie")
    };
    // FR profile carries register terms (tu/vous) -> speaker resolved;
    // the former German-only gate resolved `None` here, so the FR
    // dialogue-register audit on the pool path was dead.
    let fr_speaker = resolve_pool_speaker(TargetLanguage::French, "Marie", |name| {
        if name == "Marie" {
            vec![formal.clone()]
        } else {
            Vec::new()
        }
    });
    assert!(fr_speaker.is_some(), "FR must resolve a dialogue speaker");
    // DE behaviour unchanged: register profile -> speaker resolved.
    assert!(
        resolve_pool_speaker(TargetLanguage::German, "Marie", |_| vec![formal.clone()]).is_some()
    );
    // EN/TH profiles carry no register terms -> speaker stays `None`
    // even when the POV tag names a roster character.
    assert!(
        resolve_pool_speaker(TargetLanguage::English, "Marie", |_| vec![formal.clone()]).is_none()
    );
    assert!(
        resolve_pool_speaker(TargetLanguage::Thai, "Marie", |_| vec![formal.clone()]).is_none()
    );
    assert!(
        resolve_pool_speaker(TargetLanguage::French, "  ", |_| vec![formal.clone()]).is_none(),
        "blank POV tag resolves no speaker"
    );

    // Pool guard path: formal (vous) speaker, draft addresses with tu.
    let source = "彼女は静かに立った。遠くの丘から冷たい風が吹いてきた。\n\n\
        「今すぐ行かなければならない」と彼女は言った。声は震えていた。\n\n\
        風が吹いた。";
    let draft_fr = "Elle se tenait calmement. Un vent froid soufflait depuis la colline lointaine.\n\n\
        « Tu dois partir maintenant », dit-elle. Sa voix tremblait.\n\n\
        Le vent soufflait.";
    let verdict = guard_parallel_translation_with_speaker(
        &[],
        std::slice::from_ref(&formal),
        TargetLanguage::French,
        source,
        draft_fr,
        fr_speaker.as_ref(),
    );
    assert!(
        !verdict.dialogue_violations.is_empty(),
        "tu for a vous speaker must flag on the pool path: {:?}",
        verdict.dialogue_violations
    );
    let plan = dialogue_span_plan(source, draft_fr, &verdict.dialogue_violations)
        .expect("single-paragraph dialogue violation must route to span repair");
    assert_eq!(plan.p_idx, 1);

    // EN: resolved speaker is `None`, so the register audit stays inert.
    let en_speaker =
        resolve_pool_speaker(TargetLanguage::English, "Marie", |_| vec![formal.clone()]);
    assert!(en_speaker.is_none());
    let en_verdict = guard_parallel_translation_with_speaker(
        &[],
        std::slice::from_ref(&formal),
        TargetLanguage::English,
        source,
        "She stood calmly. A cold wind blew from the distant hill.\n\n\
        \"You must leave now,\" she said. Her voice trembled.\n\n\
        The wind blew.",
        en_speaker.as_ref(),
    );
    assert!(en_verdict.dialogue_violations.is_empty());
}

#[test]
fn splice_paragraph_replaces_only_target_paragraph() {
    let draft = "Erste Zeile.\n\nZweite Zeile.\n\nDritte Zeile.";
    let out = splice_paragraph(draft, 1, "NEUE zweite Zeile.").unwrap();
    assert_eq!(out, "Erste Zeile.\n\nNEUE zweite Zeile.\n\nDritte Zeile.");
    // Uneven separators survive byte-identical around the splice.
    let gappy = "Erste Zeile.\n\n\nZweite Zeile.\n\nDritte Zeile.\n";
    let gap_out = splice_paragraph(gappy, 1, "NEU.").unwrap();
    assert_eq!(gap_out, "Erste Zeile.\n\n\nNEU.\n\nDritte Zeile.\n");
    assert!(splice_paragraph(draft, 3, "x").is_none());
}

#[test]
fn splice_span_repair_picks_fixed_window_tail() {
    let draft = "Eins.\n\nZwei.\n\nDrei.";
    // Full window echo: last block is the fixed draft paragraph.
    let window = "eins-src\n\nzwei-src\n\nZwei FIXIERT.";
    let out = splice_span_repair(draft, window, 1, 3).unwrap();
    assert_eq!(out, "Eins.\n\nZwei FIXIERT.\n\nDrei.");
    // Single-block reply is the fixed paragraph itself.
    let single = splice_span_repair(draft, "Zwei FIXIERT.", 1, 3).unwrap();
    assert_eq!(single, "Eins.\n\nZwei FIXIERT.\n\nDrei.");
    // Wrong block count is not a splice.
    assert!(splice_span_repair(draft, "a\n\nb", 1, 3).is_none());
}

/// Span-scoped repair proof: on typical guard findings the narrowed
/// window prompt costs far fewer estimated input tokens than the
/// full-draft repair prompt (and than today's all-paragraphs marked-span
/// prompt), while the spliced result reaches the same guard verdict as
/// the full-text repair. Token counts use the crate estimator
/// (`estimate_tokens`) over the repair USER messages only — the part the
/// pool controls per repair call.
#[test]
fn span_repair_plan_narrowing_saves_tokens_and_keeps_guard_verdict() {
    use super::repair::span_repair_plan;
    // Filler (source JP, draft DE) paragraph pairs, ratio-safe.
    let fillers: [(&str, &str); 10] = [
        (
            "彼女は朝の光の中で静かに目を開け、深い息を吸い込んでから、窓の外に広がる山並みをしばらく見つめていた。通りの向こうから漂うパンの匂いが、かすかに鼻をくすぐった。",
            "Sie öffnete die Augen im Morgenlicht, atmete tief durch und blickte lange zu den Bergen hinaus.",
        ),
        (
            "遠くの屋根の上では鳩が羽ばたき、通りの向こうからパン屋の香ばしい匂いが風に乗って漂ってきた。彼女はその音を聞きながら、ゆっくりと身支度を整え始めた。",
            "Auf fernen Dächern schlugen Tauben, und Brotduft zog von der Bäckerei durch die Straße.",
        ),
        (
            "机の上には昨夜のまま開きっぱなしの手紙が残っていて、彼女はそれに気づくと、静かに手を伸ばして取り上げた。インクの乾いた匂いが、静かな部屋にほのかに残っていた。",
            "Auf dem Tisch lag der Brief von gestern offen, und als sie ihn bemerkte, hob sie ihn behutsam auf.",
        ),
        (
            "部屋の中はひんやりとしていて、彼女は厚手のカーディガンを羽織り、冷えきった指先を袖口に隠すように包んだ。窓ガラスは薄く曇り、外の景色はぼんやりと滲んで見えた。",
            "Im Zimmer war es kühl, und sie zog ihre dicke Strickjacke an und verbarg die kalten Finger in den Ärmeln.",
        ),
        (
            "窓の外では細い雨が斜めに降りていて、ガラスを打つ音が、まるで遠いところで誰かが叩いているようだった。彼女は雨音を聞きながら、温かいお茶を両手で包んでいた。",
            "Draußen fiel feiner Regen schräg herab, und sein Trommeln klang wie fernes Klopfen.",
        ),
        (
            "彼女は階段をゆっくりと降りていき、磨かれた手すりに触れながら、階下から聞こえる話し声に耳を澄ませた。足音を立てないように、そっと一歩ずつ進んでいった。",
            "Langsam stieg sie die Treppe hinab, berührte das polierte Geländer und lauschte den Stimmen von unten.",
        ),
        (
            "台所では母親がスープをかき混ぜていて、湯気の向こうで振り返り、彼女に小さく微笑んでみせたのだった。彼女も微笑み返して、食卓の椅子に静かに腰を下ろした。",
            "In der Küche rührte ihre Mutter die Suppe, wandte sich durch den Dampf um und lächelte ihr kurz zu.",
        ),
        (
            "食卓の上には焼きたてのパンと果物が並び、家族の笑い声が部屋いっぱいに満ちて、朝の光に照らされていた。誰もが何気ない朝の時間を、ゆったりと満喫していた。",
            "Auf dem Tisch standen frisches Brot und Obst, und das Lachen der Familie füllte den Raum im Morgenlicht.",
        ),
        (
            "彼女は温かいスープを一口飲み込み、身体の奥にじんわりと広がる温かさに、思わず小さくため息をついた。窓の外では雨上がりの空が、薄い光の中に静かに広がっていた。",
            "Sie trank einen Schluck heiße Suppe und seufzte leise über die Wärme, die sich langsam in ihr ausbreitete.",
        ),
        (
            "外では雨もいつの間にか上がっていて、洗われた通りの石畳が朝の光を受けて静かに輝いていた。彼女は玄関の戸を開け、澄んだ空気を胸いっぱいに吸い込んだ。",
            "Draußen hatte der Regen aufgehört, und das gewaschene Pflaster der Straße glänzte still im Licht.",
        ),
    ];
    struct Fixture {
        name: &'static str,
        p_idx: usize,
        jp: &'static str,
        de_bad: &'static str,
        de_fixed: &'static str,
        terms: Vec<GlossaryTerm>,
        characters: Vec<Character>,
    }
    let fixtures = [
        Fixture {
            name: "missing-stem",
            p_idx: 2,
            jp: "夜鷹が暗い空を高く舞いながら、冷たい風に乗って遠くの森の上を滑るように進んでいき、やがて朝霧の向こうへ姿を消していった。",
            de_bad: "Ein Vogel flog hoch am dunklen Himmel und glitt im kalten Wind über den fernen Wald.",
            de_fixed: "Die Nachtschwinge flog hoch am dunklen Himmel und glitt im kalten Wind über den fernen Wald.",
            terms: vec![term("夜鷹", "Nachtschwinge")],
            characters: vec![],
        },
        Fixture {
            name: "html-tag",
            p_idx: 5,
            jp: "彼女は勇気を振り絞って、震える声で皆の前にはっきりと自分の決意を告げ、静かに深く頭を下げたのだった。",
            de_bad: "Sie fasste <b>Mut</b> und erklärte den anderen mit zitternder Stimme laut ihren Entschluss.",
            de_fixed: "Sie fasste Mut und erklärte den anderen mit zitternder Stimme laut ihren Entschluss.",
            terms: vec![],
            characters: vec![],
        },
        Fixture {
            name: "canonical-name",
            p_idx: 7,
            jp: "清水海翔は朝食の席で新聞を広げ、コーヒーを一口飲んでから、窓の外を流れる雲をぼんやりと眺めていた。",
            de_bad: "Er breitete die Zeitung am Frühstückstisch aus, trank einen Schluck Kaffee und blickte zu den Wolken hinaus.",
            de_fixed: "Kaito Shimizu breitete die Zeitung aus, trank einen Schluck Kaffee und blickte zu den Wolken hinaus.",
            terms: vec![],
            characters: vec![character("kaito", "清水海翔", "Kaito Shimizu")],
        },
        Fixture {
            name: "prompt-delimiter",
            p_idx: 1,
            jp: "玄関の扉を開けると、冷たい風が足元を撫でていき、彼女はコートの襟を立てて、通りの向こうへと歩き出した。",
            de_bad: "Sie öffnete die Haustür, kalter Wind strich um ihre Knöchel, und sie schlug den Mantelkragen hoch. <<SOURCE_JP>>",
            de_fixed: "Sie öffnete die Haustür, kalter Wind strich um ihre Knöchel, und sie schlug den Mantelkragen hoch.",
            terms: vec![],
            characters: vec![],
        },
    ];
    for fx in &fixtures {
        // 16-paragraph chunk (filler pool cycled): the window cost stays
        // constant while the full-draft prompt grows with the chunk.
        let mut src_paras: Vec<&str> = (0..16).map(|i| fillers[i % fillers.len()].0).collect();
        let mut dst_paras: Vec<&str> = (0..16).map(|i| fillers[i % fillers.len()].1).collect();
        src_paras[fx.p_idx] = fx.jp;
        dst_paras[fx.p_idx] = fx.de_bad;
        let source = src_paras.join("\n\n");
        let draft = dst_paras.join("\n\n");
        let verdict = guard_parallel_translation(
            &fx.terms,
            &fx.characters,
            TargetLanguage::German,
            &source,
            &draft,
        );
        assert!(
            !verdict.errors.is_empty(),
            "{}: fixture must trip the guard",
            fx.name
        );
        let findings = verdict.errors.join("\n");
        let plan = span_repair_plan(&source, &draft, &verdict.errors).unwrap_or_else(|| {
            panic!("{}: span plan must localize: {:?}", fx.name, verdict.errors)
        });
        assert_eq!(plan.p_idx, fx.p_idx, "{}: failing paragraph", fx.name);
        // Before: full-draft repair prompt (pool fallback today) and the
        // all-paragraphs marked-span prompt (pool generic span today).
        let before_full = crate::agents::prompts::build_repair_user_for_draft(&draft, &findings);
        let all_paras = paragraph_blocks(&draft);
        let before_span = crate::agents::prompts::build_span_repair_user_for_draft(
            &all_paras, fx.p_idx, &findings,
        );
        // After: narrowed window prompt.
        let refs: Vec<&str> = plan.paras.iter().map(String::as_str).collect();
        let after_msg = crate::agents::prompts::build_span_repair_user_for_draft(
            &refs,
            plan.failing,
            &plan.finding,
        );
        let (tok_full, tok_span_all, tok_after) = (
            crate::agents::tokenize::estimate_tokens(&before_full),
            crate::agents::tokenize::estimate_tokens(&before_span),
            crate::agents::tokenize::estimate_tokens(&after_msg),
        );
        eprintln!(
            "span-repair fixture {}: full={tok_full} all-paras-span={tok_span_all} window={tok_after} (window/full={:.2})",
            fx.name,
            tok_after as f64 / tok_full as f64
        );
        assert!(
            tok_after * 5 < tok_full * 3,
            "{}: window prompt must cost <60% of the full repair prompt ({tok_after} vs {tok_full})",
            fx.name
        );
        assert!(
            tok_after < tok_span_all,
            "{}: window must beat the all-paragraphs span prompt",
            fx.name
        );
        // Simulated model reply: the window in order with the failing
        // paragraph fixed. Splice must land byte-identical to repairing
        // the full text, and both must clear the same guard verdict.
        let mut window_blocks = plan.paras.clone();
        window_blocks[plan.failing] = fx.de_fixed.to_string();
        let window_response = window_blocks.join("\n\n");
        let spliced = splice_span_repair(&draft, &window_response, plan.p_idx, plan.paras.len())
            .unwrap_or_else(|| panic!("{}: window reply must splice", fx.name));
        let full_fixed = splice_paragraph(&draft, fx.p_idx, fx.de_fixed).unwrap();
        assert_eq!(spliced, full_fixed, "{}: splice parity", fx.name);
        let spliced_errors = guard_parallel_translation(
            &fx.terms,
            &fx.characters,
            TargetLanguage::German,
            &source,
            &spliced,
        )
        .errors;
        let full_errors = guard_parallel_translation(
            &fx.terms,
            &fx.characters,
            TargetLanguage::German,
            &source,
            &full_fixed,
        )
        .errors;
        assert_eq!(
            spliced_errors, full_errors,
            "{}: guard verdict parity span vs full repair",
            fx.name
        );
        assert!(
            spliced_errors.is_empty(),
            "{}: repaired fixture must clear the guard: {:?}",
            fx.name,
            spliced_errors
        );
    }
}

/// No single-paragraph localization (chunk-wide errors, span maps that
/// hit several paragraphs, count mismatches) keeps the full-draft repair.
#[test]
fn span_repair_plan_falls_back_when_span_map_missing() {
    use super::repair::span_repair_plan;
    // Chunk-wide ratio error.
    assert!(
        span_repair_plan(
            "eins\n\nzwei",
            "Erste Zeile hier.\n\nZweite Zeile hier.",
            &["length ratio 0.50 outside 0.85-1.45: extend".to_string()],
        )
        .is_none()
    );
    // Source surface in two source paragraphs: no unique span.
    let hard = vec![
        "hard-locked glossary term `夜鷹` must use exact rendering `Nachtschwinge` in translated_text"
            .to_string(),
    ];
    assert!(
        span_repair_plan(
            "夜鷹が飛んだ。\n\n夜鷹が舞った。",
            "Ein Vogel flog.\n\nEin Vogel tanzte.",
            &hard,
        )
        .is_none()
    );
    // Prompt delimiter in two draft paragraphs: no unique span.
    assert!(
        span_repair_plan(
            "a\n\nb",
            "Text <<SOURCE_JP>> hier.\n\nMehr <<SOURCE_JP>> Text.",
            &["remove prompt delimiter text from translated_text".to_string()],
        )
        .is_none()
    );
    // First paragraph: window has no predecessor context block.
    let stem = vec![
        "missing glossary stem(s) in translated_text (inflected forms are fine): `夜鷹` → `Nachtschwinge`; use the listed rendering(s)"
            .to_string(),
    ];
    let plan = span_repair_plan(
        "夜鷹が飛んだ。\n\n彼女は丘に立った。",
        "Ein Vogel flog.\n\nSie stand auf dem Hügel.",
        &stem,
    )
    .unwrap();
    assert_eq!(plan.p_idx, 0);
    assert_eq!(plan.paras.len(), 2);
    assert_eq!(plan.failing, 1);
}

#[test]
fn paragraph_block_ranges_match_paragraph_blocks() {
    let text = "Erste.\n\n\nZweite mit\nUmbruch.\n\nDritte.";
    let blocks = paragraph_blocks(text);
    let ranges = paragraph_block_ranges(text);
    assert_eq!(blocks.len(), ranges.len());
    for (block, (s, e)) in blocks.iter().zip(ranges.iter()) {
        assert_eq!(*block, &text[*s..*e]);
    }
}

/// Fast path: an approved chunk with no discoveries commits with zero
/// metadata LLM calls — even when an uncovered proper noun is present,
/// which the old prefilter-only gating would have spent a turn on.
#[tokio::test]
async fn parallel_commit_skips_metadata_turn_without_discoveries() {
    let (base, ws) = temp_ws("commit_fast");
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "unused".to_string(),
        good: "unused".to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig::default();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let mut acc = Acc::default();
    let wd = Watchdog::new(&cfg);
    let res = ParallelChunkResult {
        chunk: std::sync::Arc::new(Chunk {
            index: 0,
            text: "ヒカリは静かに微笑んだ。".to_string(),
            est_tokens: 12,
            start: Default::default(),
        }),
        out: Some(TranslatorOut {
            thought_process: ThoughtProcess::default(),
            translated_text: "Hikari lächelte still.".to_string(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        }),
        usage: Usage::default(),
        translator_model: ctx.models.translator.clone(),
        guard_errors: Vec::new(),
        aborted: None,
        pressure: None,
    };
    let outcome = commit_parallel_chunk(
        &ctx,
        &super::commit::ResumeBinding::from_ctx_with_source_code(
            &ctx,
            ctx.source_language.code_or_undetermined(),
        ),
        &mut acc,
        1,
        &res,
        &wd,
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, ChunkOutcome::Committed),
        "clean chunk commits"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        0,
        "zero metadata LLM calls on the fast path"
    );
    let text = translation::read_translated(&ws, 1).await;
    assert!(
        text.contains("Hikari lächelte still."),
        "approved text committed verbatim:\n{text}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Explicit need: a reported glossary term still runs the metadata turn.
#[tokio::test]
async fn parallel_commit_runs_metadata_turn_on_explicit_need() {
    let (base, ws) = temp_ws("commit_meta");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "unused".to_string(),
        good: "unused".to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    // Explicit need must turn under PerChunk; ChapterPreSync skips the
    // per-chunk turn (zero-call path, covered by should_skip test).
    let cfg = AppConfig {
        orchestrator_mode: crate::model::OrchestratorMode::PerChunk,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let mut acc = Acc::default();
    let wd = Watchdog::new(&cfg);
    let res = ParallelChunkResult {
        chunk: std::sync::Arc::new(Chunk {
            index: 0,
            text: "夜鷹が暗い夜空を高く舞っていた。".to_string(),
            est_tokens: 20,
            start: Default::default(),
        }),
        out: Some(TranslatorOut {
            thought_process: ThoughtProcess::default(),
            translated_text: "Die Nachtschwinge tanzte hoch am dunklen Himmel.".to_string(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: vec![crate::model::NewTerm {
                jp_term: "夜鷹".to_string(),
                translated_term: "Nachtschwinge".to_string(),
                category: "creature".to_string(),
                gloss: "night bird".to_string(),
                policy: None,
                forbidden_translations: Vec::new(),
                context_rule: None,
                do_not_translate: None,
            }],
            continuity_notes: Vec::new(),
        }),
        usage: Usage::default(),
        translator_model: ctx.models.translator.clone(),
        guard_errors: Vec::new(),
        aborted: None,
        pressure: None,
    };
    let outcome = commit_parallel_chunk(
        &ctx,
        &super::commit::ResumeBinding::from_ctx_with_source_code(
            &ctx,
            ctx.source_language.code_or_undetermined(),
        ),
        &mut acc,
        1,
        &res,
        &wd,
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, ChunkOutcome::Committed),
        "approved chunk commits"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        1,
        "exactly one metadata turn on explicit need"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// G11 routing decision: scanner active + ChapterPreSync applies directly;
/// kill switch off discards as before; PerChunk never routes here (the
/// metadata turn owns it — `should_skip_orchestrator_turn` is false there).
#[test]
fn g11_discovery_route_gates_on_mode_and_scanner_kill_switch() {
    use super::presync_structured::scanner::{ApprovedDiscoveryRoute, approved_discovery_route};
    use crate::model::OrchestratorMode;
    assert_eq!(
        approved_discovery_route(OrchestratorMode::ChapterPreSync, true),
        ApprovedDiscoveryRoute::ApplyDirectly
    );
    assert_eq!(
        approved_discovery_route(OrchestratorMode::ChapterPreSync, false),
        ApprovedDiscoveryRoute::Discard,
        "kill switch off: discard like before Scanner C"
    );
    assert_eq!(
        approved_discovery_route(OrchestratorMode::PerChunk, true),
        ApprovedDiscoveryRoute::Discard,
        "PerChunk unchanged: its metadata turn owns discoveries"
    );
    assert_eq!(
        approved_discovery_route(OrchestratorMode::PerChunk, false),
        ApprovedDiscoveryRoute::Discard
    );
}

/// G11 kill switch off: explicit discard — lexicon untouched, discard log,
/// and still no LLM call spent on the routing.
#[tokio::test]
async fn g11_kill_switch_off_discards_discoveries_like_before() {
    let (dir, ws) = temp_ws("g11_discard");
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "unused".to_string(),
        good: "unused".to_string(),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: AppConfig {
            orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
            ..AppConfig::default()
        },
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let out = TranslatorOut {
        new_characters: vec![crate::model::NewCharacter {
            jp_name: "ヒカリ".to_string(),
            translated_name: "Hikari".to_string(),
            gender: "female".to_string(),
            notes: "watchman".to_string(),
        }],
        new_terms: vec![crate::model::NewTerm {
            jp_term: "夜鷹".to_string(),
            translated_term: "Nachtschwinge".to_string(),
            category: "creature".to_string(),
            gloss: "night bird".to_string(),
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            do_not_translate: None,
        }],
        ..Default::default()
    };
    let report = super::presync_structured::scanner::route_and_apply_approved_discoveries(
        &ctx, 1, 0, &out, false,
    );
    assert_eq!(
        report,
        super::presync_structured::scanner::DiscoveryApplyReport::default()
    );
    assert!(
        characters::load(&ws).is_empty(),
        "kill switch off: roster untouched (discard)"
    );
    assert!(
        glossary::load(&ws).is_empty(),
        "kill switch off: glossary untouched (discard)"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        0,
        "no LLM call spent on discarded discoveries"
    );
    let mut saw_discard_log = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = ev
            && msg.contains("discovery-discard")
        {
            saw_discard_log = true;
        }
    }
    assert!(saw_discard_log, "Scanner-A discard counter log preserved");
    let _ = std::fs::remove_dir_all(&dir);
}

/// G11 scanner active: an approved chunk's discoveries land in the lexicon
/// through the zero-call commit path — no metadata LLM call, applied-counter
/// log, and re-applying dedups instead of duplicating rows.
#[tokio::test]
async fn g11_approved_chunk_discoveries_applied_without_llm_call() {
    let (base, ws) = temp_ws("g11_applied");
    std::fs::create_dir_all(&ws.vol_dir).unwrap();
    let client = Arc::new(RepairMockClient {
        translator_calls: AtomicU32::new(0),
        other_calls: AtomicU32::new(0),
        bad: "unused".to_string(),
        good: "unused".to_string(),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let mut acc = Acc::default();
    let wd = Watchdog::new(&cfg);
    let out = TranslatorOut {
        translated_text: "Die Nachtschwinge tanzte hoch am dunklen Himmel.".to_string(),
        new_characters: vec![crate::model::NewCharacter {
            jp_name: "ヒカリ".to_string(),
            translated_name: "Hikari".to_string(),
            gender: "female".to_string(),
            notes: "watchman".to_string(),
        }],
        new_terms: vec![crate::model::NewTerm {
            jp_term: "夜鷹".to_string(),
            translated_term: "Nachtschwinge".to_string(),
            category: "creature".to_string(),
            gloss: "night bird".to_string(),
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            do_not_translate: None,
        }],
        ..Default::default()
    };
    let res = ParallelChunkResult {
        chunk: std::sync::Arc::new(Chunk {
            index: 0,
            text: "夜鷹が暗い夜空を高く舞っていた。".to_string(),
            est_tokens: 20,
            start: Default::default(),
        }),
        out: Some(out.clone()),
        usage: Usage::default(),
        translator_model: ctx.models.translator.clone(),
        guard_errors: Vec::new(),
        aborted: None,
        pressure: None,
    };
    let outcome = commit_parallel_chunk(
        &ctx,
        &super::commit::ResumeBinding::from_ctx_with_source_code(
            &ctx,
            ctx.source_language.code_or_undetermined(),
        ),
        &mut acc,
        1,
        &res,
        &wd,
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, ChunkOutcome::Committed),
        "approved chunk commits"
    );
    assert_eq!(
        client.other_calls.load(Ordering::SeqCst),
        0,
        "discoveries applied with no metadata LLM call"
    );
    let roster = characters::load(&ws);
    let c = roster
        .iter()
        .find(|c| c.jp_name == "ヒカリ")
        .expect("translator character discovery in the roster");
    assert_eq!(c.translated_name, "Hikari");
    assert_eq!(c.gender.as_deref(), Some("female"));
    assert!(
        glossary::load(&ws)
            .iter()
            .any(|t| t.jp_term == "夜鷹" && t.translated_term == "Nachtschwinge"),
        "translator term discovery in the glossary"
    );
    let mut saw_applied_log = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = ev
            && msg.contains("discovery-applied")
            && msg.contains("characters=1")
            && msg.contains("terms=1")
        {
            saw_applied_log = true;
        }
    }
    assert!(
        saw_applied_log,
        "discard counter became the applied counter"
    );
    // Dedup is built into the upserts: a second apply merges, never dupes.
    let report = super::presync_structured::scanner::apply_translator_discoveries(&ctx, 1, &out);
    assert_eq!(report.characters, 1);
    assert_eq!(
        characters::load(&ws)
            .iter()
            .filter(|c| c.jp_name == "ヒカリ")
            .count(),
        1,
        "re-apply merges instead of duplicating the character"
    );
    assert_eq!(
        glossary::load(&ws)
            .iter()
            .filter(|t| t.jp_term == "夜鷹")
            .count(),
        1,
        "re-apply merges instead of duplicating the term"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// Benchmark harness, not a product path: one sleep-per-call mock, a
// 4-chunk chapter, parallel wall-clock versus a serial loop over the same
// worker + guard path.
#[tokio::test]
async fn bench_parallel_chapter_pipeline() {
    const C0: &str = "The fog over Greycastle had teeth that night. He counted the lamps along the embankment and found one dark where the nightraven perched, wings folded like a mourning coat. The watchman lifted his lantern toward the black water and waited for an answer that never came.";
    const C1: &str = "He woke to the bell of the sunken chapel and followed the sound down the stair. The steps were slick with river water, and halfway down he met Alistair carrying a caged nightraven under his cloak. The stranger pressed a finger to his lips and pointed at the drowned door.";
    const C2: &str = "The farlight on the altar burned bluer whenever the bells stopped. He shielded his eyes and read the names etched into the stone, each one a keeper who had vanished in Veyra. The flame leaned toward him as if it knew his name. He bowed his head and spoke the old vow under his breath.";
    const C3: &str = "He crossed the courtyard with the caged bird hissing softly at his side. The nightraven stared at the moon through the bars and rattled them with its beak. The keeper of the gate stepped aside and let him pass without a word.";
    const T0: &str = "Der Nebel über Greycastle hatte in jener Nacht Zähne. Er zählte die Lampen am Uferdamm und fand eine erloschen, dort wo der Nachtschwinge saß, die Flügel gefaltet wie ein Trauermantel. Der Wächter hob seine Laterne zum schwarzen Wasser und wartete auf eine Antwort, die niemals kam. Kommen Sie näher, flüsterte er, und sehen Sie selbst.";
    const T1: &str = "Er wachte zur Glocke der versunkenen Kapelle auf und folgte dem Klang die Treppe hinab. Die Stufen waren glitschig vom Flusswasser, und auf halbem Weg traf er Alistair, der einen eingesperrten Nachtschwingen unter seinem Mantel trug. Der Fremde legte einen Finger an die Lippen und deutete auf die ertrunkene Tür. Folgen Sie mir, sagte er leise, und schweigen Sie.";
    const T2_VARIANT: &str = "Das ferne Leuchten auf dem Altar brannte blauer, wann immer die Glocken schwiegen. Er schützte seine Augen und las die Namen, die in den Stein gemeißelt waren, jeder ein Hüter, der in Veyra verschwunden war. Die Flamme neigte sich ihm zu, als kennte sie seinen Namen. Bleiben Sie stehen, raunte der Priester, und rühren Sie sich nicht.";
    const T2_FIXED: &str = "Das Fernlicht auf dem Altar brannte blauer, wann immer die Glocken schwiegen. Er schützte seine Augen und las die Namen, die in den Stein gemeißelt waren, jeder ein Hüter, der in Veyra verschwunden war. Die Flamme neigte sich ihm zu, als kennte sie seinen Namen. Bleiben Sie stehen, raunte der Priester, und rühren Sie sich nicht.";
    const T3: &str = "Er durchquerte den Hof, den eingesperrten Vogel leise zischend an seiner Seite. Der Nachtschwinge starrte durch die Gitterstäbe zum Mond und rüttelte mit dem Schnabel daran. Der Torhüter trat beiseite und ließ ihn ohne ein Wort passieren. Beeilen Sie sich, sagte er, die Nacht wartet auf niemanden.";

    struct BenchSleepClient {
        schemas: std::sync::Mutex<Vec<Option<String>>>,
        attempts: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    }
    impl BenchSleepClient {
        fn new() -> Self {
            Self {
                schemas: std::sync::Mutex::new(Vec::new()),
                attempts: std::sync::Mutex::new(std::collections::HashMap::new()),
            }
        }
        fn schema_calls(&self, name: &str) -> usize {
            self.schemas
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.as_deref() == Some(name))
                .count()
        }
        fn other_calls(&self) -> usize {
            self.schemas
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.is_none())
                .count()
        }
        fn translation_for(&self, body: &str) -> &'static str {
            // Only the raw block is `<<SOURCE_JP>>` + newline; labels and
            // notes use the bare marker, so anchor on that.
            let raw = body
                .split("<<SOURCE_JP>>\n")
                .nth(1)
                .and_then(|tail| tail.split("\n<<END_SOURCE_JP>>").next())
                .unwrap_or("")
                .trim();
            let key = if raw == C0 {
                "c0"
            } else if raw == C1 {
                "c1"
            } else if raw == C2 {
                "farlight"
            } else if raw == C3 {
                "c3"
            } else {
                panic!("bench: translator request for unknown chunk: {body:?}");
            };
            let mut attempts = self.attempts.lock().unwrap();
            let n = attempts.entry(key.to_string()).or_insert(0);
            *n += 1;
            match (key, *n) {
                ("farlight", 1) => T2_VARIANT,
                ("farlight", _) => T2_FIXED,
                ("c0", _) => T0,
                ("c1", _) => T1,
                ("c3", _) => T3,
                _ => unreachable!(),
            }
        }
    }
    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for BenchSleepClient {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
            let schema_name = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.clone())
                }
                _ => None,
            };
            self.schemas.lock().unwrap().push(schema_name.clone());
            let content = match schema_name.as_deref() {
                Some("translation_result") => {
                    let body = req
                        .messages
                        .iter()
                        .filter_map(|m| m.content.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let text = self.translation_for(&body);
                    serde_json::json!({
                        "thought_process": {
                            "scene_analysis": "(bench)",
                            "glossary_check": "(bench)"
                        },
                        "translated_text": text,
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    })
                    .to_string()
                }
                Some("review_result") => {
                    serde_json::json!({ "status": "approve", "feedback": [] }).to_string()
                }
                Some("window_scan") => serde_json::json!({
                    "entries": [{
                        "span": "Alistair", "lemma": "Alistair", "kind": "character",
                        "translated_name": "Alistair", "translated_term": "Alistair",
                        "attrs": {"gender": "", "aliases": [], "honorific": "", "speech_style": "", "romaji": ""},
                        "notes": "", "gloss": "", "confidence": 0.9
                    }]
                })
                .to_string(),
                Some("union_classification") => echo_classification_answers(req),
                Some("scanner_delta") => {
                    r#"{"new_characters":[{"name":"Alistair","translated_name":"Alistair","aliases":[],"register":"unknown","kind":"character","gender":"","romaji":"","honorific":"","speech_style":"","notes":"","confidence":0.9}],"new_terms":[]}"#.to_string()
                }
                _ => "(test orchestrator: no tools)".to_string(),
            };
            Ok(crate::llm::ChatResponse {
                id: Some("bench-sleep-client".to_string()),
                model: Some("shoya/test".to_string()),
                choices: vec![crate::llm::Choice {
                    index: 0,
                    message: crate::llm::ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(crate::llm::Usage {
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    total_tokens: 2,
                    cost: 0.0,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    let (base, ws) = temp_ws("bench_parallel");
    let mut locked = term("nightraven", "Nachtschwinge");
    locked.policy = Some(crate::model::TermPolicy::HardLocked);
    glossary::upsert(&ws, locked).unwrap();
    let mut preferred = term("farlight", "Fernlicht");
    preferred.policy = Some(crate::model::TermPolicy::Preferred);
    glossary::upsert(&ws, preferred).unwrap();

    let cfg = crate::model::AppConfig {
        parallel_workers: 3,
        review_mode: ReviewMode::GuardFallback,
        orchestrator_mode: crate::model::OrchestratorMode::ChapterPreSync,
        chunk_target_tokens: 1400,
        chunk_hard_cap_tokens: 1900,
        continuity_sentences: 3,
        worker_stagger_ms: 0,
        ..Default::default()
    };
    assert_eq!(cfg.parallel_workers_clamped(), 3);

    let probe = format!("{C0}\n{C1}");
    let naive_before = probe
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| w.chars().next().is_some_and(|c| c.is_uppercase()))
        .count();
    let candidates = proper_noun_candidates(&probe);
    println!(
        "prefilter: capitalized tokens before={naive_before} candidates after={} ({candidates:?})",
        candidates.len()
    );
    assert!(
        candidates.iter().any(|c| c == "Greycastle"),
        "mid-text name kept: {candidates:?}"
    );
    assert!(
        candidates.iter().any(|c| c == "Alistair"),
        "new proper noun kept: {candidates:?}"
    );
    assert!(
        !candidates.iter().any(|c| c == "The" || c == "He"),
        "sentence-initial stopwords dropped: {candidates:?}"
    );

    let client = std::sync::Arc::new(BenchSleepClient::new());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: ClientSet::single(
            client.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::English,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };

    let texts = [C0, C1, C2, C3];
    let chunks: Vec<Chunk> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| Chunk {
            index,
            text: text.to_string(),
            est_tokens: text.len() / 4,
            start: Default::default(),
        })
        .collect();
    let raw = texts.join("\n\n");

    let mut acc = Acc::default();
    run_chapter_presync(&ctx, &mut acc, 1, &raw, None).await;
    assert_eq!(
        client.schema_calls("presync_delta"),
        0,
        "R1: G8 single-shot removed — EN chapter presync uses the scanner chain only"
    );
    assert!(
        client.schema_calls("window_scan") >= 1,
        "scanner chain window extraction ran for the uncovered chapter"
    );
    assert!(
        client.schema_calls("scanner_delta") >= 1,
        "scanner chain enrichment ran for the uncovered candidates"
    );
    assert_eq!(
        client.other_calls(),
        0,
        "no tool-loop fallback call after the structured attempt"
    );

    let wd = Watchdog::new(&ctx.cfg);
    let start_parallel = std::time::Instant::now();
    let ok = process_chapter_parallel(
        &ctx,
        1,
        &chunks,
        &mut acc,
        &wd,
        "",
        &std::collections::BTreeSet::new(),
        chunks.len(),
        std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
        None,
    )
    .await
    .unwrap();
    let wall_parallel = start_parallel.elapsed();
    assert_eq!(
        ok,
        super::commit::PoolOutcome::Drained,
        "parallel chapter run completes"
    );

    let mut parallel_retries = 0;
    let mut parallel_stem_repairs = 0;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChunkRetry { feedback, .. } = ev {
            parallel_retries += 1;
            if feedback.contains("missing glossary stem") {
                parallel_stem_repairs += 1;
            }
        }
    }
    assert_eq!(parallel_retries, 1, "exactly one repair loop");
    assert_eq!(
        parallel_stem_repairs, 1,
        "the repair is the targeted Preferred stem fix"
    );
    assert_eq!(
        client.schema_calls("translation_result"),
        5,
        "4 chunks + 1 repair"
    );
    assert_eq!(
        client.schema_calls("review_result"),
        0,
        "guard path never calls the reviewer"
    );
    assert_eq!(
        client.other_calls(),
        0,
        "no metadata-commit turn on clean chunks"
    );
    let committed = std::fs::read_to_string(ctx.ws.translated(1)).unwrap();
    assert!(
        committed.contains("Fernlicht"),
        "repaired rendering landed in the chapter"
    );
    assert!(
        committed.contains("Nachtschwingen"),
        "inflected Locked term landed as-is"
    );

    let _ = std::fs::remove_file(ctx.ws.translated(1));
    let client2 = std::sync::Arc::new(BenchSleepClient::new());
    let (tx2, mut rx2) = tokio::sync::mpsc::unbounded_channel();
    let ctx2 = PipelineCtx {
        clients: ClientSet::single(
            client2.clone() as std::sync::Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::English,
        tx: EventTx(tx2),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let mut acc2 = Acc::default();
    let wd2 = Watchdog::new(&ctx2.cfg);
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot {
        previous_translation: crate::agents::continuity::last_translated_sentences_from_text(
            "",
            ctx2.cfg.continuity_sentences,
        ),
        telemetry: None,
    }));
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let start_seq = std::time::Instant::now();
    for (pos, chunk) in chunks.iter().enumerate() {
        let prev: Option<std::sync::Arc<str>> = if pos > 0 {
            Some(std::sync::Arc::from(chunks[pos - 1].text.as_str()))
        } else {
            None
        };
        let next: Option<std::sync::Arc<str>> = chunks
            .get(pos + 1)
            .map(|c| std::sync::Arc::from(c.text.as_str()));
        let res = translate_chunk_parallel_worker(
            ctx2.clone(),
            1,
            std::sync::Arc::new(chunk.clone()),
            prev,
            next,
            None,
            snapshot.clone(),
            0,
            sem.clone(),
            std::sync::Arc::new(chapter_snapshot(&ctx2.ws, ctx2.target_language)),
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        )
        .await;
        assert!(res.aborted.is_none(), "sequential worker must not abort");
        let outcome = commit_parallel_chunk(
            &ctx2,
            &super::commit::ResumeBinding::from_ctx_with_source_code(
                &ctx2,
                ctx2.source_language.code_or_undetermined(),
            ),
            &mut acc2,
            1,
            &res,
            &wd2,
        )
        .await
        .unwrap();
        assert!(
            matches!(outcome, ChunkOutcome::Committed),
            "sequential chunk commits"
        );
    }
    let wall_seq = start_seq.elapsed();
    let mut seq_retries = 0;
    while let Ok(ev) = rx2.try_recv() {
        if let AppEvent::ChunkRetry { .. } = ev {
            seq_retries += 1;
        }
    }
    assert_eq!(seq_retries, 1, "serial loop hits the same single repair");
    assert_eq!(
        client2.schema_calls("translation_result"),
        5,
        "same 4+1 translator calls"
    );
    assert_eq!(
        client2.schema_calls("review_result"),
        0,
        "no reviewer on the serial path either"
    );
    assert_eq!(
        client2.other_calls(),
        0,
        "no orchestrator calls on the serial path"
    );

    let par_ms = wall_parallel.as_millis();
    let seq_ms = wall_seq.as_millis();
    let speedup = seq_ms as f64 / par_ms.max(1) as f64;
    println!("bench_parallel_chapter_pipeline: 4 chunks, 1000 ms/call, workers=3");
    println!("wall_parallel_ms={par_ms} wall_sequential_ms={seq_ms} speedup={speedup:.2}x");
    println!("calls parallel: translator=5 reviewer=0 orchestrator_pre_sync=1 metadata_commit=0");
    println!("calls sequential: translator=5 reviewer=0 orchestrator=0 metadata_commit=0");
    println!(
        "prefilter: before={naive_before} after={} stem_guard_repairs={parallel_stem_repairs}",
        candidates.len()
    );
    assert!(
        wall_parallel < wall_seq,
        "parallel must beat the serial loop"
    );

    let _ = std::fs::remove_dir_all(&base);
}

mod queue_tests {
    use super::super::ChapterQueue;

    #[test]
    fn drains_in_order_then_empties() {
        let q = ChapterQueue::new(vec![(1, 1), (1, 2), (1, 3)]);
        assert_eq!(q.next(), Some((1, 1)));
        assert_eq!(q.next(), Some((1, 2)));
        assert_eq!(q.next(), Some((1, 3)));
        assert_eq!(q.next(), None);
        let (running, pending) = q.snapshot();
        assert_eq!(running, None);
        assert!(pending.is_empty());
    }

    #[test]
    fn enqueue_while_running_is_picked_up_at_next_pop() {
        let q = ChapterQueue::new(vec![(1, 1)]);
        assert_eq!(q.next(), Some((1, 1)));
        assert!(q.push_back(1, 5));
        assert_eq!(q.next(), Some((1, 5)));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn push_back_dedupes_against_running_and_pending() {
        let q = ChapterQueue::new(vec![(1, 2)]);
        assert_eq!(q.next(), Some((1, 2)));
        assert!(
            !q.push_back(1, 2),
            "re-adding the running chapter is a no-op"
        );
        assert!(q.push_back(1, 4));
        assert!(!q.push_back(1, 4), "re-adding a pending chapter is a no-op");
        let (_, pending) = q.snapshot();
        assert_eq!(pending, vec![(1, 4)]);
    }

    #[test]
    fn reorder_and_sort_touch_only_pending() {
        let q = ChapterQueue::new(vec![(1, 5), (1, 3), (1, 4)]);
        assert_eq!(q.next(), Some((1, 5)));
        q.move_item_down(1, 3);
        assert_eq!(q.snapshot().1, vec![(1, 4), (1, 3)]);
        q.move_item_up(1, 3);
        assert_eq!(q.snapshot().1, vec![(1, 3), (1, 4)]);
        q.push_back(1, 1);
        q.sort_by_number();
        let (running, pending) = q.snapshot();
        assert_eq!(running, Some((1, 5)), "the head is never reordered/sorted");
        assert_eq!(pending, vec![(1, 1), (1, 3), (1, 4)]);
    }

    #[test]
    fn move_and_remove_are_identity_addressed_and_safe() {
        let q = ChapterQueue::new(vec![(1, 1), (1, 2)]);
        q.move_item_up(1, 1);
        q.move_item_down(1, 2);
        q.move_item_up(9, 9);
        assert_eq!(q.snapshot().1, vec![(1, 1), (1, 2)]);
        assert!(q.remove_item(1, 1));
        assert!(!q.remove_item(1, 9), "removing an absent item is a no-op");
        assert_eq!(q.snapshot().1, vec![(1, 2)]);
    }

    #[test]
    fn reorder_targets_by_identity_across_a_concurrent_pop() {
        let q = ChapterQueue::new(vec![(1, 2), (1, 3), (1, 4), (1, 5)]);
        assert_eq!(q.next(), Some((1, 2)));
        assert_eq!(q.next(), Some((1, 3)));
        q.move_item_up(1, 5);
        assert_eq!(q.snapshot().1, vec![(1, 5), (1, 4)]);
    }

    #[test]
    fn next_for_scopes_to_a_volume_and_advances_when_drained() {
        let q = ChapterQueue::new(vec![(1, 1), (2, 7), (1, 2)]);
        assert_eq!(q.next_for(1), Some((1, 1)));
        assert_eq!(q.next_for(1), Some((1, 2)));
        assert_eq!(q.next_for(1), None);
        assert_eq!(q.next_for(2), Some((2, 7)));
        assert_eq!(q.next_for(2), None);
    }

    #[test]
    fn seed_appends_without_duplicating() {
        let q = ChapterQueue::new(vec![(1, 1)]);
        q.seed(vec![(1, 1), (1, 2), (1, 3)]);
        assert_eq!(q.snapshot().1, vec![(1, 1), (1, 2), (1, 3)]);
    }
}

// M2 scheduler tests: bounded dispatcher, dynamic stagger, ordered commit.
#[test]
fn parallel_m2_dispatch_bound_never_holds_n_tasks() {
    assert_eq!(dispatch_bound(1), 3);
    assert_eq!(dispatch_bound(3), 5);
    assert_eq!(dispatch_bound(8), 10);
    // N=20 chunks with workers=3 stays at 5 in-flight, never 20.
    assert!(dispatch_bound(3) < 20, "bound must stay far below N");
}

#[test]
fn dispatcher_stall_guard_couples_to_stream_activity_and_off_switch() {
    let guard = Some(Duration::from_secs(5));
    // Disabled (loop_stall_secs = 0): never trips, however idle.
    assert!(!dispatcher_stall_tripped(
        None,
        Duration::from_secs(3600),
        0
    ));
    // Active translator attempt: a long but alive stream never trips the
    // dispatcher (the per-attempt watchdog owns quiet-stream stalls).
    assert!(!dispatcher_stall_tripped(
        guard,
        Duration::from_secs(3600),
        1
    ));
    assert!(!dispatcher_stall_tripped(
        guard,
        Duration::from_secs(3600),
        4
    ));
    // Idle with no attempt in flight trips exactly at the window.
    assert!(!dispatcher_stall_tripped(guard, Duration::from_secs(4), 0));
    assert!(dispatcher_stall_tripped(guard, Duration::from_secs(5), 0));
    assert!(dispatcher_stall_tripped(guard, Duration::from_secs(60), 0));
}

#[test]
fn metadata_hold_budget_bounds_an_eternal_outage() {
    // Mirrors the transport cap (`retry::MAX_INFRA_HOLDS` = 12): twelve
    // consecutive holds are allowed, the thirteenth fault surfaces.
    assert!(!metadata_hold_exhausted(0));
    assert!(!metadata_hold_exhausted(12));
    assert!(metadata_hold_exhausted(13));
    // Simulated eternal metadata hold: every turn fails with an infra
    // fault. The production loop decision (increment, then exhausted
    // check) must terminate at the limit — end state asserted by
    // counter, no sleeps involved.
    let mut hold_failures = 0u32;
    let mut turns = 0u32;
    loop {
        turns += 1;
        assert!(
            turns < 10_000,
            "metadata hold loop must terminate at the limit"
        );
        hold_failures += 1;
        if metadata_hold_exhausted(hold_failures) {
            break;
        }
    }
    assert_eq!(hold_failures, 13);
    assert_eq!(turns, 13);
}

#[test]
fn metadata_ping_budget_bounds_a_wedged_turn() {
    assert!(!metadata_ping_exhausted(0));
    assert!(!metadata_ping_exhausted(1499));
    assert!(metadata_ping_exhausted(1500));
    assert!(metadata_ping_exhausted(u32::MAX));
    // Wedged-turn simulation: the tick counter reaches the budget and
    // the loop stops pinging instead of holding the watchdog calm
    // forever (1499 pings, break on tick 1500 — production order).
    let mut ticks = 0u32;
    let mut pings = 0u32;
    loop {
        ticks += 1;
        assert!(
            ticks < 10_000,
            "wedged metadata turn must stop pinging at the budget"
        );
        if metadata_ping_exhausted(ticks) {
            break;
        }
        pings += 1;
    }
    assert_eq!(ticks, 1500);
    assert_eq!(pings, 1499);
}

#[test]
fn ping_tick_budget_bounds_wedged_ping_loops() {
    use super::attempt::{ping_tick_budget, ping_tick_budget_exhausted};
    // Budgets derive from `cfg.timeout()` at each loop's cadence:
    // coherence sweep 500 ms ticks, lookahead resolve 120 ms ticks.
    assert_eq!(
        ping_tick_budget(Duration::from_secs(120), Duration::from_millis(500)),
        240
    );
    assert_eq!(
        ping_tick_budget(Duration::from_secs(120), Duration::from_millis(120)),
        1000
    );
    assert_eq!(
        ping_tick_budget(Duration::from_millis(400), Duration::from_millis(500)),
        1
    );
    assert_eq!(
        ping_tick_budget(Duration::ZERO, Duration::from_millis(500)),
        1
    );
    assert!(!ping_tick_budget_exhausted(239, 240));
    assert!(ping_tick_budget_exhausted(240, 240));
    // Wedged-loop simulation at the lookahead cadence: pinging stops at
    // the budget instead of holding the loop watchdog calm forever.
    let max_ticks = ping_tick_budget(Duration::from_secs(12), Duration::from_millis(120));
    let mut ticks = 0u32;
    let mut pings = 0u32;
    loop {
        ticks += 1;
        assert!(ticks < 10_000, "wedged ping loop must stop at the budget");
        if ping_tick_budget_exhausted(ticks, max_ticks) {
            break;
        }
        pings += 1;
    }
    assert_eq!(ticks, 100);
    assert_eq!(pings, 99);
}

#[tokio::test]
async fn curator_join_times_out_and_aborts_a_wedged_turn() {
    use crate::agents::lexicon::lore_curator::CuratorDelta;
    let (dir, ws) = temp_ws("curator_join_timeout");
    let (mut ctx, mut rx) = audit_only_ctx(&ws);
    ctx.cfg.request_timeout_secs = 1;
    let handle: super::curator::CuratorHandle = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        Ok((CuratorDelta::default(), Usage::default()))
    });
    let abort_handle = handle.abort_handle();
    let mut acc = Acc::default();
    let started = Instant::now();
    super::curator::join_and_apply_curator(&ctx, &mut acc, handle).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(5),
        "curator join must return at its 1s cap: {elapsed:?}"
    );
    for _ in 0..200 {
        if abort_handle.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        abort_handle.is_finished(),
        "timed-out curator task must be aborted"
    );
    let mut logged = String::new();
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = event {
            logged.push_str(&msg);
            logged.push('\n');
        }
    }
    assert!(
        logged.contains("lore curator timed out"),
        "skip log missing: {logged}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn presync_join_times_out_and_foreground_covers() {
    let (dir, ws) = temp_ws("presync_join_timeout");
    let (mut ctx, mut rx) = audit_only_ctx(&ws);
    ctx.cfg.request_timeout_secs = 1;
    let handle = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        presync::PresyncOutcome {
            chapter: 7,
            spent: false,
            covered: true,
            usage: Usage::default(),
        }
    });
    let abort_handle = handle.abort_handle();
    let mut acc = Acc::default();
    let started = Instant::now();
    let covered = super::presync_structured::join_presync_outcome(&ctx, &mut acc, handle, 7).await;
    let elapsed = started.elapsed();
    assert!(
        !covered,
        "a timed-out warm-up must not cover the chapter (foreground covers it)"
    );
    assert!(
        elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(5),
        "presync join must return at its 1s cap: {elapsed:?}"
    );
    for _ in 0..200 {
        if abort_handle.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        abort_handle.is_finished(),
        "timed-out presync task must be aborted"
    );
    let mut logged = String::new();
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::Log { msg, .. } = event {
            logged.push_str(&msg);
            logged.push('\n');
        }
    }
    assert!(
        logged.contains("background pre-sync timed out"),
        "skip log missing: {logged}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dispatcher_stall_spends_chapter_retranslate_budget_before_abort() {
    // Default budget (`max_chapter_retranslates` = 2): a stalled chapter
    // gets both re-translates before the run aborts — previously the
    // dispatcher-stall path aborted with 0 retries.
    assert_eq!(
        stall_retranslate_next(false, 0, 2),
        StallRetryNext::RetryPool
    );
    assert_eq!(
        stall_retranslate_next(false, 1, 2),
        StallRetryNext::RetryPool
    );
    assert_eq!(
        stall_retranslate_next(false, 2, 2),
        StallRetryNext::AbortRun
    );
    // Zero budget aborts on the first stall, exactly as before.
    assert_eq!(
        stall_retranslate_next(false, 0, 0),
        StallRetryNext::AbortRun
    );
    // Stopped wins over any remaining budget.
    assert_eq!(stall_retranslate_next(true, 0, 2), StallRetryNext::AbortRun);
    // Simulated stall series: attempt count reaches the budget, then aborts.
    let mut stall_retries = 0u32;
    let mut pool_passes = 0u32;
    loop {
        pool_passes += 1;
        assert!(
            pool_passes < 100,
            "stall retries must terminate at the budget"
        );
        match stall_retranslate_next(false, stall_retries, 2) {
            StallRetryNext::RetryPool => stall_retries += 1,
            StallRetryNext::AbortRun => break,
        }
    }
    assert_eq!(stall_retries, 2);
    assert_eq!(
        pool_passes, 3,
        "initial pass + 2 budgeted re-translates, then abort"
    );
}

#[test]
fn model_call_ceiling_counts_clones_and_refuses_above_limit() {
    let ctl = RunControl::new();
    // Fresh control: unlimited (run start installs the configured ceiling).
    assert_eq!(ctl.model_call_limit(), None);
    assert_eq!(ctl.count_model_call(), Ok(1));
    ctl.set_model_call_limit(Some(2));
    assert_eq!(ctl.model_call_limit(), Some(2));
    assert_eq!(ctl.count_model_call(), Ok(2));
    // Clones aggregate into the same counter (pool workers / volumes).
    let clone = ctl.clone();
    assert_eq!(clone.count_model_call(), Err(2));
    assert_eq!(ctl.model_calls(), 3);
    // Unlimited never refuses.
    let free = RunControl::new();
    for _ in 0..100 {
        assert!(free.count_model_call().is_ok());
    }
    assert_eq!(free.model_calls(), 100);
}

#[test]
fn max_model_calls_missing_field_loads_as_none() {
    // Older configs without the field load as unlimited, never fail.
    let legacy: AppConfig = serde_json::from_str("{}").expect("empty config loads");
    assert_eq!(legacy.max_model_calls, None);
    let capped: AppConfig =
        serde_json::from_str(r#"{"max_model_calls":7}"#).expect("capped config loads");
    assert_eq!(capped.max_model_calls, Some(7));
    assert_eq!(AppConfig::default().max_model_calls, None);
}

struct BudgetProbeClient {
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for BudgetProbeClient {
    async fn chat(
        &self,
        _req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(crate::llm::client::LlmError::Api {
            status: 400,
            message: "probe".to_string(),
        })
    }
}

#[tokio::test]
async fn translator_attempt_refuses_calls_beyond_the_global_ceiling() {
    use super::lookahead::{TranslatorAttemptRun, TranslatorEventSink};
    let (dir, ws) = temp_ws("call_ceiling");
    let (ctx, mut rx) = audit_only_ctx(&ws);
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);
    let (input, _usage) =
        fresh_translator_input(&ctx, &snap, 1, &chunk_of("猫が眠る。"), None, None, None).await;
    let wd = Watchdog::new(&ctx.cfg);
    let sink = || TranslatorEventSink::Live {
        tx: ctx.tx.clone(),
        chapter: 1,
        chunk: 0,
        attempt: 1,
    };
    // Ceiling 0: the attempt is refused before any client call, the run
    // stops, and an Error event names the limit.
    ctx.ctl.set_model_call_limit(Some(0));
    let refused_client = BudgetProbeClient {
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let run =
        run_translator_attempt(&refused_client, &input, None, &wd, &ctx.ctl, sink(), None).await;
    assert!(matches!(run, TranslatorAttemptRun::Stalled(_)));
    assert_eq!(
        refused_client
            .calls
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "no model call may be spent beyond the ceiling"
    );
    assert!(ctx.ctl.is_stopped(), "ceiling breach stops the run");
    let mut saw_budget_error = false;
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::Error { msg, .. } = &event
            && msg.contains("max_model_calls")
        {
            saw_budget_error = true;
        }
    }
    assert!(saw_budget_error, "Error event must name the ceiling");
    // Control: no ceiling installed — the attempt reaches the client.
    let (ctx2, _rx2) = audit_only_ctx(&ws);
    let live_client = BudgetProbeClient {
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let wd2 = Watchdog::new(&ctx2.cfg);
    let run2 = run_translator_attempt(
        &live_client,
        &input,
        None,
        &wd2,
        &ctx2.ctl,
        TranslatorEventSink::Live {
            tx: ctx2.tx.clone(),
            chapter: 1,
            chunk: 0,
            attempt: 1,
        },
        None,
    )
    .await;
    assert!(matches!(run2, TranslatorAttemptRun::Finished(_)));
    assert_eq!(
        live_client.calls.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(!ctx2.ctl.is_stopped());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pool_abort_clean_committed_adopts_only_hash_verified_chunks() {
    let lang = TargetLanguage::German;
    let key = |idx: u32| translation::ChunkResumeKey {
        chunk_index: idx,
        translator_model: "model-a",
        style_fingerprint: "style-a",
        target_language: lang,
        source_code: "ja",
        effort: "",
        prompt_version: "prompt-a",
    };
    let h0 = translation::source_chunk_hash("s0", &key(0));
    let h1 = translation::source_chunk_hash("s1 edited", &key(1));
    // Chunk 0 on disk matches its source; chunk 1 was flushed against an
    // older source text; chunk 2 carries no hash (never trusted).
    let on_disk = format!(
        "<!-- honya:chunks-total 3 -->\n<!-- honya:chunk 0 -->\n{}\nt0\n<!-- honya:chunk 1 -->\n{}\nt1\n<!-- honya:chunk 2 -->\nt2",
        translation::source_hash_marker(0, &h0),
        translation::source_hash_marker(1, &h1),
    );
    let clean = clean_committed_after_pool_abort(
        &on_disk,
        &[(0, "s0"), (1, "s1"), (2, "s2")],
        &super::commit::ResumeBinding {
            translator_model: "model-a".to_string(),
            style_fingerprint: "style-a".to_string(),
            source_code: "ja".to_string(),
            effort: "",
            prompt_version: "prompt-a".to_string(),
        },
        lang,
    );
    assert_eq!(
        clean,
        BTreeSet::from([0]),
        "only the hash-matching pool-flushed chunk is adopted as clean (no double-spend, no stale trust)"
    );
}

#[test]
fn parallel_m2_parse_retry_after_secs() {
    assert_eq!(
        parse_retry_after_secs("translator rate-limited: rate limited (retry after 2s): x"),
        Some(2)
    );
    assert_eq!(
        parse_retry_after_secs("rate limited (retry after 10s): y"),
        Some(10)
    );
    assert_eq!(
        parse_retry_after_secs("translator rate-limited: stream stalled: no chunk"),
        None
    );
    assert_eq!(parse_retry_after_secs(""), None);
}

#[test]
fn parallel_m2_dynamic_stagger_from_pressure_and_retry_after() {
    // Ceiling 0 disables staggering (tests rely on this).
    assert_eq!(dynamic_dispatch_stagger_ms(0, 3, 3, 0, 2), 0);
    // Healthy: small step per position, capped at ceiling.
    assert_eq!(dynamic_dispatch_stagger_ms(400, 3, 3, 0, 0), 0);
    assert_eq!(dynamic_dispatch_stagger_ms(400, 3, 3, 0, 1), 133);
    // Under pressure: full ceiling step, capped.
    assert_eq!(dynamic_dispatch_stagger_ms(400, 1, 3, 0, 1), 400);
    assert_eq!(dynamic_dispatch_stagger_ms(400, 1, 3, 0, 2), 400);
    // Retry-After share raises the next stagger but never past ceiling.
    let with_hint = dynamic_dispatch_stagger_ms(400, 3, 3, 300, 1);
    let without_hint = dynamic_dispatch_stagger_ms(400, 3, 3, 0, 1);
    assert!(with_hint > without_hint);
    assert!(with_hint <= 400);
}

/// Concurrency-tracking mock: deterministic German output per source chunk,
/// 20 ms work so parallel tasks overlap; `max` proves the bound.
struct M2BoundedMock {
    sources: Vec<String>,
    current: std::sync::atomic::AtomicUsize,
    max: std::sync::atomic::AtomicUsize,
}

impl M2BoundedMock {
    fn response(text: &str) -> crate::llm::ChatResponse {
        crate::llm::ChatResponse {
            id: Some("m2-mock".to_string()),
            model: Some("shoya/test".to_string()),
            choices: vec![crate::llm::Choice {
                index: 0,
                message: crate::llm::ResponseMessage {
                    role: Some("assistant".to_string()),
                    content: Some(text.to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(crate::llm::Usage::default()),
            service_tier: None,
        }
    }

    fn translation_for(&self, body: &str) -> String {
        let raw = body
            .split("<<SOURCE_JP>>\n")
            .nth(1)
            .and_then(|tail| tail.split("\n<<END_SOURCE_JP>>").next())
            .unwrap_or("")
            .trim();
        for (idx, src) in self.sources.iter().enumerate() {
            if raw == src {
                return format!("Deutsche Uebersetzung Nummer {idx} mit sauberem Satzbau.");
            }
        }
        "Deutsche Uebersetzung ohne Fehler.".to_string()
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for M2BoundedMock {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let cur = self.current.fetch_add(1, Ordering::SeqCst) + 1;
                // Track peak without a lock: CAS loop keeps the max exact.
                loop {
                    let seen = self.max.load(Ordering::SeqCst);
                    if cur <= seen {
                        break;
                    }
                    if self
                        .max
                        .compare_exchange_weak(seen, cur, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        break;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                self.current.fetch_sub(1, Ordering::SeqCst);
                let body = req
                    .messages
                    .iter()
                    .filter_map(|m| m.content.as_deref())
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = self.translation_for(&body);
                let payload = serde_json::json!({
                    "translated_text": text,
                    "thought_process": "m2",
                    "pov": "",
                    "new_characters": [],
                    "new_terms": [],
                    "continuity_notes": []
                });
                Ok(Self::response(&payload.to_string()))
            }
            _ => Ok(Self::response("metadata complete")),
        }
    }
}

#[tokio::test]
async fn parallel_m2_ordered_commit_byte_identical_on_clean_runs() {
    let sources: Vec<String> = (0..6)
        .map(|i| format!("Clean source chunk {i} for ordering."))
        .collect();
    let run_once = |tag: String| {
        let sources = sources.clone();
        async move {
            let (base, ws) = temp_ws(&tag);
            let client = std::sync::Arc::new(M2BoundedMock {
                sources: sources.clone(),
                current: std::sync::atomic::AtomicUsize::new(0),
                max: std::sync::atomic::AtomicUsize::new(0),
            });
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let cfg = AppConfig {
                max_attempts: 1,
                review_mode: ReviewMode::GuardFallback,
                parallel_workers: 2,
                worker_stagger_ms: 0,
                prepass_extract: false,
                coherence_check: false,
                ..AppConfig::default()
            };
            let ctx = PipelineCtx {
                clients: ClientSet::single(client.clone() as std::sync::Arc<dyn LlmClient>),
                ws: ws.clone(),
                models: ModelSet::default(),
                cfg: cfg.clone(),
                target_language: TargetLanguage::German,
                source_language: SourceLanguage::Auto,
                tx: EventTx(tx),
                ctl: RunControl::new(),
                queue: ChapterQueue::default(),
            };
            let chunks: Vec<Chunk> = sources
                .iter()
                .enumerate()
                .map(|(index, text)| Chunk {
                    index,
                    text: text.clone(),
                    est_tokens: 8,
                    start: Default::default(),
                })
                .collect();
            let mut acc = Acc::default();
            let wd = Watchdog::new(&cfg);
            let ok = process_chapter_parallel(
                &ctx,
                1,
                &chunks,
                &mut acc,
                &wd,
                "",
                &std::collections::BTreeSet::new(),
                chunks.len(),
                std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
                None,
            )
            .await
            .unwrap();
            assert_eq!(
                ok,
                super::commit::PoolOutcome::Drained,
                "clean run commits all chunks"
            );
            // Bounded: 6 chunks with workers=2 never runs 6 at once.
            assert!(
                client.max.load(Ordering::SeqCst) <= 2,
                "peak {} must stay within workers=2",
                client.max.load(Ordering::SeqCst)
            );
            let text = translation::read_translated(&ws, 1).await;
            // Ordered: DE-0 before DE-1 ... before DE-5.
            let mut last = 0;
            for idx in 0..6 {
                let needle = format!("Deutsche Uebersetzung Nummer {idx}");
                let pos = text
                    .find(&needle)
                    .unwrap_or_else(|| panic!("missing chunk {idx}:\n{text}"));
                assert!(pos >= last, "chunk {idx} out of order");
                last = pos;
            }
            let _ = std::fs::remove_dir_all(&base);
            text
        }
    };
    let first = run_once("m2_order_a".to_string()).await;
    let second = run_once("m2_order_b".to_string()).await;
    assert_eq!(first, second, "clean runs stay byte-identical");
}

/// M4: one snapshot build serves N chunks — a single load per domain, and
/// chunk-filtered views matching the seeded fixtures.
#[test]
fn chapter_snapshot_loads_once_and_filters_match_fixtures() {
    let (base, ws) = temp_ws("m4_snapshot_once");
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    glossary::upsert(&ws, term("王都", "ราชธานี")).unwrap();
    characters::upsert(&ws, character("subaru", "スバル", "ซูบารุ")).unwrap();
    crate::workspace::style::append_note(&ws, "Use clipped action prose.").unwrap();
    std::fs::write(ws.project_md(), "# Project\nA story about a sword.").unwrap();
    volume::set_synopsis(&ws, "剣の物語", "เรื่องราวของดาบ").unwrap();
    volume::add_style_examples(
        &ws,
        vec![crate::model::StyleExample {
            jp: "彼は笑った。".into(),
            translated_text: "เขาหัวเราะออกมา".into(),
            note: None,
        }],
    )
    .unwrap();

    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);

    // Accessors match live domain reads.
    assert_eq!(
        snap.style_block(),
        &target_style_context(&ws, TargetLanguage::Thai)
    );
    assert_eq!(
        snap.project_body(),
        &crate::workspace::io::data_block::read_body(&ws.project_md())
    );
    assert_eq!(
        snap.volume_synopsis(),
        &volume::load(&ws).translated_synopsis
    );
    let live_examples = volume::load(&ws).style_examples;
    assert_eq!(snap.style_examples().len(), live_examples.len());
    for (got, want) in snap.style_examples().iter().zip(live_examples.iter()) {
        assert_eq!(got.jp, want.jp);
        assert_eq!(got.translated_text, want.translated_text);
    }
    assert_eq!(
        snap.volume_bible(),
        &volume_bible::volume_bible_text(&ws, snapshot::volume_number(&ws))
    );
    assert!(snap.style_block().contains("clipped action prose"));
    assert!(snap.project_body().contains("sword"));

    // Chunk-filtered views: only in-chunk entries, prev-carry aware.
    let in_chunk =
        snap.glossary_terms_for_chunk("スバルは聖剣を抜いた。", presync::MAX_GLOSSARY_IN_CTX);
    assert!(in_chunk.iter().any(|t| t.jp_term == "聖剣"));
    assert!(!in_chunk.iter().any(|t| t.jp_term == "王都"));
    let named = snap.characters_for_chunk("スバルは立った。", None, presync::MAX_CHARACTERS_IN_CTX);
    assert!(named.iter().any(|c| c.id == "subaru"));
    let carried = snap.characters_for_chunk(
        "彼は立った。",
        Some("スバルは笑った。"),
        presync::MAX_CHARACTERS_IN_CTX,
    );
    assert!(
        carried.iter().any(|c| c.id == "subaru"),
        "prev-chunk mention keeps the roster entry"
    );
    assert!(
        snap.character_lookup(Some("スバル"), None)
            .iter()
            .any(|c| c.id == "subaru")
    );

    // Delete every backing file: the snapshot must still serve N chunks from
    // memory alone, proving the views perform no IO.
    for path in [
        ws.glossary_md(),
        ws.characters_md(),
        ws.style_md(),
        ws.project_md(),
        ws.volume_md(),
    ] {
        std::fs::remove_file(&path).unwrap();
    }
    for chunk in [
        "スバルは聖剣を抜いた。",
        "王都は遠い。",
        "無関係なテキスト",
        "彼は立った。",
        "聖剣と王都",
    ] {
        let terms = snap.glossary_terms_for_chunk(chunk, presync::MAX_GLOSSARY_IN_CTX);
        let chars = snap.characters_for_chunk(chunk, None, presync::MAX_CHARACTERS_IN_CTX);
        if chunk.contains("聖剣") {
            assert!(terms.iter().any(|t| t.jp_term == "聖剣"));
        }
        if chunk.contains("スバル") {
            assert!(chars.iter().any(|c| c.id == "subaru"));
        }
    }
    assert!(snap.style_block().contains("clipped action prose"));
    assert!(snap.project_body().contains("sword"));

    let _ = std::fs::remove_dir_all(&base);
}

/// M4: the snapshot is immutable and `Send + Sync` — N workers share one
/// `Arc` with no lock and no interior mutability, and concurrent filtering
/// agrees with sequential filtering.
#[tokio::test]
async fn chapter_snapshot_shares_across_tasks_without_locks() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<snapshot::ChapterContextSnapshot>();

    let (base, ws) = temp_ws("m4_snapshot_share");
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    characters::upsert(&ws, character("subaru", "スバル", "ซูบารุ")).unwrap();
    let snap = std::sync::Arc::new(chapter_snapshot(&ws, TargetLanguage::Thai));
    let chunks = vec![
        "スバルは聖剣を抜いた。".to_string(),
        "王都は遠い。".to_string(),
        "彼は立った。".to_string(),
        "無関係なテキスト".to_string(),
    ];
    let mut handles = Vec::new();
    for chunk in chunks.clone() {
        let shared = snap.clone();
        handles.push(tokio::spawn(async move {
            let terms: Vec<String> = shared
                .glossary_terms_for_chunk(&chunk, presync::MAX_GLOSSARY_IN_CTX)
                .iter()
                .map(|t| t.jp_term.clone())
                .collect();
            let chars: Vec<String> = shared
                .characters_for_chunk(&chunk, None, presync::MAX_CHARACTERS_IN_CTX)
                .iter()
                .map(|c| c.id.clone())
                .collect();
            (terms, chars)
        }));
    }
    let mut concurrent = Vec::new();
    for handle in handles {
        concurrent.push(handle.await.unwrap());
    }
    for (chunk, (terms, chars)) in chunks.iter().zip(concurrent.iter()) {
        let want_terms: Vec<String> = snap
            .glossary_terms_for_chunk(chunk, presync::MAX_GLOSSARY_IN_CTX)
            .iter()
            .map(|t| t.jp_term.clone())
            .collect();
        let want_chars: Vec<String> = snap
            .characters_for_chunk(chunk, None, presync::MAX_CHARACTERS_IN_CTX)
            .iter()
            .map(|c| c.id.clone())
            .collect();
        assert_eq!(terms, &want_terms, "concurrent filter matches for {chunk}");
        assert_eq!(chars, &want_chars, "concurrent filter matches for {chunk}");
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// Inter-chapter ordered commit: chapter results finishing out of order
/// (later chapter first) must pop in queue order and never early — the
/// chapter-level reuse of the chunk pool's `pop_contiguous_ready`.
#[test]
fn inter_chapter_ordered_commit_pops_in_queue_order() {
    use std::collections::BTreeMap;
    // Positions 0,1,2 = chapters 11,12,13 in queue order.
    let mut buffered: BTreeMap<usize, u32> = BTreeMap::from([(2, 13), (1, 12)]);
    let expected = [0usize, 1, 2];
    let mut next = 0usize;
    assert!(
        pop_contiguous_ready(&mut buffered, &expected, &mut next).is_empty(),
        "no commit before the queue head finishes"
    );
    buffered.insert(0, 11);
    assert_eq!(
        pop_contiguous_ready(&mut buffered, &expected, &mut next),
        vec![11, 12, 13],
        "out-of-order finishes commit in chapter order"
    );
    assert_eq!(next, 3);
    assert!(buffered.is_empty());
}

/// Snapshot isolation under inter-chapter concurrency: a discovery filed
/// by chapter N after chapter N+1's snapshot was built must not enter
/// N+1's frozen view (a fresh snapshot does see it — the file write landed).
#[test]
fn chapter_snapshot_ignores_later_discoveries() {
    let (base, ws) = temp_ws("snapshot_discovery_isolation");
    glossary::upsert(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์")).unwrap();
    let snap = chapter_snapshot(&ws, TargetLanguage::Thai);

    // Mid-chapter discoveries from a concurrently running neighbour.
    glossary::upsert(&ws, term("魔剣", "ดาบมาร")).unwrap();
    characters::upsert(&ws, character("emilia", "エミリア", "เอมิเลียน")).unwrap();

    let text = "魔剣とエミリアと聖剣";
    let terms = snap.glossary_terms_for_chunk(text, presync::MAX_GLOSSARY_IN_CTX);
    assert!(
        terms.iter().any(|t| t.jp_term == "聖剣"),
        "seeded term stays"
    );
    assert!(
        !terms.iter().any(|t| t.jp_term == "魔剣"),
        "later discovery must not contaminate the frozen snapshot"
    );
    let chars = snap.characters_for_chunk(text, None, presync::MAX_CHARACTERS_IN_CTX);
    assert!(
        !chars.iter().any(|c| c.id == "emilia"),
        "later roster discovery must not contaminate the frozen snapshot"
    );

    let fresh = chapter_snapshot(&ws, TargetLanguage::Thai);
    assert!(
        fresh
            .glossary_terms_for_chunk(text, presync::MAX_GLOSSARY_IN_CTX)
            .iter()
            .any(|t| t.jp_term == "魔剣"),
        "a snapshot built after the discovery does see it"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// One volume-wide AIMD budget: pressure observed through any chapter's
/// handle shrinks the slots every concurrent chapter shares.
#[test]
fn shared_chapter_pool_shares_one_aimd_budget() {
    use crate::agents::pipeline::pool::SharedChapterPool;
    fn assert_send_sync_shared() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SharedChapterPool>();
    }
    assert_send_sync_shared();
    let pool = std::sync::Arc::new(SharedChapterPool::new(3));
    let neighbour = pool.clone();
    assert_eq!(pool.aimd().slots(), 3);
    assert_eq!(neighbour.semaphore().available_permits(), 3);
    let _ = neighbour.aimd().on_pressure();
    assert_eq!(
        pool.aimd().slots(),
        1,
        "pressure in one chapter halves admission for the whole window"
    );
    assert!(
        std::sync::Arc::ptr_eq(pool.aimd(), neighbour.aimd()),
        "both chapters hold the same limiter"
    );
    assert!(
        std::sync::Arc::ptr_eq(pool.semaphore(), neighbour.semaphore()),
        "both chapters hold the same admission semaphore"
    );
}

/// Nur echte Clean-Results zaehlen fuer AIMD-Regrowth: Guard-Failures,
/// Repetition/Stall-Guard-Trips, leere Needs-Review-Shells, Aborts und
/// Repair-429 (typed pressure) sind nie clean.
#[test]
fn parallel_result_is_clean_only_for_approved_clean_chunks() {
    fn result(
        out: Option<TranslatorOut>,
        guard_errors: Vec<String>,
        aborted: Option<String>,
        pressure: Option<PressureKind>,
    ) -> ParallelChunkResult {
        ParallelChunkResult {
            chunk: std::sync::Arc::new(Chunk {
                index: 0,
                text: "夜鷹が舞っていた。".to_string(),
                est_tokens: 12,
                start: Default::default(),
            }),
            out,
            usage: Usage::default(),
            translator_model: ModelSet::default().translator,
            guard_errors,
            aborted,
            pressure,
        }
    }
    fn approved() -> TranslatorOut {
        TranslatorOut {
            thought_process: ThoughtProcess::default(),
            translated_text: "Die Nachtschwinge tanzte.".to_string(),
            pov: String::new(),
            new_characters: Vec::new(),
            new_terms: Vec::new(),
            continuity_notes: Vec::new(),
        }
    }
    assert!(
        result(Some(approved()), Vec::new(), None, None).is_clean(),
        "approved + no guard findings + no pressure/abort ist clean"
    );
    assert!(
        !result(
            Some(approved()),
            vec!["missing protected term".to_string()],
            None,
            None
        )
        .is_clean(),
        "guard failure ist nicht clean"
    );
    assert!(
        !result(
            Some(approved()),
            vec!["repetition guard tripped".to_string()],
            None,
            None
        )
        .is_clean(),
        "repetition guard trip ist nicht clean"
    );
    assert!(
        !result(
            Some(approved()),
            vec!["stall watchdog tripped".to_string()],
            None,
            Some(PressureKind::Stall)
        )
        .is_clean(),
        "stall ist nicht clean"
    );
    assert!(
        !result(None, Vec::new(), None, None).is_clean(),
        "leere needs-review shell ist nicht clean"
    );
    assert!(
        !result(
            Some(approved()),
            vec!["guard repair failed".to_string()],
            Some("translator rate-limited".to_string()),
            Some(PressureKind::RateLimited429)
        )
        .is_clean(),
        "repair-429 ist nicht clean"
    );
}

/// Mock: erster Translator-Call liefert den Guard-failenden Draft, der
/// Repair-Call scheitert mit 429.
struct RepairRateLimitedClient {
    translator_calls: AtomicU32,
    bad: String,
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for RepairRateLimitedClient {
    async fn chat(
        &self,
        req: &crate::llm::ChatRequest,
    ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
        let schema = match &req.response_format {
            Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                Some(json_schema.name.as_str())
            }
            _ => None,
        };
        match schema {
            Some("translation_result") => {
                let n = self.translator_calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    let body = serde_json::json!({
                        "translated_text": self.bad,
                        "thought_process": { "scene_analysis": "repair-429-mock" },
                        "pov": "",
                        "new_characters": [],
                        "new_terms": [],
                        "continuity_notes": []
                    });
                    Ok(RepairMockClient::response(&body.to_string()))
                } else {
                    Err(crate::llm::client::LlmError::RateLimited {
                        retry_after: 0,
                        message: "repair rate limited".to_string(),
                        limit_source: None,
                        reset_after_secs: None,
                    })
                }
            }
            _ => Ok(RepairMockClient::response("metadata complete")),
        }
    }
}

/// Repair-429 setzt typed pressure am Result (statt als clean zu
/// zaehlen) und waechst den AIMD-Limiter nie.
#[tokio::test]
async fn repair_429_sets_pressure_and_never_grows_aimd() {
    use crate::agents::aimd::AimdLimiter;
    let (base, ws) = temp_ws("worker_repair_429");
    let mut locked = term("夜鷹", "Nachtschwinge");
    locked.protected = Some(true);
    glossary::upsert(&ws, locked).unwrap();
    let client = Arc::new(RepairRateLimitedClient {
        translator_calls: AtomicU32::new(0),
        bad: "Ein Vogel flog hoch durch die dunkle Nacht.\n\nSie stand allein auf dem Hügel."
            .to_string(),
    });
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let cfg = AppConfig {
        review_mode: ReviewMode::GuardFallback,
        ..AppConfig::default()
    };
    let ctx = PipelineCtx {
        clients: ClientSet::single(client.clone() as Arc<dyn LlmClient>),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let chunk = Chunk { index: 0, text: "夜鷹が暗い夜空を高く舞い、冷たい夜風が薄い雲を静かに運んでいった。\n\n彼女は丘の上に一人で立ち止まり、瞬く星々の海を静かに見上げていた。\n\n遠くの街から低い鐘の音が静かに響き渡り、窓の灯りが一つずつ瞬き始めた。".to_string(), est_tokens: 60, start: Default::default() };
    let snapshot = std::sync::Arc::new(tokio::sync::RwLock::new(ParallelSnapshot::default()));
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let context = std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language));
    let res = translate_chunk_parallel_worker(
        ctx,
        1,
        std::sync::Arc::new(chunk),
        None,
        None,
        None,
        snapshot,
        0,
        semaphore,
        context,
        std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    )
    .await;
    assert_eq!(
        res.pressure,
        Some(PressureKind::RateLimited429),
        "repair-429 muss typed pressure setzen (guard={:?}, aborted={:?})",
        res.guard_errors,
        res.aborted
    );
    assert!(!res.is_clean(), "repair-429 darf nie als clean zaehlen");
    assert!(
        client.translator_calls.load(Ordering::SeqCst) >= 2,
        "repair call muss stattgefunden haben"
    );
    // Wrapper-Semantik: nur is_clean() darf on_clean_chunk_sync fuettern.
    let limiter = AimdLimiter::new(4);
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    assert_eq!(limiter.on_pressure_sync(&sem), Some((4, 2)));
    for _ in 0..8 {
        if res.is_clean() {
            let _ = limiter.on_clean_chunk_sync(&sem);
        }
    }
    assert_eq!(
        limiter.slots(),
        2,
        "repair-429 darf slots nie wachsen lassen"
    );
    assert_eq!(sem.available_permits(), 2);
    let _ = std::fs::remove_dir_all(&base);
}

/// A4-6.1 audit/regression tests for the ordered-commit + hash-resume fix
/// (basis `9231982`, B6/B7/B10): abort-and-resume ordering, hash-verified
/// skip sets, and idempotent replay/repair.
///
/// Deliberate non-binding (OQ5): `ChunkResumeKey` binds chunk index,
/// exact source slice, translator model, transformed STYLE fingerprint
/// (the snapshot/TM Fassung, U6), source + target language, effort and
/// prompt version (`workspace/io/translation/markers.rs`). It does NOT
/// bind the volume bible, glossary/characters, continuity or POV —
/// those move constantly while a volume is learned and binding them
/// would invalidate every committed chunk on the next run. The TM key
/// is stricter (`context_version(style, bible, reference_ctx, …)`), so
/// a bible/glossary edit busts TM hits for chunks actually
/// re-dispatched, while hash-verified clean chunks stay skipped.
/// `audit_resume_hash_blind_to_bible_glossary_known_gap` pins this
/// documented decision.
mod resume_audit {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn markers_in_order(text: &str) -> Vec<u32> {
        text.lines()
            .filter_map(translation::parse_chunk_marker)
            .collect()
    }

    /// Counting abort mock modelled on `AbortSiblingMock`: per-source
    /// translator call counts prove exactly which chunks a resume
    /// re-dispatches (and which it must never re-spend on).
    struct ResumeCountingMock {
        sources: Vec<String>,
        abort_idx: Option<usize>,
        delays_ms: Vec<u64>,
        calls: Vec<AtomicUsize>,
    }

    impl ResumeCountingMock {
        fn new(sources: Vec<String>, abort_idx: Option<usize>, delays_ms: Vec<u64>) -> Self {
            let calls = sources.iter().map(|_| AtomicUsize::new(0)).collect();
            Self {
                sources,
                abort_idx,
                delays_ms,
                calls,
            }
        }

        fn source_idx(&self, req: &crate::llm::ChatRequest) -> Option<usize> {
            let body = req
                .messages
                .iter()
                .filter_map(|m| m.content.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            let raw = body
                .split("<<SOURCE_JP>>\n")
                .nth(1)
                .and_then(|tail| tail.split("\n<<END_SOURCE_JP>>").next())
                .unwrap_or("")
                .trim();
            self.sources.iter().position(|s| s == raw)
        }

        fn calls(&self) -> Vec<usize> {
            self.calls
                .iter()
                .map(|c| c.load(Ordering::SeqCst))
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl crate::llm::client::LlmClient for ResumeCountingMock {
        async fn chat(
            &self,
            req: &crate::llm::ChatRequest,
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            let schema = match &req.response_format {
                Some(crate::llm::ResponseFormat::JsonSchema { json_schema }) => {
                    Some(json_schema.name.as_str())
                }
                _ => None,
            };
            if schema != Some("translation_result") {
                return Ok(PoolMockClient::response("metadata complete"));
            }
            let idx = self.source_idx(req).unwrap_or(usize::MAX);
            if let Some(counter) = self.calls.get(idx) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
            if self.abort_idx == Some(idx) {
                return Err(crate::llm::client::LlmError::RateLimited {
                    retry_after: 0,
                    message: "mock limit".to_string(),
                    limit_source: None,
                    reset_after_secs: None,
                });
            }
            let delay = self.delays_ms.get(idx).copied().unwrap_or(0);
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            let payload = serde_json::json!({
                "translated_text": format!("Deutsche Uebersetzung Nummer {idx} mit sauberem Satzbau."),
                "thought_process": "resume-audit",
                "pov": "",
                "new_characters": [],
                "new_terms": [],
                "continuity_notes": []
            });
            Ok(PoolMockClient::response(&payload.to_string()))
        }

        async fn chat_stream(
            &self,
            req: &crate::llm::ChatRequest,
            _on_delta: &mut (dyn for<'a> FnMut(crate::llm::StreamDelta<'a>) + Send),
        ) -> crate::llm::client::Result<crate::llm::ChatResponse> {
            self.chat(req).await
        }
    }

    fn audit_ctx(ws: &Workspace, client: Arc<dyn LlmClient>) -> PipelineCtx {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        PipelineCtx {
            clients: ClientSet::single(client),
            ws: ws.clone(),
            models: ModelSet::default(),
            cfg: AppConfig {
                max_attempts: 1,
                review_mode: ReviewMode::GuardFallback,
                parallel_workers: 2,
                worker_stagger_ms: 0,
                prepass_extract: false,
                coherence_check: false,
                ..AppConfig::default()
            },
            target_language: TargetLanguage::German,
            source_language: SourceLanguage::Auto,
            tx: EventTx(tx),
            ctl: RunControl::new(),
            queue: ChapterQueue::default(),
        }
    }

    fn audit_chunks(sources: &[String]) -> Vec<Chunk> {
        sources
            .iter()
            .enumerate()
            .map(|(index, text)| Chunk {
                index,
                text: text.clone(),
                est_tokens: 8,
                start: Default::default(),
            })
            .collect()
    }

    async fn run_pool(
        ctx: &PipelineCtx,
        chunks: &[Chunk],
        existing: &str,
        clean: &BTreeSet<u32>,
    ) -> super::super::commit::PoolOutcome {
        let mut acc = Acc::default();
        let wd = Watchdog::new(&ctx.cfg);
        process_chapter_parallel(
            ctx,
            1,
            chunks,
            &mut acc,
            &wd,
            existing,
            clean,
            chunks.len(),
            std::sync::Arc::new(chapter_snapshot(&ctx.ws, ctx.target_language)),
            None,
        )
        .await
        .unwrap()
    }

    fn hash_verified(ws: &Workspace, on_disk: &str, sources: &[String]) -> BTreeSet<u32> {
        let tuples: Vec<(u32, &str)> = sources
            .iter()
            .enumerate()
            .map(|(i, s)| (i as u32, s.as_str()))
            .collect();
        let prompt_version = super::super::commit::resume_prompt_version(
            TargetLanguage::German,
            SourceLanguage::Auto,
            crate::model::DomainProfile::Literary,
        );
        translation::hash_verified_clean_indices(
            on_disk,
            &tuples,
            &super::super::commit::translator_model_id(
                &crate::model::ModelSet::default().translator,
            ),
            &super::super::commit::resume_style_fingerprint(ws, TargetLanguage::German),
            TargetLanguage::German,
            &super::super::commit::resume_source_code_for_code(
                SourceLanguage::Auto.code_or_undetermined(),
            ),
            super::super::commit::resume_effort(&crate::model::ModelSet::default().translator),
            &prompt_version,
        )
    }

    /// Abort on chunk 0 with slower siblings and one chunk beyond the
    /// dispatch bound that is never spawned: the drain must land every
    /// position exactly once, in index order — finished siblings kept,
    /// the aborted and the never-started chunks as review shells.
    #[tokio::test]
    async fn audit_abort_remainder_shells_stay_in_index_order() {
        let (base, ws) = temp_ws("audit_abort_remainder");
        let sources: Vec<String> = (0..5)
            .map(|i| format!("Clean source chunk {i} for ordering."))
            .collect();
        let client = Arc::new(ResumeCountingMock::new(
            sources.clone(),
            Some(0),
            vec![0, 150, 150, 150, 150],
        ));
        let ctx = audit_ctx(&ws, client.clone() as Arc<dyn LlmClient>);
        let chunks = audit_chunks(&sources);
        let outcome = run_pool(&ctx, &chunks, "", &BTreeSet::new()).await;
        assert!(
            matches!(&outcome, super::super::commit::PoolOutcome::Aborted { reason } if reason.contains("rate-limited")),
            "abort must surface as controlled chapter abort: {outcome:?}"
        );
        let text = translation::read_translated(&ws, 1).await;
        assert_eq!(
            markers_in_order(&text),
            vec![0, 1, 2, 3, 4],
            "every remainder position lands exactly once, in index order:\n{text}"
        );
        for i in 1..=3usize {
            let needle = format!("Deutsche Uebersetzung Nummer {i} ");
            assert_eq!(
                text.matches(&needle).count(),
                1,
                "finished sibling {i} must not be lost or duplicated:\n{text}"
            );
        }
        let pos = |i: usize| {
            text.find(&format!("Deutsche Uebersetzung Nummer {i} "))
                .unwrap()
        };
        assert!(
            pos(1) < pos(2) && pos(2) < pos(3),
            "siblings in order:\n{text}"
        );
        assert!(
            !text.contains("Deutsche Uebersetzung Nummer 4"),
            "never-spawned chunk 4 must be an empty shell, not phantom text:\n{text}"
        );
        assert_eq!(
            translation::review_needed_chunk_indices_in(&text),
            BTreeSet::from([0, 4]),
            "aborted chunk 0 and never-started chunk 4 stay visible shells:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Full abort → resume → repeat sequence: phase 1 aborts chunk 1
    /// (siblings 0/2 commit), phase 2 must re-dispatch only chunk 1 and
    /// replace its shell in place, phase 3 repeats the resume and must
    /// spend zero translator calls with a byte-identical file.
    #[tokio::test]
    async fn audit_abort_then_resume_recovers_without_loss_or_duplicates() {
        let (base, ws) = temp_ws("audit_abort_resume");
        let sources: Vec<String> = (0..3)
            .map(|i| format!("Clean source chunk {i} for ordering."))
            .collect();
        let chunks = audit_chunks(&sources);

        // Phase 1: worker abort on chunk 1, siblings finish cleanly.
        let aborting = Arc::new(ResumeCountingMock::new(
            sources.clone(),
            Some(1),
            vec![80, 0, 80],
        ));
        let ctx1 = audit_ctx(&ws, aborting as Arc<dyn LlmClient>);
        let outcome1 = run_pool(&ctx1, &chunks, "", &BTreeSet::new()).await;
        assert!(
            matches!(&outcome1, super::super::commit::PoolOutcome::Aborted { .. }),
            "phase 1 must abort in a controlled way: {outcome1:?}"
        );
        let on_disk = translation::read_translated(&ws, 1).await;
        assert_eq!(
            markers_in_order(&on_disk),
            vec![0, 1, 2],
            "phase 1:\n{on_disk}"
        );
        assert_eq!(
            translation::review_needed_chunk_indices_in(&on_disk),
            BTreeSet::from([1]),
            "phase 1 shell sits at the aborted chunk:\n{on_disk}"
        );
        let clean = hash_verified(&ws, &on_disk, &sources);
        assert_eq!(
            clean,
            BTreeSet::from([0, 2]),
            "resume adopts only the hash-verified siblings"
        );

        // Phase 2: clean resume re-dispatches exactly the shell chunk.
        let clean_run = Arc::new(ResumeCountingMock::new(
            sources.clone(),
            None,
            vec![0, 0, 0],
        ));
        let ctx2 = audit_ctx(&ws, clean_run.clone() as Arc<dyn LlmClient>);
        let outcome2 = run_pool(&ctx2, &chunks, &on_disk, &clean).await;
        assert_eq!(outcome2, super::super::commit::PoolOutcome::Drained);
        assert_eq!(
            clean_run.calls(),
            vec![0, 1, 0],
            "resume must re-spend only on the shell chunk (no double-spend)"
        );
        let resumed = translation::read_translated(&ws, 1).await;
        assert_eq!(
            markers_in_order(&resumed),
            vec![0, 1, 2],
            "phase 2:\n{resumed}"
        );
        assert!(
            !resumed.contains(translation::REVIEW_NEEDED_MARKER),
            "repaired shell must not leave a stale review flag:\n{resumed}"
        );
        for i in 0..3usize {
            assert_eq!(
                resumed
                    .matches(&format!("Deutsche Uebersetzung Nummer {i} "))
                    .count(),
                1,
                "chunk {i} exactly once after resume:\n{resumed}"
            );
        }
        let pos = |i: usize| {
            resumed
                .find(&format!("Deutsche Uebersetzung Nummer {i} "))
                .unwrap()
        };
        assert!(
            pos(0) < pos(1) && pos(1) < pos(2),
            "resume preserves order:\n{resumed}"
        );

        // Phase 3: repeating the resume is a no-op (idempotent repair).
        let clean3 = hash_verified(&ws, &resumed, &sources);
        assert_eq!(clean3, BTreeSet::from([0, 1, 2]));
        let repeat = Arc::new(ResumeCountingMock::new(
            sources.clone(),
            None,
            vec![0, 0, 0],
        ));
        let ctx3 = audit_ctx(&ws, repeat.clone() as Arc<dyn LlmClient>);
        let outcome3 = run_pool(&ctx3, &chunks, &resumed, &clean3).await;
        assert_eq!(outcome3, super::super::commit::PoolOutcome::Drained);
        assert_eq!(
            repeat.calls(),
            vec![0, 0, 0],
            "repeated resume must not re-spend on any chunk"
        );
        let repeated = translation::read_translated(&ws, 1).await;
        assert_eq!(repeated, resumed, "repeated resume is byte-identical");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `hash_verified_clean_indices` skips only chunks that are committed,
    /// review-clean AND hash-equal under the current key. Each broken
    /// dimension (edited source, review flag, shifted index, legacy
    /// hash-absent, missing source, model/style/language switch) drops
    /// exactly its chunk.
    #[test]
    fn audit_hash_verified_skips_only_hash_equal_clean_chunks() {
        let lang = TargetLanguage::German;
        let key = |idx: u32| translation::ChunkResumeKey {
            chunk_index: idx,
            translator_model: "model-a",
            style_fingerprint: "style-a",
            target_language: lang,
            source_code: "ja",
            effort: "",
            prompt_version: "prompt-a",
        };
        let hash = |idx: u32, src: &str| translation::source_chunk_hash(src, &key(idx));
        let shifted = translation::source_chunk_hash(
            "s3",
            &translation::ChunkResumeKey {
                chunk_index: 9,
                ..key(3)
            },
        );
        let on_disk = format!(
            concat!(
                "<!-- honya:chunks-total 7 -->\n",
                "<!-- honya:chunk 0 -->\n{}\nt0\n",
                "<!-- honya:chunk 1 -->\n{}\nt1\n",
                "<!-- honya:chunk 2 -->\n{}\n{}\nt2\n",
                "<!-- honya:chunk 3 -->\n{}\nt3\n",
                "<!-- honya:chunk 4 -->\nt4\n",
                "<!-- honya:chunk 5 -->\n{}\nt5",
            ),
            translation::source_hash_marker(0, &hash(0, "s0")),
            translation::source_hash_marker(1, &hash(1, "s1 alt")),
            translation::source_hash_marker(2, &hash(2, "s2")),
            translation::REVIEW_NEEDED_MARKER,
            translation::source_hash_marker(3, &shifted),
            translation::source_hash_marker(5, &hash(5, "s5")),
        );
        let sources: Vec<(u32, &str)> = vec![(0, "s0"), (1, "s1"), (2, "s2"), (3, "s3"), (4, "s4")];
        let clean = |model: &str,
                     style: &str,
                     lang: TargetLanguage,
                     src: &str,
                     effort: &str,
                     prompt: &str| {
            translation::hash_verified_clean_indices(
                &on_disk, &sources, model, style, lang, src, effort, prompt,
            )
        };
        assert_eq!(
            clean("model-a", "style-a", lang, "ja", "", "prompt-a"),
            BTreeSet::from([0]),
            "only chunk 0 is committed, clean and hash-equal"
        );
        assert_eq!(
            clean("model-a", "style-a", lang, "ja", "", "prompt-a"),
            BTreeSet::from([0]),
            "pure derivation is repeatable (idempotent)"
        );
        assert!(
            clean("model-b", "style-a", lang, "ja", "", "prompt-a").is_empty(),
            "model switch invalidates even chunk 0"
        );
        assert!(
            clean("model-a", "style-b", lang, "ja", "", "prompt-a").is_empty(),
            "style switch invalidates even chunk 0"
        );
        assert!(
            clean(
                "model-a",
                "style-a",
                TargetLanguage::Thai,
                "ja",
                "",
                "prompt-a"
            )
            .is_empty(),
            "target-language switch invalidates even chunk 0"
        );
        assert!(
            clean("model-a", "style-a", lang, "en", "", "prompt-a").is_empty(),
            "source-language switch invalidates even chunk 0"
        );
        assert!(
            clean("model-a", "style-a", lang, "ja", "high", "prompt-a").is_empty(),
            "effort switch invalidates even chunk 0"
        );
        assert!(
            clean("model-a", "style-a", lang, "ja", "", "prompt-b").is_empty(),
            "prompt-version switch invalidates even chunk 0"
        );
    }

    /// U6: the resume STYLE fingerprint is the transformed Fassung the
    /// snapshot (and TM context version) hash — `target_style_context`
    /// over the data-block body — not the raw `STYLE.md` file. An edit
    /// past the `honya:data` block changes the raw file but not the
    /// transformed stand, so resume, snapshot and TM stay consistent.
    #[test]
    fn audit_resume_style_fingerprint_matches_snapshot_transformed_block() {
        let (base, ws) = temp_ws("audit_style_fp");
        let lang = TargetLanguage::German;
        let write_style = |tail: &str| {
            std::fs::write(
                ws.style_md(),
                format!("# Style\nvoice rules\n\n<!-- honya:data\nraw tail {tail}\n-->"),
            )
            .unwrap();
        };
        write_style("v1");
        let fp1 = super::super::commit::resume_style_fingerprint(&ws, lang);
        let raw1 = translation::style_fingerprint(&std::fs::read_to_string(ws.style_md()).unwrap());
        write_style("v2");
        let fp2 = super::super::commit::resume_style_fingerprint(&ws, lang);
        let raw2 = translation::style_fingerprint(&std::fs::read_to_string(ws.style_md()).unwrap());
        assert_ne!(raw1, raw2, "raw-file edit really happened");
        assert_eq!(fp1, fp2, "transformed stand unchanged by a raw-only edit");
        let snapshot =
            crate::agents::pipeline::snapshot::ChapterContextSnapshot::load(&ws, lang, 1);
        assert_eq!(
            fp2,
            translation::style_fingerprint(snapshot.style_block()),
            "resume FP equals the snapshot/TM style block fingerprint"
        );
        assert_eq!(
            fp2,
            translation::style_fingerprint(&target_style_context(&ws, lang)),
            "resume FP equals the transformed style context"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Characterization of the KNOWN GAP in the module comment: the TM
    /// context version moves with bible/glossary edits, the resume hash
    /// does not — a bible edit therefore keeps hash-verified chunks
    /// skipped even though their TM entries would miss.
    #[test]
    fn audit_resume_hash_blind_to_bible_glossary_known_gap() {
        use crate::llm::translation_memory::context_version;
        let lang = TargetLanguage::German;
        let key = translation::ChunkResumeKey {
            chunk_index: 0,
            translator_model: "model-a",
            style_fingerprint: "style-a",
            target_language: lang,
            source_code: "ja",
            effort: "",
            prompt_version: "prompt-a",
        };
        let h0 = translation::source_chunk_hash("s0", &key);
        let on_disk = format!(
            "<!-- honya:chunk 0 -->\n{}\nt0",
            translation::source_hash_marker(0, &h0)
        );
        let v1 = context_version("style", "bible v1", "glossary: A", &[], "", "", None);
        let v2 = context_version("style", "bible v2", "glossary: B", &[], "", "", None);
        assert_ne!(v1, v2, "TM context version binds bible + glossary");
        assert_eq!(
            translation::hash_verified_clean_indices(
                &on_disk,
                &[(0, "s0")],
                "model-a",
                "style-a",
                lang,
                "ja",
                "",
                "prompt-a",
            ),
            BTreeSet::from([0]),
            "KNOWN GAP: resume hash has no bible/glossary input, so the \
             chunk stays skipped under a changed bible/glossary"
        );
    }

    /// Replay/repair idempotence at the write substrate: a verbatim
    /// replay and a same-hash rewrite are no-ops (first write wins), a
    /// stale-hash rewrite replaces the block in place exactly once, and
    /// repeating that repair changes nothing.
    #[tokio::test]
    async fn audit_append_with_hash_replay_is_idempotent_and_replaces_stale_once() {
        let (base, ws) = temp_ws("audit_append_idempotent");
        let lang = TargetLanguage::German;
        let key = translation::ChunkResumeKey {
            chunk_index: 0,
            translator_model: "model-a",
            style_fingerprint: "style-a",
            target_language: lang,
            source_code: "ja",
            effort: "",
            prompt_version: "prompt-a",
        };
        let h1 = translation::source_chunk_hash("s0", &key);
        let h2 = translation::source_chunk_hash("s0 edited", &key);

        let written = translation::append_chunk_with_hash(&ws, 1, 0, "Text v1", &h1)
            .await
            .unwrap();
        assert!(written > 0);
        let after_v1 = translation::read_translated(&ws, 1).await;

        assert_eq!(
            translation::append_chunk_with_hash(&ws, 1, 0, "Text v1", &h1)
                .await
                .unwrap(),
            0,
            "verbatim replay is a no-op"
        );
        assert_eq!(
            translation::append_chunk_with_hash(&ws, 1, 0, "Text changed", &h1)
                .await
                .unwrap(),
            0,
            "same-hash rewrite keeps the first write"
        );
        assert_eq!(translation::read_translated(&ws, 1).await, after_v1);

        let replaced = translation::append_chunk_with_hash(&ws, 1, 0, "Text v2", &h2)
            .await
            .unwrap();
        assert!(replaced > 0, "stale hash must upgrade the block in place");
        let after_v2 = translation::read_translated(&ws, 1).await;
        assert!(after_v2.contains("Text v2") && !after_v2.contains("Text v1"));
        assert_eq!(
            after_v2.matches("<!-- honya:chunk 0 -->").count(),
            1,
            "repair replaces, never duplicates the marker"
        );

        assert_eq!(
            translation::append_chunk_with_hash(&ws, 1, 0, "Text v2", &h2)
                .await
                .unwrap(),
            0,
            "repeated repair is a no-op"
        );
        assert_eq!(translation::read_translated(&ws, 1).await, after_v2);
        let _ = std::fs::remove_dir_all(&base);
    }
}
