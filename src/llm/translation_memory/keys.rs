use sha2::{Digest, Sha256};

use super::types::TmFuzzyBinding;
use crate::model::{AgentModel, SourceLanguage, TargetLanguage};

/// Normalize source text for keying: unify line endings, trim trailing
/// whitespace per line, and trim the whole text. Internal spacing and
/// blank-line structure stay significant — normalization must never merge
/// two texts a translator could render differently.
pub fn normalize_source(source: &str) -> String {
    source
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}
pub(crate) fn hash_fields(fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update((field.len() as u64).to_le_bytes());
        hasher.update(field.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// Hash of every non-source value that can change a rendering: style,
/// bible, the chunk-filtered reference context (glossary/characters the
/// chunk uses), continuity, source window, and POV. Any glossary or
/// bible change that affects this chunk changes the version.
pub fn context_version(
    style_md: &str,
    bible_md: &str,
    reference_ctx: &str,
    previous_translation: &[String],
    prev_source_tail: &str,
    next_source_head: &str,
    current_pov: Option<&str>,
) -> String {
    let mut fields: Vec<&str> = vec![
        style_md,
        bible_md,
        reference_ctx,
        prev_source_tail,
        next_source_head,
        current_pov.unwrap_or(""),
    ];
    fields.extend(previous_translation.iter().map(String::as_str));
    hash_fields(&fields)
}
/// Hash of the code-owned prompt surface that shapes a rendering but is
/// not input data: the core system prompt (language pack + source note)
/// and the strict output schema. Any prompt-pack edit (e.g. the DE pack)
/// or schema change changes this version and therefore the TM key, so
/// entries rendered under an older prompt never hit. Style and bible are
/// already covered by [`context_version`].
pub fn prompt_version(system_prompt: &str, schema: &str) -> String {
    hash_fields(&["shoya-tm-prompt-v1", system_prompt, schema])
}
/// Textless source-language code for project-level bindings
/// ([`fuzzy_binding`], the resume key): a known source contributes its
/// code; unresolved `Auto` binds the generic undetermined code `und`
/// (U5) — never the legacy `effective()` Japanese, so an Auto project
/// cannot silently share a TM/resume namespace with real `ja`
/// projects. [`tm_key`] is the text-bearing sibling and resolves per
/// chunk text instead.
pub(crate) fn source_code(source: SourceLanguage) -> String {
    source.code_or_undetermined().as_str().to_owned()
}
/// Exact-match TM key: SHA-256 hex over normalized source, source and
/// target language, provider + model id (+ effort), the context
/// version ([`context_version`]), and the prompt version
/// ([`prompt_version`]) — a prompt or schema change alone misses.
pub fn tm_key(
    source: &str,
    source_language: SourceLanguage,
    target_language: TargetLanguage,
    model: &AgentModel,
    context_version: &str,
    prompt_version: &str,
) -> String {
    let normalized = normalize_source(source);
    let provider = format!("{:?}", model.provider);
    let effort = model.effort.map(|e| e.as_str()).unwrap_or("");
    let source = source_language.resolve_for_text(source).as_str().to_owned();
    hash_fields(&[
        "shoya-tm-v1",
        &normalized,
        &source,
        target_language.code().as_str(),
        &provider,
        &model.model,
        effort,
        context_version,
        prompt_version,
    ])
}

/// Fuzzy binding for one translator render: the same discriminator
/// fields [`tm_key`] hashes (source code, target code, provider +
/// model + effort, prompt version), carried per entry since format
/// v3 so `suggest()` can filter exactly like the exact key. This
/// textless form binds `Auto` as `und` (see [`source_code`]) — kept
/// as the last resort for callers without chapter text. The live
/// chapter path binds through [`fuzzy_binding_for_code`] with the
/// chapter-start resolved code threaded via the snapshot, so an
/// Auto project with detectable text fuzzy-binds its detected code
/// (e.g. `ja` at store and query alike) instead of `und`. (Known
/// sources bind their code here exactly as in the exact key.)
pub fn fuzzy_binding(
    source_language: SourceLanguage,
    target_language: TargetLanguage,
    model: &AgentModel,
    prompt_version: &str,
) -> TmFuzzyBinding {
    fuzzy_binding_for_code(
        &source_code(source_language),
        target_language,
        model,
        prompt_version,
    )
}

/// Fuzzy binding from an already-resolved source code (the
/// chapter-start value threaded through the snapshot): every other
/// discriminator field matches [`fuzzy_binding`] exactly.
pub fn fuzzy_binding_for_code(
    source_code: &str,
    target_language: TargetLanguage,
    model: &AgentModel,
    prompt_version: &str,
) -> TmFuzzyBinding {
    TmFuzzyBinding {
        source_code: source_code.to_string(),
        target_code: target_language.code().to_string(),
        prompt_version: prompt_version.to_string(),
        provider: format!("{:?}", model.provider),
        model: model.model.clone(),
        effort: model.effort.map(|e| e.as_str()).unwrap_or("").to_string(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::translation_memory::test_support::{key_with, key_with_prompt, model};
    use crate::model::LanguageCode;

    #[test]
    fn normalization_unifies_line_endings_and_trailing_space() {
        assert_eq!(normalize_source("a  \r\nb\t\r\n"), normalize_source("a\nb"));
        assert_eq!(normalize_source("a\nb"), "a\nb");
        assert_ne!(normalize_source("a b"), normalize_source("a  b"));
    }

    #[test]
    fn key_changes_with_glossary_bible_version_model_and_languages() {
        let v1 = context_version("style", "bible v1", "glossary: A", &[], "", "", None);
        let renamed = context_version("style", "bible v1", "glossary: B", &[], "", "", None);
        let new_bible = context_version("style", "bible v2", "glossary: A", &[], "", "", None);
        assert_ne!(v1, renamed, "glossary rename must change the version");
        assert_ne!(v1, new_bible, "bible change must change the version");

        let base = key_with("source", &v1);
        assert_eq!(base, key_with("source\r\n", &v1), "normalized source");
        assert_ne!(base, key_with("source", &renamed));
        assert_ne!(base, key_with("source", &new_bible));
        assert_ne!(base, key_with("other source", &v1));
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::Japanese,
                TargetLanguage::German,
                &model("other/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::English,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        assert_ne!(
            base,
            tm_key(
                "source",
                SourceLanguage::Japanese,
                TargetLanguage::Thai,
                &model("test/model"),
                &v1,
                &prompt_version("pack", "schema")
            )
        );
        // Prompt-pack or schema edits must invalidate: same source and
        // context, new prompt version → miss.
        let de_pack_v2 = prompt_version("pack v2 (DE pack edit)", "schema");
        assert_ne!(
            base,
            key_with_prompt("source", &v1, &de_pack_v2),
            "prompt-pack change must change the key"
        );
        let schema_v2 = prompt_version("pack", "schema v2");
        assert_ne!(
            base,
            key_with_prompt("source", &v1, &schema_v2),
            "schema change must change the key"
        );
        assert_eq!(
            base,
            key_with_prompt("source", &v1, &prompt_version("pack", "schema"))
        );
    }

    #[test]
    fn tm_key_resolves_auto_from_text_and_binds_und_textless() {
        let v1 = context_version("style", "bible", "glossary: A", &[], "", "", None);
        let pv = prompt_version("pack", "schema");
        let jp_text = "彼女は笑った。強い光が差した。";
        // Auto + detectable text resolves by detection, not by guessing.
        assert_eq!(
            tm_key(
                jp_text,
                SourceLanguage::Auto,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &pv
            ),
            tm_key(
                jp_text,
                SourceLanguage::Japanese,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &pv
            )
        );
        // Auto + undecidable text binds `und`, never a silent `ja`.
        assert_ne!(
            tm_key(
                "12345",
                SourceLanguage::Auto,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &pv
            ),
            tm_key(
                "12345",
                SourceLanguage::Japanese,
                TargetLanguage::German,
                &model("test/model"),
                &v1,
                &pv
            )
        );
        assert_eq!(source_code(SourceLanguage::Auto), "und");
        assert_eq!(source_code(SourceLanguage::Japanese), "ja");
    }
    #[test]
    fn fuzzy_binding_for_code_uses_threaded_code() {
        let pv = prompt_version("pack", "schema");
        let threaded = fuzzy_binding_for_code(
            LanguageCode::JA.as_str(),
            TargetLanguage::German,
            &model("test/model"),
            &pv,
        );
        assert_eq!(threaded.source_code, "ja");
        // Textless last resort unchanged: Auto binds `und`, Known its code.
        assert_eq!(
            fuzzy_binding(
                SourceLanguage::Auto,
                TargetLanguage::German,
                &model("test/model"),
                &pv,
            )
            .source_code,
            "und"
        );
        assert_eq!(
            fuzzy_binding(
                SourceLanguage::Japanese,
                TargetLanguage::German,
                &model("test/model"),
                &pv,
            )
            .source_code,
            "ja"
        );
    }
}
