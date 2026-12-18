//! One-time per-volume pre-extraction pass.
//!
//! Before chunk 1 of a volume is translated, provide its synopsis and sampled raw
//! Japanese chapters to the Translator model to extract the cast, recurring
//! terminology, and a few style exemplars, then seed CHARACTERS.md / GLOSSARY.md /
//! VOLUME.md. This lifts
//! early chapters out of the "sparse context" hole (the roster is otherwise built
//! up incrementally as translation proceeds, so chapter 1 is translated nearly
//! blind). Idempotency is the caller's job via `VolumeData.prepass_done`.

use serde::Deserialize;

use crate::agents::context::excerpt::{StratifiedExcerpt, stratified_excerpt};
use crate::agents::prompts::language::{fill, noted_profile_for};
use crate::agents::prompts::{prepass_system_for_source, with_style_bible_block};
use crate::llm::client::{LlmClient, Result};
use crate::llm::structured::{chat_structured, prepass_schema};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::{Character, GlossaryTerm, StyleExample, TargetLanguage};
use crate::workspace::{Workspace, characters, glossary, volume};

/// Total raw-source characters fed to the extractor (sampled across chapters).
const SAMPLE_BUDGET_CHARS: usize = 48_000;
/// Per-chapter head sample bounds, so a many-chapter volume still spreads coverage.
const PER_CHAPTER_MIN: usize = 1_500;
const PER_CHAPTER_MAX: usize = 8_000;
const SYNOPSIS_MAX_CHARS: usize = 8_000;

#[derive(Debug, Clone, Deserialize)]
pub struct PrepassOut {
    #[serde(default)]
    pub characters: Vec<PrepassCharacter>,
    #[serde(default)]
    pub terms: Vec<PrepassTerm>,
    #[serde(default)]
    pub style_examples: Vec<PrepassExample>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrepassCharacter {
    pub jp_name: String,
    #[serde(alias = "thai_name")]
    pub translated_name: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub gender: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub honorific: String,
    #[serde(default)]
    pub speech_style: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrepassTerm {
    pub jp_term: String,
    #[serde(alias = "thai_term")]
    pub translated_term: String,
    #[serde(default)]
    pub romaji: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub gloss: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrepassExample {
    pub jp: String,
    #[serde(alias = "th")]
    pub translated_text: String,
    #[serde(default)]
    pub note: String,
}

/// What a pass seeded, for the caller's log line + usage accounting.
pub struct PrepassSeeded {
    pub characters: usize,
    pub terms: usize,
    pub examples: usize,
    pub usage: Usage,
}

/// Sample instruction from the target profile's texts (U2): `{SOURCE}`
/// names the detected source language and `{TARGET}` the actual target
/// — DE previously received an instruction about "English translation".
fn prepass_instruction(
    target_language: TargetLanguage,
    source: &crate::model::SourceLanguage,
) -> String {
    let profile = noted_profile_for(target_language.code());
    fill(
        profile.user_texts.prepass_instruction,
        &[
            ("{TARGET}", &*profile.label_en),
            ("{SOURCE}", source.effective().label()),
        ],
    )
}

/// Run the extraction over `ws`'s synopsis and sampled raw chapters, then seed the
/// project files.
/// Returns `Ok(None)` when there is no raw source to sample (nothing to do).
pub async fn run_prepass(
    client: &dyn LlmClient,
    model: &crate::model::AgentModel,
    ws: &Workspace,
    target_language: TargetLanguage,
) -> Result<Option<PrepassSeeded>> {
    let sample = sample_volume_raw(ws);
    if sample.trim().is_empty() {
        return Ok(None);
    }

    let source_language = crate::model::SourceLanguage::detect(&sample);
    let instruction = prepass_instruction(target_language, &source_language);
    let volume_data = volume::load(ws);
    let mut user = String::new();
    push_synopsis_section(
        &mut user,
        "VOLUME_SYNOPSIS_SOURCE",
        &volume_data.synopsis_raw,
    );
    push_synopsis_section(
        &mut user,
        "VOLUME_SYNOPSIS_TRANSLATED",
        &volume_data.translated_synopsis,
    );
    user.push_str(&format!(
        "<<VOLUME_RAW_SAMPLE: {instruction}>>\n{sample}\n<<END_VOLUME_RAW_SAMPLE>>"
    ));
    let req = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            Message::system({
                // Volume number for the bible lookup — same `Vol_NN`
                // derivation as `PipelineCtx::vol_number` (no ctx here).
                // Prepass runs once per volume, so this stays once-per-volume.
                let vol_number = ws
                    .vol_dir
                    .file_name()
                    .and_then(|n| n.to_string_lossy().strip_prefix("Vol_").map(str::to_string))
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(1);
                with_style_bible_block(
                    &prepass_system_for_source(target_language, source_language),
                    &crate::workspace::io::data_block::read_body(&ws.style_md()),
                    &crate::workspace::volume_bible::volume_bible_text(ws, vol_number),
                )
            }),
            Message::user(user),
        ],
        temperature: Some(0.2),
        reasoning: model.reasoning_param(),
        ..ChatRequest::default()
    };

    let (out, usage) = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("prepass")),
        chat_structured::<PrepassOut>(client, req, "prepass_result", prepass_schema(), 1),
    )
    .await?;

    // Preserve earlier-volume renderings; the prepass may only enrich the roster.
    let existing_chars = characters::load(ws);
    let existing_terms = glossary::load(ws);

    let mut characters_added = 0usize;
    for c in &out.characters {
        if c.jp_name.trim().is_empty() {
            continue;
        }
        let mut character = Character {
            id: String::new(),
            jp_name: c.jp_name.trim().to_string(),
            translated_name: c.translated_name.trim().to_string(),
            romaji: non_empty(&c.romaji),
            gender: non_empty(&c.gender),
            honorific: non_empty(&c.honorific),
            speech_style: non_empty(&c.speech_style),
            relationships: Vec::new(),
            aliases: c
                .aliases
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect(),
            also_called: Vec::new(),
            notes: non_empty(&c.notes),
            first_seen_chapter: None,
            ..Default::default()
        };
        // Blank translated_name so upsert preserves the existing rendering.
        if existing_chars
            .iter()
            .any(|e| character_surface_eq(e, &character.jp_name))
            && existing_chars
                .iter()
                .filter(|e| character_surface_eq(e, &character.jp_name))
                .any(|e| !e.translated_name.trim().is_empty())
        {
            character.translated_name = String::new();
        }
        let alignment = characters::Alignment::default();
        // Best-effort: a single bad row must not sink the whole seed.
        if characters::upsert_aligned(ws, character, &alignment).is_ok() {
            characters_added += 1;
        }
    }

    let mut terms_added = 0usize;
    for t in &out.terms {
        if t.jp_term.trim().is_empty() {
            continue;
        }
        // Earlier-volume terms keep their rendering.
        if existing_terms
            .iter()
            .any(|e| e.jp_term.trim() == t.jp_term.trim())
        {
            continue;
        }
        // Seeded unprotected (effective policy = preferred) so the Orchestrator can
        // still refine the rendering as the real translation proceeds.
        let term = GlossaryTerm {
            jp_term: t.jp_term.trim().to_string(),
            translated_term: t.translated_term.trim().to_string(),
            romaji: non_empty(&t.romaji),
            category: non_empty(&t.category),
            gloss: non_empty(&t.gloss),
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: None,
            first_seen_chapter: None,
            ..Default::default()
        };
        // Automatic prepass seeds must never overwrite Protected targets:
        // conflicts park to the glossary-conflicts.json sidecar inside the
        // call and are skipped here instead of being silently overwritten.
        if matches!(
            glossary::upsert_from_orchestrator(ws, term),
            Ok(glossary::GlossaryUpsertOutcome::Inserted
                | glossary::GlossaryUpsertOutcome::Updated)
        ) {
            terms_added += 1;
        }
    }

    let examples: Vec<StyleExample> = out
        .style_examples
        .iter()
        .filter(|e| !e.jp.trim().is_empty() && !e.translated_text.trim().is_empty())
        .map(|e| StyleExample {
            jp: e.jp.trim().to_string(),
            translated_text: e.translated_text.trim().to_string(),
            note: non_empty(&e.note),
        })
        .collect();
    let examples_added = examples.len();
    if !examples.is_empty() {
        let _ = volume::add_style_examples(ws, examples);
    }

    Ok(Some(PrepassSeeded {
        characters: characters_added,
        terms: terms_added,
        examples: examples_added,
        usage,
    }))
}

/// JP name or alias match.
fn character_surface_eq(c: &Character, jp: &str) -> bool {
    let jp = jp.trim();
    c.jp_name.trim() == jp || c.aliases.iter().any(|a| a.trim() == jp)
}

/// True when `CHARACTERS.md` holds no entries — a new project whose chapter 1
/// would otherwise be translated blind. The structured pre-sync entry calls
/// this and runs [`run_prepass`] inline for the first chapters; the
/// `prepass_extract` config default stays `false` (opt-in whole-volume scan
/// via `maybe_run_prepass`), this guard only covers the empty roster.
pub fn roster_is_empty(ws: &Workspace) -> bool {
    characters::load(ws).is_empty()
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn push_synopsis_section(out: &mut String, tag: &str, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let excerpt: String = text.chars().take(SYNOPSIS_MAX_CHARS).collect();
    out.push_str(&format!("<<{tag}>>\n{excerpt}\n<<END_{tag}>>\n\n"));
}

/// Concatenate a stratified sample from each raw chapter (in numeric order) under a global
/// budget, so names/terms introduced later in the volume still get represented.
/// Each per-chapter excerpt is attributed to the chapter level; the combined
/// raw sample and the synopsis sections sit at the volume level.
fn sample_volume_raw(ws: &Workspace) -> String {
    let mut chapters = raw_chapter_numbers(ws);
    chapters.sort_unstable();
    if chapters.is_empty() {
        return String::new();
    }

    // Fair share under the global budget, capped per chapter. The
    // PER_CHAPTER_MIN floor only applies while the budget affords it
    // (n * MIN <= budget); past that it degrades to the fair share so
    // later chapters still get a sample instead of 0.
    let fair_share = (SAMPLE_BUDGET_CHARS / chapters.len()).max(1);
    let floor = PER_CHAPTER_MIN.min(fair_share);
    let per_chapter = fair_share.clamp(floor, PER_CHAPTER_MAX);
    let mut samples: Vec<(u32, String)> = Vec::new();
    let mut used = 0usize;
    for ch in chapters {
        if used >= SAMPLE_BUDGET_CHARS {
            break;
        }
        let Ok(raw) = std::fs::read_to_string(ws.raw(ch)) else {
            continue;
        };
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let take = per_chapter.min(SAMPLE_BUDGET_CHARS - used);
        let sample = sample_chapter(raw, take);
        used += sample.text.chars().count();
        samples.push((ch, sample.text));
    }
    if samples.is_empty() {
        return String::new();
    }

    // The heading word follows the detected source language (Kat3):
    // detected over the sampled texts themselves (no headings yet),
    // rendered through the source profile's `chapter_heading`
    // template; undecidable sources keep the neutral `## {ch}` form.
    // A Thai source therefore still yields `## บท {ch}` byte-for-byte.
    let mut combined = String::new();
    for (_, text) in &samples {
        combined.push_str(text);
    }
    let source = crate::model::SourceLanguage::detect(&combined);
    let mut out = String::new();
    for (ch, text) in &samples {
        let heading = source.known_code().map_or_else(
            || format!("## {ch}"),
            |code| crate::model::chapter_heading_for(code, *ch),
        );
        out.push_str(&format!("\n{heading}\n{text}\n"));
    }
    out
}

/// One chapter-level raw sample for the volume prepass.
fn sample_chapter(raw: &str, budget_chars: usize) -> StratifiedExcerpt {
    stratified_excerpt(raw, budget_chars)
}

/// Chapter numbers with a `raw/ch_NNN.md` source on disk.
fn raw_chapter_numbers(ws: &Workspace) -> Vec<u32> {
    let raw_dir = ws.vol_dir.join("raw");
    let Ok(entries) = std::fs::read_dir(&raw_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(std::result::Result::ok)
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let digits = name.strip_prefix("ch_")?.strip_suffix(".md")?;
            digits.trim_start_matches('0').parse::<u32>().ok().or({
                // "ch_000.md" trims to empty → chapter 0.
                if digits.chars().all(|c| c == '0') {
                    Some(0)
                } else {
                    None
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::client::Result as LlmResult;
    use crate::llm::{ChatRequest, ChatResponse, Choice, ResponseFormat, ResponseMessage, Usage};
    use async_trait::async_trait;

    /// Returns one character / term / exemplar for a `prepass_result` request.
    struct SeedingClient;

    #[async_trait]
    impl LlmClient for SeedingClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => json_schema.name.as_str(),
                _ => "",
            };
            let content = if schema == "prepass_result" {
                serde_json::json!({
                    "characters": [{
                        "jp_name": "有月勇", "translated_name": "อาริทสึกิ ยู", "romaji": "Aritsuki Yuu",
                        "gender": "male", "aliases": ["勇"], "honorific": "", "speech_style": "ห้วน",
                        "notes": ""
                    }],
                    "terms": [{
                        "jp_term": "聖剣", "translated_term": "ดาบศักดิ์สิทธิ์", "romaji": "Seiken",
                        "category": "item", "gloss": "canonical weapon"
                    }],
                    "style_examples": [{
                        "jp": "彼は笑った。", "translated_text": "เขาหัวเราะออกมา", "note": "สบาย ๆ"
                    }]
                })
                .to_string()
            } else {
                "{}".to_string()
            };
            Ok(ChatResponse {
                id: None,
                model: None,
                usage: Some(Usage {
                    prompt_tokens: 5,
                    completion_tokens: 5,
                    total_tokens: 10,
                    ..Usage::default()
                }),
                service_tier: None,
                choices: vec![Choice {
                    index: 0,
                    message: ResponseMessage {
                        role: Some("assistant".into()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    finish_reason: Some("stop".into()),
                }],
            })
        }
    }

    #[derive(Default)]
    struct RecordingClient {
        request: std::sync::Mutex<Option<ChatRequest>>,
    }

    #[async_trait]
    impl LlmClient for RecordingClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            *self.request.lock().unwrap() = Some(req.clone());
            SeedingClient.chat(req).await
        }
    }

    #[tokio::test]
    async fn prepass_seeds_characters_terms_and_examples() {
        let base = std::env::temp_dir().join(format!("shoya_prepass_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        crate::workspace::translation::write_raw(&ws, 1, "有月勇は聖剣を抜いた。彼は笑った。")
            .unwrap();

        let seeded = run_prepass(
            &SeedingClient,
            &crate::model::AgentModel::openrouter("mock"),
            &ws,
            TargetLanguage::Thai,
        )
        .await
        .expect("run_prepass ok")
        .expect("had raw to sample");
        assert_eq!(seeded.characters, 1);
        assert_eq!(seeded.terms, 1);
        assert_eq!(seeded.examples, 1);

        let chars = characters::load(&ws);
        assert!(chars.iter().any(|c| c.jp_name == "有月勇"));
        let terms = glossary::load(&ws);
        assert!(terms.iter().any(|t| t.jp_term == "聖剣"));
        // Seeded unprotected so the Orchestrator can still refine it.
        assert!(!terms.iter().any(glossary::blocks_automatic_update));
        assert_eq!(volume::load(&ws).style_examples.len(), 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn prepass_receives_source_and_translated_synopsis() {
        let base =
            std::env::temp_dir().join(format!("shoya_prepass_synopsis_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        crate::workspace::translation::write_raw(&ws, 1, "有月勇は聖剣を抜いた。").unwrap();
        volume::set_synopsis(
            &ws,
            "有月勇は聖剣を求めて旅に出る。",
            "อาริทสึกิ ยูออกเดินทางตามหาดาบศักดิ์สิทธิ์",
        )
        .unwrap();
        let client = RecordingClient::default();

        run_prepass(
            &client,
            &crate::model::AgentModel::openrouter("mock"),
            &ws,
            TargetLanguage::Thai,
        )
        .await
        .expect("run_prepass ok")
        .expect("had raw to sample");

        let request = client.request.lock().unwrap().clone().unwrap();
        let system = request.messages[0].content.as_deref().unwrap();
        let user = request.messages[1].content.as_deref().unwrap();
        assert!(system.contains("volume synopsis"));
        assert!(user.contains("<<VOLUME_SYNOPSIS_SOURCE>>"));
        assert!(user.contains("有月勇は聖剣を求めて旅に出る。"));
        assert!(user.contains("<<VOLUME_SYNOPSIS_TRANSLATED>>"));
        assert!(user.contains("อาริทสึกิ ยูออกเดินทางตามหาดาบศักดิ์สิทธิ์"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn prepass_returns_none_without_raw() {
        let base = std::env::temp_dir().join(format!("shoya_prepass_empty_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        let out = run_prepass(
            &SeedingClient,
            &crate::model::AgentModel::openrouter("mock"),
            &ws,
            TargetLanguage::Thai,
        )
        .await
        .unwrap();
        assert!(out.is_none(), "no raw chapters → nothing to do");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prepass_accepts_legacy_target_field_names() {
        let out: PrepassOut = serde_json::from_value(serde_json::json!({
            "characters": [{"jp_name": "鈴", "thai_name": "ริน"}],
            "terms": [{"jp_term": "魔法", "thai_term": "เวทมนตร์"}],
            "style_examples": [{"jp": "彼は笑った。", "th": "เขาหัวเราะ"}]
        }))
        .unwrap();

        assert_eq!(out.characters[0].translated_name, "ริน");
        assert_eq!(out.terms[0].translated_term, "เวทมนตร์");
        assert_eq!(out.style_examples[0].translated_text, "เขาหัวเราะ");
    }

    #[test]
    fn sample_volume_raw_reaches_chapters_past_budget_over_min() {
        // 40 chapters > SAMPLE_BUDGET_CHARS / PER_CHAPTER_MIN (32): the
        // per-chapter floor must degrade proportionally instead of
        // exhausting the budget on the first 32 chapters.
        let base = std::env::temp_dir().join(format!("shoya_prepass_many_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = Workspace::new(base.clone(), 1);
        let raw = "あ".repeat(3_000);
        for ch in 1..=40u32 {
            crate::workspace::translation::write_raw(&ws, ch, &raw).unwrap();
        }
        let sample = sample_volume_raw(&ws);
        for ch in [1u32, 32, 33, 40] {
            assert!(
                sample.contains(&format!("\n## 第{ch}章\n")),
                "chapter {ch} must be sampled"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Kat3: the sampled-chapter heading follows the detected source
    /// language — Thai sources keep the legacy `## บท {ch}` form
    /// byte-for-byte, English sources use their chapter word, and an
    /// undecidable source falls back to the neutral `## {ch}` form.
    #[test]
    fn sample_volume_raw_heading_follows_source_language() {
        let pid = std::process::id();
        let cases: [(&str, String, &str); 3] = [
            (
                "kat3_heading_th",
                "ชายคนนั้นเดินเข้าไปในหมู่บ้านและบอกว่าเขาจะไม่กลับมาอีกแล้ว ".repeat(20),
                "\n## บท 1\n",
            ),
            (
                "kat3_heading_en",
                "He said that he would go to the village and that the man had \
                 already told him the story before. She looked at him and said \
                 that she did not know what to do. "
                    .repeat(20),
                "\n## Chapter 1\n",
            ),
            (
                "kat3_heading_und",
                "12345 67890 !!! ??? ".repeat(20),
                "\n## 1\n",
            ),
        ];
        for (tag, raw, heading) in cases {
            let base = std::env::temp_dir().join(format!("shoya_{tag}_{pid}"));
            let _ = std::fs::remove_dir_all(&base);
            let ws = Workspace::new(base.clone(), 1);
            crate::workspace::translation::write_raw(&ws, 1, &raw).unwrap();
            let sample = sample_volume_raw(&ws);
            assert!(
                sample.contains(heading),
                "{tag}: expected heading {heading:?} in sample head {:?}",
                &sample[..sample.len().min(120)]
            );
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// TH instruction byte-identical to the pre-renderer match arm;
    /// EN+JP byte-identical; EN source → DE target names both correctly.
    #[test]
    fn prepass_instruction_names_source_and_target() {
        use crate::model::SourceLanguage;
        assert_eq!(
            prepass_instruction(TargetLanguage::Thai, &SourceLanguage::Japanese),
            "ตัวอย่างเนื้อหาต้นฉบับภาษาญี่ปุ่นจากหลายบทของเล่มนี้ ใช้สกัดข้อมูลอ้างอิงก่อนเริ่มแปล"
        );
        assert_eq!(
            prepass_instruction(TargetLanguage::English, &SourceLanguage::Japanese),
            "Japanese source samples from across this volume; extract reference data before English translation begins"
        );
        assert_eq!(
            prepass_instruction(TargetLanguage::German, &SourceLanguage::English),
            "English source samples from across this volume; extract reference data before German translation begins"
        );
        assert!(
            prepass_instruction(TargetLanguage::German, &SourceLanguage::Japanese)
                .contains("before German translation begins")
        );
    }
}
