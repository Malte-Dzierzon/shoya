//! One-off Translator calls for synopsis and title fields.
//!
//! Rerolls raise temperature for variety.

use crate::agents::prompts::language::{fill, noted_profile_for};
use crate::agents::prompts::translator_system_for_source;
use crate::llm::client::{LlmClient, LlmError, Result};
use crate::llm::structured::{chat_structured, translator_schema_for};
use crate::llm::{ChatRequest, Message, Usage};
use crate::model::SourceLanguage;
use crate::model::{DomainProfile, TargetLanguage, TranslatorOut};

/// Map a reroll attempt to a capped sampling temperature.
pub fn reroll_temperature(attempt: u32) -> f32 {
    match attempt {
        0 => 0.3,
        1 => 0.5,
        2 => 0.7,
        _ => 0.9,
    }
}

/// Synopsis instruction from the target profile's texts (U2): the
/// `{TARGET}` placeholder names the actual target language — DE/FR and
/// generic codes no longer receive the English synopsis instruction.
fn synopsis_instruction(target_language: TargetLanguage) -> String {
    let profile = noted_profile_for(target_language.code());
    fill(
        profile.user_texts.synopsis_instruction,
        &[("{TARGET}", &*profile.label_en)],
    )
}

/// Title instruction from the target profile's texts (U2, same `{TARGET}`
/// rule as [`synopsis_instruction`]).
fn title_instruction(target_language: TargetLanguage) -> String {
    let profile = noted_profile_for(target_language.code());
    fill(
        profile.user_texts.title_instruction,
        &[("{TARGET}", &*profile.label_en)],
    )
}

/// Translate source synopsis text into the selected target language.
pub async fn translate_synopsis(
    client: &dyn LlmClient,
    model: &str,
    target_language: TargetLanguage,
    raw: &str,
    temperature: f32,
) -> Result<(String, Usage)> {
    let instruction = synopsis_instruction(target_language);
    let user = format!(
        "<<VOLUME_SYNOPSIS_JP: {instruction}>>\n\
         {raw}\n\
         <<END_VOLUME_SYNOPSIS_JP>>",
        raw = raw.trim(),
    );

    let req = ChatRequest {
        model: model.to_string(),
        messages: vec![
            Message::system(translator_system_for_source(
                target_language,
                SourceLanguage::detect(raw),
            )),
            Message::user(user),
        ],
        temperature: Some(temperature),
        ..ChatRequest::default()
    };

    let (out, usage) = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("synopsis")),
        chat_structured::<TranslatorOut>(
            client,
            req,
            "translation_result",
            translator_schema_for(DomainProfile::Literary, target_language),
            2,
        ),
    )
    .await?;
    // Treat cut-off or empty completions as failures.
    let translated = out.translated_text.trim().to_string();
    if translated.is_empty() {
        return Err(LlmError::Api {
            status: 0,
            message: "translator returned an empty synopsis".to_string(),
        });
    }
    Ok((translated, usage))
}

/// Translate a novel title into one target-language line.
pub async fn translate_title(
    client: &dyn LlmClient,
    model: &str,
    target_language: TargetLanguage,
    raw: &str,
    temperature: f32,
) -> Result<(String, Usage)> {
    let instruction = title_instruction(target_language);
    let user = format!(
        "<<NOVEL_TITLE_JP: {instruction}>>\n\
         {raw}\n\
         <<END_NOVEL_TITLE_JP>>",
        raw = raw.trim(),
    );

    let req = ChatRequest {
        model: model.to_string(),
        messages: vec![
            Message::system(translator_system_for_source(
                target_language,
                SourceLanguage::detect(raw),
            )),
            Message::user(user),
        ],
        temperature: Some(temperature),
        ..ChatRequest::default()
    };

    let (out, usage) = crate::debug::calls::with_scope(
        Some(crate::debug::bus::DebugScope::new("synopsis")),
        chat_structured::<TranslatorOut>(
            client,
            req,
            "translation_result",
            translator_schema_for(DomainProfile::Literary, target_language),
            2,
        ),
    )
    .await?;
    let translated = out
        .translated_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if translated.is_empty() {
        return Err(LlmError::Api {
            status: 0,
            message: "translator returned an empty title".to_string(),
        });
    }
    Ok((translated, usage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::mock::MockClient;

    #[test]
    fn reroll_temperature_rises_then_caps() {
        assert!(reroll_temperature(0) < reroll_temperature(1));
        assert!(reroll_temperature(1) < reroll_temperature(2));
        assert_eq!(reroll_temperature(3), reroll_temperature(9));
        assert!(reroll_temperature(9) <= 0.9);
    }

    #[tokio::test]
    async fn translate_title_returns_single_line_thai() {
        let client = MockClient::new("เงาแห่ง\nราตรี");
        let (translated, usage) =
            translate_title(&client, "shoya/mock", TargetLanguage::Thai, "夜の影", 0.3)
                .await
                .unwrap();
        assert_eq!(translated, "เงาแห่ง ราตรี");
        assert!(usage.total_tokens > 0);
    }

    #[tokio::test]
    async fn translate_synopsis_returns_thai() {
        let client = MockClient::new("เรื่องย่อภาษาไทย");
        let (translated, usage) = translate_synopsis(
            &client,
            "shoya/mock",
            TargetLanguage::Thai,
            "原文のあらすじ",
            0.3,
        )
        .await
        .unwrap();
        assert_eq!(translated, "เรื่องย่อภาษาไทย");
        assert!(usage.total_tokens > 0);
    }

    /// TH/EN instructions byte-identical to the pre-renderer match arms;
    /// DE/FR/generic name their own target (U2, P1 analog).
    #[test]
    fn synopsis_and_title_instructions_name_actual_target() {
        assert_eq!(
            synopsis_instruction(TargetLanguage::Thai),
            "นี่คือเรื่องย่อของทั้งเล่ม แปลเป็นภาษาไทยที่สละสลวยและเป็นธรรมชาติ คงสาระให้ครบถ้วน"
        );
        assert_eq!(
            synopsis_instruction(TargetLanguage::English),
            "Translate this volume synopsis into concise, polished, natural English for light-novel readers while preserving every material plot point"
        );
        assert_eq!(
            title_instruction(TargetLanguage::Thai),
            "นี่คือชื่อเรื่องของไลท์โนเวล แปลเป็นชื่อภาษาไทยที่เป็นธรรมชาติและน่าสนใจ คงความหมายและอารมณ์ของต้นฉบับ ตอบเป็นชื่อเรื่องบรรทัดเดียว ไม่ต้องอธิบาย"
        );
        assert_eq!(
            title_instruction(TargetLanguage::English),
            "Translate this light-novel title into one natural, appealing English title that preserves the meaning, hook, and tone; return the title only"
        );
        for (target, label) in [
            (TargetLanguage::German, "German"),
            (TargetLanguage::French, "French"),
        ] {
            let syn = synopsis_instruction(target);
            assert!(
                syn.contains(label) && !syn.contains("English"),
                "{target:?}: {syn}"
            );
            let title = title_instruction(target);
            assert!(
                title.contains(label) && !title.contains("English"),
                "{target:?}: {title}"
            );
        }
        let generic = TargetLanguage::new(crate::model::LanguageCode::new("xx").unwrap());
        assert!(synopsis_instruction(generic).contains("natural xx"));
        assert!(title_instruction(generic).contains("appealing xx title"));
    }
}
