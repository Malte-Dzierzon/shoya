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
/// Effective source-language code for a [`SourceLanguage`] (`Auto`
/// resolves through `effective()`). Single source for the TM exact
/// key, the fuzzy binding and the resume key — do not re-map elsewhere.
pub(crate) fn source_code(source: SourceLanguage) -> String {
    match source.effective().known_code() {
        Some(code) => code.as_str().to_owned(),
        None => "ja".to_owned(),
    }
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
    let source = source_code(source_language);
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
/// fields [`tm_key`] hashes (effective source code — `Auto` resolves
/// through `effective()`, never a hardcoded `"ja"` at the call site —
/// target code, provider + model + effort, prompt version), carried
/// per entry since format v3 so `suggest()` can filter exactly like
/// the exact key. The caller passes its already-resolved
/// `SourceLanguage`; an `Auto` project therefore binds the effective
/// language its exact key used.
pub fn fuzzy_binding(
    source_language: SourceLanguage,
    target_language: TargetLanguage,
    model: &AgentModel,
    prompt_version: &str,
) -> TmFuzzyBinding {
    TmFuzzyBinding {
        source_code: source_code(source_language).to_string(),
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
}
