//! Q1 (PLAN Phase 3): cross-language regression corpus.
//!
//! Six language pairs × three deterministic properties each — chunk
//! boundaries on the source profile's terminators, the production
//! mechanical/advisory audit on a prepared candidate, and resume
//! skipping a hash-bound pre-committed chunk without a translator call.
//! No network, no LLM judge: every expectation is a productive
//! invariant (slice boundaries, audit findings, resume skip, markers).
//! Human QA sampling with real runs stays open (PLAN §11) and is not
//! claimed by these tests.

use super::*;
use crate::agents::audit::{advisory_findings_mechanical, audit_translation_mechanical};
use crate::agents::chunk::{Chunk, chunk_chapter_with_profile};
use crate::agents::pipeline::snapshot::ChapterContextSnapshot;
use crate::model::{GlossaryTerm, LanguageCode, SourceLanguage, TermPolicy, profile_for};
use crate::workspace::Workspace;
use crate::workspace::translation;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Whitespace-insensitive text equality: chunk packing may replace a
/// paragraph join with `\n\n`, which must not count as lost text.
fn squeezed(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Chunk `md` under the explicit source profile and assert the slice
/// invariants every pair shares: several chunks, sequential indices,
/// nothing lost or invented, every chunk ending on a profile sentence
/// terminator (never mid-sentence, never mid-word), each chunk within
/// the hard cap, and no chunk ending on a forbidden abbreviation tail.
fn assert_chunked_on_terminators(
    source: LanguageCode,
    md: &str,
    target: usize,
    hard_cap: usize,
    forbidden_endings: &[&str],
) -> Vec<Chunk> {
    let profile = profile_for(&source);
    let chunks = chunk_chapter_with_profile(md, target, hard_cap, &profile);
    assert!(
        chunks.len() >= 2,
        "fixture must force several chunks, got {}: {chunks:?}",
        chunks.len()
    );
    let indices: Vec<usize> = chunks.iter().map(|c| c.index).collect();
    assert_eq!(indices, (0..chunks.len()).collect::<Vec<_>>());
    let rejoined: String = chunks.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        squeezed(&rejoined),
        squeezed(md),
        "chunking must neither lose nor invent text"
    );
    for chunk in &chunks {
        let trimmed = chunk.text.trim();
        let last = trimmed.chars().next_back().expect("non-empty chunk");
        assert!(
            profile.sentence_terminators.contains(&last) || profile.closers.contains(&last),
            "chunk {} must end on a {} terminator/closer, ends with {last:?}: {trimmed:?}",
            chunk.index,
            profile.label_en
        );
        assert!(
            chunk.est_tokens <= hard_cap,
            "chunk {} over hard cap: {} > {hard_cap}",
            chunk.index,
            chunk.est_tokens
        );
        for tail in forbidden_endings {
            assert!(
                !trimmed.ends_with(tail),
                "chunk {} must not split after abbreviation {tail:?}: {trimmed:?}",
                chunk.index
            );
        }
    }
    chunks
}

fn locked_term(source_term: &str, rendering: &str) -> GlossaryTerm {
    GlossaryTerm {
        jp_term: source_term.to_string(),
        translated_term: rendering.to_string(),
        policy: Some(TermPolicy::HardLocked),
        protected: Some(true),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Chunk cases: boundaries follow the source profile's terminators.
// ---------------------------------------------------------------------------

#[test]
fn corpus_jp_de_chunk_splits_on_japanese_terminators() {
    let md = "港の鐘が朝霧の中で鳴った。ひかりは古い手紙を開いて何度も読み返した！父の字跡は震えていて、最後の行だけが驚くほど静かだった。彼女は窓を開け、潮の匂いを深く吸った。\
              \n\n駅のベンチで男が新聞を広げていた。雨は止みかけ、石畳が朝の光で白く光っていた。ひかりは手紙を折り、鞄の奥にしまった！港へ向かう道は、まだ誰も歩いていなかった。";
    assert_chunked_on_terminators(LanguageCode::JA, md, 45, 60, &[]);
}

#[test]
fn corpus_jp_th_chunk_splits_on_japanese_terminators() {
    let md = "駅のホームは雨で光っていた。ゆずきは濡れた傘を閉じて、ベンチの端に座った。遠くで列車の汽笛が鳴り、彼女は切符を握り直した！景色はまだ霧の中だった。\
              \n\n次の電車は十分後に着くはずだった。ゆずきは時計を見て、小さくため息をついた。濡れた靴下が冷たく、足の指がじんじん痺れた！彼女は立ち上がり、ホームの端へ歩いた。";
    assert_chunked_on_terminators(LanguageCode::JA, md, 45, 60, &[]);
}

#[test]
fn corpus_jp_fr_chunk_splits_on_japanese_terminators() {
    let md = "図書館の閉館時間は近づいていた。あかりは三冊目の本を開き、栞の位置を確認した。外では雪が降り始め、窓ガラスが白く曇っていた。彼女はページの端に小さな印をつけた！\
              \n\n司書が遠くで咳をした。あかりは本を閉じずに、もう一度だけ最後の段落を読んだ。外の雪は屋根の上で静かに音を立てていた。彼女は栞を挟み、静かに席を立った。";
    assert_chunked_on_terminators(LanguageCode::JA, md, 45, 60, &[]);
}

#[test]
fn corpus_en_de_chunk_keeps_abbreviation_with_next_word() {
    let md = "Dr. Weber opened the harbor ledger and smiled at the neat columns. The ferry bell rang twice across the dark water. Mr. Halloway counted the crates and nodded toward the lighthouse. Dr. Weber closed the book and pocketed the brass key.\n\n\
              The tide was turning when the deckhands hauled the last ropes ashore. Mrs. Quinn watched from the ticket booth and waved at the captain. Dr. Weber smiled back and lifted her lantern. The harbor settled into its evening quiet.";
    assert_chunked_on_terminators(LanguageCode::EN, md, 30, 45, &["Dr.", "Mr.", "Mrs."]);
}

#[test]
fn corpus_de_en_chunk_keeps_abbreviation_with_next_word() {
    let md = "Dr. Weber öffnete das Hafenbuch und lächelte über die sauberen Spalten. Die Fähre legte am Kai an, und die Glocken schlugen zweimal. Herr Halloway zählte die Kisten und nickte zum Leuchtturm hinüber. Dr. Weber schloss das Buch und steckte den Messingschlüssel ein.\n\n\
              Die Flut drehte gerade, als die Decksleute die letzten Taue an Land zogen. Frau Quinn winkte vom Fahrkartenschalter aus dem Kapitän zu. Dr. Weber winkte zurück und hob ihre Laterne. Der Hafen sank in seine abendliche Ruhe.";
    assert_chunked_on_terminators(LanguageCode::DE, md, 30, 45, &["Dr."]);
}

#[test]
fn corpus_th_en_chunk_splits_on_thai_terminators() {
    // Thai words carry no spaces; sentence ends follow the TH profile's
    // terminator `.` plus the separating space, never a mid-word cut.
    let md = "ระฆังที่ท่าเรือดังขึ้นท่ามกลางหมอกยามเช้า. เด็กชายหยิบจดหมายเก่าออกมาอ่านซ้ำหลายครั้ง. ตัวอักษรของพ่อสั่นเล็กน้อยแต่บรรทัดสุดท้ายกลับนิ่งอย่างน่าประหลาด. เขาเปิดหน้าต่างและสูดกลิ่นทะเลลึกๆ.\n\n\
              ชายคนหนึ่งกางหนังสือพิมพ์บนม้านั่งริมท่า. ฝนหยุดแล้วถนนหินสะท้อนแสงเช้าเป็นสีขาว. เด็กชายพับจดหมายเก็บไว้ในกระเป๋า. ถนนไปท่าเรือยังไม่มีใครเดินผ่านเลยสักคน.";
    assert_chunked_on_terminators(LanguageCode::TH, md, 45, 60, &[]);
}

// ---------------------------------------------------------------------------
// Guard cases: prepared candidates through the production audit tiers
// of the target profile. PASS means the mechanical tier is empty;
// FAIL cases name the exact finding kind expected.
// ---------------------------------------------------------------------------

#[test]
fn corpus_jp_de_guard_passes_clean_german_candidate() {
    let source = "# 第一章\n\nひかりは港で**古い手紙**を開いた。\n\n---\n\n彼女は静かに笑った。";
    let candidate = "# Kapitel eins\n\nHikari öffnete im Hafen den **alten Brief**.\n\n---\n\nSie lächelte still.";
    let findings = audit_translation_mechanical(
        TargetLanguage::German,
        source,
        candidate,
        &[locked_term("ひかり", "Hikari")],
    );
    assert_eq!(findings, Vec::<String>::new(), "clean DE candidate");
}

#[test]
fn corpus_jp_th_guard_passes_clean_thai_candidate() {
    // Legacy JP→TH target: same mechanical contract, Thai script kept.
    let source = "# 第一章\n\n彼女は**強い光**の中で笑った。\n\n![Illustration](../images/a.webp)\n\n---\n\nひかりは手紙を閉じた。";
    let candidate = "# บทที่หนึ่ง\n\nเธอหัวเราะท่ามกลาง**แสงแรงกล้า**\n\n![Illustration](../images/a.webp)\n\n---\n\nฮิคาริพับจดหมายลง";
    let findings = audit_translation_mechanical(
        TargetLanguage::Thai,
        source,
        candidate,
        &[locked_term("ひかり", "ฮิคาริ")],
    );
    assert_eq!(findings, Vec::<String>::new(), "clean TH candidate");
}

#[test]
fn corpus_jp_fr_guard_flags_japanese_residue_and_short_length() {
    let source = "ひかりは港の鐘が鳴る港町で古い手紙を開き、父の字跡を何度も読み返した。窓の外では朝霧がゆっくりと晴れ、潮の香りが部屋いっぱいに広がっていた。彼女は最後の行まで読んでから、静かに手紙を折りたたんだ。";
    // Deliberately prepared bad candidate: French words, but a kana
    // token absent from the source and Japanese sentence punctuation.
    let candidate = "Hikari ouvrit la lettre あつい。";
    let mechanical = audit_translation_mechanical(TargetLanguage::French, source, candidate, &[]);
    assert!(
        mechanical
            .iter()
            .any(|f| f.contains("Japanese punctuation/brackets")),
        "expected JP-punctuation residue finding: {mechanical:?}"
    );
    assert!(
        mechanical
            .iter()
            .any(|f| f.contains("corrupted non-French glyphs")),
        "expected alien-glyph finding: {mechanical:?}"
    );
    let advisory = advisory_findings_mechanical(TargetLanguage::French, source, candidate);
    assert!(
        advisory
            .iter()
            .any(|f| f.contains("much shorter than the source")),
        "expected too-short finding: {advisory:?}"
    );
}

#[test]
fn corpus_en_de_guard_flags_untranslated_english_candidate() {
    let source =
        "The harbor bell rang twice before the ferry crossed the dark water toward the lighthouse.";
    // English copy handed to the DE profile: the mechanical tier sees
    // Latin script and stays quiet; the DE advisory tier is the one
    // that names an untranslated chunk.
    let mechanical = audit_translation_mechanical(TargetLanguage::German, source, source, &[]);
    assert_eq!(
        mechanical,
        Vec::<String>::new(),
        "mechanical tier does not judge DE vs EN words"
    );
    let advisory = advisory_findings_mechanical(TargetLanguage::German, source, source);
    assert!(
        advisory
            .iter()
            .any(|f| f.contains("almost entirely English")),
        "expected untranslated-English advisory: {advisory:?}"
    );
}

#[test]
fn corpus_de_en_guard_flags_thai_alien_glyphs() {
    let source = "Marta schloss das alte Hafenbuch und lächelte dem Kapitän zu. Dann ging sie zum Kai hinunter.";
    // English candidate with Thai glyphs that never appear in the DE
    // source: alien-script corruption for the EN profile.
    let candidate = "Marta closed the old harbor book and smiled at the captain ขอบคุณ. Then she walked down to the quay.";
    let mechanical = audit_translation_mechanical(TargetLanguage::English, source, candidate, &[]);
    assert!(
        mechanical
            .iter()
            .any(|f| f.contains("corrupted non-English glyphs")),
        "expected alien-glyph finding: {mechanical:?}"
    );
}

#[test]
fn corpus_th_en_guard_passes_clean_english_candidate() {
    // Thai as SOURCE: the audit still runs on the EN target profile,
    // with the locked Thai term bound to its English rendering.
    let source = "# บทที่หนึ่ง\n\nเด็กชายเปิด**จดหมายเก่า**บนโต๊ะไม้ที่ท่าเรือ. เขาอ่านซ้ำสองครั้งแล้วพับเก็บไว้.";
    let candidate = "# Chapter one\n\nThe boy opened the **old letter** on the wooden table at the harbor. He read it twice and folded it away.";
    let findings = audit_translation_mechanical(
        TargetLanguage::English,
        source,
        candidate,
        &[locked_term("ท่าเรือ", "harbor")],
    );
    assert_eq!(findings, Vec::<String>::new(), "clean EN candidate");
}

// ---------------------------------------------------------------------------
// Resume cases: a hash-bound committed chunk 0 (built through the
// public translation APIs) is skipped on the rerun — zero further
// translator calls for it — and the binding carries the pair's own
// source code, never a silent `ja`/`und` fallback.
// ---------------------------------------------------------------------------

/// Counting translator client, modeled on `CountingClient` in
/// `agents/pipeline/tests.rs`: records schema calls and serves one
/// canned target-language text for every `translation_result`.
struct CorpusClient {
    schemas: std::sync::Mutex<Vec<Option<String>>>,
    canned_translation: String,
}

impl CorpusClient {
    fn new(canned_translation: &str) -> Self {
        Self {
            schemas: std::sync::Mutex::new(Vec::new()),
            canned_translation: canned_translation.to_string(),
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
    /// Block-preserving mock translation (after
    /// `mock_translate_preserving_blocks` in `agents/pipeline/tests.rs`),
    /// scaled per block so the pool guard's paragraph-count and
    /// length-ratio (0.85–1.45) checks judge it like a real draft:
    /// dividers and images pass through, headings keep their hashes,
    /// prose blocks repeat the canned sentence to the source block's
    /// character length.
    fn mock_translation(&self, req: &crate::llm::ChatRequest) -> String {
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
            return self.canned_translation.clone();
        };
        let sentence = self.canned_translation.trim();
        let blocks: Vec<String> = source
            .split("\n\n")
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(|block| {
                let trimmed = block.trim_start();
                if trimmed == "---" {
                    "---".to_string()
                } else if trimmed.starts_with('#') {
                    let hashes: String = trimmed.chars().take_while(|c| *c == '#').collect();
                    format!("{hashes} {sentence}")
                } else if trimmed.starts_with("![") {
                    block.to_string()
                } else {
                    let want = block.chars().count().max(1);
                    let len = sentence.chars().count().max(1);
                    let reps = want.div_ceil(len);
                    vec![sentence; reps].join(" ")
                }
            })
            .collect();
        if blocks.is_empty() {
            self.canned_translation.clone()
        } else {
            blocks.join("\n\n")
        }
    }
}

#[async_trait::async_trait]
impl crate::llm::client::LlmClient for CorpusClient {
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
                    "scene_analysis": "(corpus mock)",
                    "glossary_check": "(corpus mock)"
                },
                "translated_text": self.mock_translation(req),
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
            _ => "(corpus mock: no tools)".to_string(),
        };

        Ok(crate::llm::ChatResponse {
            id: Some("corpus-client".to_string()),
            model: Some("shoya/corpus".to_string()),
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

#[allow(clippy::too_many_arguments)]
async fn run_resume_case(
    tag: &str,
    source_code: LanguageCode,
    target: TargetLanguage,
    raw: &str,
    precommitted: &str,
    mock_translation: &str,
) {
    use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_pipeline};

    let base = std::env::temp_dir().join(format!("shoya_corpus_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project_root = base.join("corpus-novel");
    crate::workspace::scaffold::create_project_for_language(
        &project_root,
        "Corpus Novel",
        &ModelSet::default(),
        1,
        target,
    )
    .expect("scaffold corpus project");
    let ws = Workspace::new(project_root.clone(), 1);
    translation::write_raw(&ws, 1, raw).unwrap();

    let cfg = AppConfig {
        chunk_target_tokens: 25,
        chunk_hard_cap_tokens: 40,
        ..AppConfig::default()
    };
    let profile = profile_for(&source_code);
    let chunks = chunk_chapter_with_profile(
        raw,
        cfg.chunk_target_tokens,
        cfg.chunk_hard_cap_tokens,
        &profile,
    );
    assert!(
        chunks.len() >= 3,
        "resume fixture must span several chunks: {chunks:?}"
    );

    let client = Arc::new(CorpusClient::new(mock_translation));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: crate::llm::ClientSet::single(
            client.clone() as Arc<dyn crate::llm::client::LlmClient>
        ),
        ws: ws.clone(),
        models: ModelSet::default(),
        cfg: cfg.clone(),
        target_language: target,
        source_language: SourceLanguage::Known(source_code),
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };

    // Resume binding pieces, rebuilt from the same public values the
    // pipeline binds (translator model id, transformed style block via
    // the chapter snapshot, prompt version): hash chunk 0 exactly like
    // a first run's commit would.
    let translator = &ctx.models.translator;
    let translator_model = format!("{}:{}", translator.provider.label(), translator.model);
    let effort = translator.effort.map(|e| e.as_str()).unwrap_or("");
    let snapshot = ChapterContextSnapshot::load(&ws, target, ws.volume_number());
    let style_fp = translation::style_fingerprint(snapshot.style_block());
    let prompt_version = crate::llm::translation_memory::prompt_version(
        &crate::agents::prompts::translator_system_for_source_domain(
            target,
            SourceLanguage::Known(source_code),
            ctx.literary_profile(),
        ),
        &crate::llm::structured::translator_schema_for(ctx.literary_profile(), target).to_string(),
    );
    let h0 = translation::source_chunk_hash(
        &chunks[0].text,
        &translation::ChunkResumeKey {
            chunk_index: 0,
            translator_model: &translator_model,
            style_fingerprint: &style_fp,
            target_language: target,
            source_code: source_code.as_str(),
            effort,
            prompt_version: &prompt_version,
        },
    );
    translation::append_chunk_with_hash(&ws, 1, 0, precommitted, &h0)
        .await
        .unwrap();

    // The stored hash verifies under the pair's own codes only.
    let sources: Vec<(u32, &str)> = chunks
        .iter()
        .map(|c| (c.index as u32, c.text.as_str()))
        .collect();
    let on_disk = translation::read_translated(&ws, 1).await;
    let verified = |source: &str, tgt: TargetLanguage| {
        translation::hash_verified_clean_indices(
            &on_disk,
            &sources,
            &translator_model,
            &style_fp,
            tgt,
            source,
            effort,
            &prompt_version,
        )
    };
    assert_eq!(
        verified(source_code.as_str(), target),
        std::collections::BTreeSet::from([0]),
        "pre-committed chunk 0 must verify under the pair's source code"
    );
    let wrong_source = if source_code == LanguageCode::JA {
        "und"
    } else {
        "ja"
    };
    assert!(
        verified(wrong_source, target).is_empty(),
        "binding must never silently verify as {wrong_source} for this pair"
    );
    assert!(
        verified(source_code.as_str(), TargetLanguage::new(LanguageCode::JA)).is_empty(),
        "target binding must never silently be ja for this pair"
    );

    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    assert_eq!(
        client.schema_calls("translation_result"),
        chunks.len() - 1,
        "chunk 0 skipped on resume; every remaining chunk translated once"
    );
    let translated = translation::read_translated(&ws, 1).await;
    assert_eq!(
        translation::chunk_prose_in(&translated, 0).as_deref(),
        Some(precommitted),
        "pre-committed chunk 0 retained verbatim"
    );
    assert_eq!(
        translation::committed_chunk_indices_in(&translated).len(),
        chunks.len(),
        "all chunks committed after the resume run: {translated}"
    );
    assert!(
        translation::review_needed_chunk_indices_in(&translated).is_empty(),
        "no chunk left review-needed: {translated}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn corpus_jp_de_resume_skips_committed_chunk() {
    let raw = "# 第一章\n\nひかりは港の朝霧の中で古い手紙を開いた。父の字跡は震えていて、最後の行だけが驚くほど静かだった！彼女は窓を開け、潮の匂いを深く吸った。駅のベンチでは男が新聞を広げ、雨は止みかけていた。ひかりは手紙を折り、鞄の奥にしまった。港へ向かう道はまだ誰も歩いていなかった。";
    run_resume_case(
        "jp_de",
        LanguageCode::JA,
        TargetLanguage::German,
        raw,
        "Dieser Satz stand schon vor dem Neustart auf der Platte.",
        "Hikari lächelte still.",
    )
    .await;
}

#[tokio::test]
async fn corpus_jp_th_resume_skips_committed_chunk() {
    let raw = "# 第一章\n\n駅のホームは雨で光っていた。ゆずきは濡れた傘を閉じて、ベンチの端に座った！遠くで列車の汽笛が鳴り、彼女は切符を握り直した。次の電車は十分後に着くはずだった。彼女は時計を見て、小さくため息をついた。濡れた靴下が冷たく、足の指がじんじん痺れた。";
    run_resume_case(
        "jp_th",
        LanguageCode::JA,
        TargetLanguage::Thai,
        raw,
        "ประโยคนี้อยู่บนดิสก์ตั้งแต่ก่อนเริ่มใหม่แล้ว",
        "ฮิคาริยิ้มอย่างเงียบๆ",
    )
    .await;
}

#[tokio::test]
async fn corpus_jp_fr_resume_skips_committed_chunk() {
    let raw = "# Chapitre premier\n\n図書館の閉館時間は近づいていた。あかりは三冊目の本を開き、栞の位置を確認した！外では雪が降り始め、窓ガラスが白く曇っていた。彼女はページの端に小さな印をつけた。司書が遠くで咳をした。あかりは本を閉じずにもう一度だけ最後の段落を読んだ。外の雪は屋根の上で静かに音を立てていた。";
    run_resume_case(
        "jp_fr",
        LanguageCode::JA,
        TargetLanguage::French,
        raw,
        "Cette phrase était déjà sur le disque avant le redémarrage.",
        "Hikari sourit doucement.",
    )
    .await;
}

#[tokio::test]
async fn corpus_en_de_resume_skips_committed_chunk() {
    let raw = "# Chapter One\n\nDr. Weber opened the harbor ledger and smiled at the neat columns. The ferry bell rang twice across the dark water! Mr. Halloway counted the crates and nodded toward the lighthouse. Dr. Weber closed the book and pocketed the brass key. The tide was turning when the deckhands hauled the last ropes ashore. Mrs. Quinn watched from the ticket booth and waved at the captain.";
    run_resume_case(
        "en_de",
        LanguageCode::EN,
        TargetLanguage::German,
        raw,
        "Dieser Satz stand schon vor dem Neustart auf der Platte.",
        "Dr. Weber lächelte.",
    )
    .await;
}

#[tokio::test]
async fn corpus_de_en_resume_skips_committed_chunk() {
    let raw = "# Kapitel eins\n\nDr. Weber öffnete das Hafenbuch und lächelte über die sauberen Spalten. Die Fähre legte am Kai an, und die Glocken schlugen zweimal! Herr Halloway zählte die Kisten und nickte zum Leuchtturm hinüber. Dr. Weber schloss das Buch und steckte den Messingschlüssel ein. Die Flut drehte gerade, als die Decksleute die letzten Taue an Land zogen. Frau Quinn winkte vom Fahrkartenschalter aus dem Kapitän zu.";
    run_resume_case(
        "de_en",
        LanguageCode::DE,
        TargetLanguage::English,
        raw,
        "This sentence was already on disk before the restart.",
        "Marta smiled faintly.",
    )
    .await;
}

#[tokio::test]
async fn corpus_th_en_resume_skips_committed_chunk() {
    let raw = "# บทที่หนึ่ง\n\nระฆังที่ท่าเรือดังขึ้นท่ามกลางหมอกยามเช้า. เด็กชายหยิบจดหมายเก่าออกมาอ่านซ้ำหลายครั้ง! ตัวอักษรของพ่อสั่นเล็กน้อยแต่บรรทัดสุดท้ายกลับนิ่งอย่างน่าประหลาด. เขาเปิดหน้าต่างและสูดกลิ่นทะเลลึกๆ. ชายคนหนึ่งกางหนังสือพิมพ์บนม้านั่งริมท่า. ฝนหยุดแล้วถนนหินสะท้อนแสงเช้าเป็นสีขาว.";
    run_resume_case(
        "th_en",
        LanguageCode::TH,
        TargetLanguage::English,
        raw,
        "This sentence was already on disk before the restart.",
        "The boy smiled faintly.",
    )
    .await;
}
