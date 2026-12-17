use std::collections::BTreeMap;

use serde_json::Value;

use super::catalog::{ModelInfo, ModelsError};
use crate::model::Provider;

/// Parse one provider list response body. Public so pickers/tests can
/// validate a recorded payload without a second network-shaped code path.
pub fn parse_models_response(
    provider: Provider,
    value: &Value,
) -> Result<Vec<ModelInfo>, ModelsError> {
    let models = match provider {
        Provider::Google => parse_google(value),
        Provider::Cloudflare => parse_cloudflare(value),
        _ => parse_openai_compatible(value),
    };
    let models = dedup_sort(models);
    if models.is_empty() {
        return Err(ModelsError::Empty { provider });
    }
    Ok(models)
}
pub(super) fn dedup_sort(models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut by_id: BTreeMap<String, ModelInfo> = BTreeMap::new();
    for m in models {
        if !m.id.is_empty() {
            by_id.entry(m.id.clone()).or_insert(m);
        }
    }
    by_id.into_values().collect()
}
fn str_field<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}
fn context_field(obj: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_u64).filter(|n| *n > 0))
}
/// OpenAI-compatible shape: `{"data":[{"id","name","context_length"}]}` —
/// shared by OpenRouter, Tokenrouter and OpenCodeGo.
fn parse_openai_compatible(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = str_field(item, &["id"])?;
            Some(ModelInfo {
                label: str_field(item, &["name"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(item, &["context_length", "max_context_length"]),
            })
        })
        .collect()
}
/// Google shape: `{"models":[{"name":"models/<id>","displayName",
/// "inputTokenLimit"}], "nextPageToken"}` (pagination handled by caller).
fn parse_google(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id_owned: String;
            let id: &str = match str_field(item, &["baseModelId"]) {
                Some(b) => b,
                None => {
                    let raw = str_field(item, &["name"])?;
                    id_owned = raw.strip_prefix("models/").unwrap_or(raw).to_string();
                    &id_owned
                }
            };
            if id.is_empty() {
                return None;
            }
            Some(ModelInfo {
                label: str_field(item, &["displayName"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(item, &["inputTokenLimit"]),
            })
        })
        .collect()
}
/// Cloudflare Workers AI shape: `{"success":true,"result":[{...}],
/// "result_info":{...}}`. Result rows carry the `@cf/...` id in `name`
/// (and a UUID in `id`), so prefer `name`; fall back to `id`.
fn parse_cloudflare(value: &Value) -> Vec<ModelInfo> {
    let Some(items) = value.get("result").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = str_field(item, &["name", "id"])?;
            Some(ModelInfo {
                label: str_field(item, &["name", "id"]).unwrap_or(id).to_string(),
                id: id.to_string(),
                context: context_field(
                    item,
                    &["context_length", "context_window", "max_context_length"],
                ),
            })
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;

    #[test]
    fn parses_openai_compatible_sample() {
        let v: Value = serde_json::json!({
            "object": "list",
            "data": [
                {"id": "google/gemini-3.5-flash", "name": "Gemini 3.5 Flash", "context_length": 1048576},
                {"id": "deepseek-v3.2"},
                {"id": "google/gemini-3.5-flash", "name": "dup"},
                {"name": "no id"}
            ]
        });
        let got = parse_models_response(Provider::OpenRouter, &v).expect("parses");
        assert_eq!(
            got,
            vec![
                ModelInfo {
                    id: "deepseek-v3.2".into(),
                    label: "deepseek-v3.2".into(),
                    context: None,
                },
                ModelInfo {
                    id: "google/gemini-3.5-flash".into(),
                    label: "Gemini 3.5 Flash".into(),
                    context: Some(1_048_576),
                },
            ]
        );
    }
    #[test]
    fn parses_google_sample_stripping_models_prefix() {
        let v: Value = serde_json::json!({
            "models": [
                {"name": "models/gemini-3.5-flash", "baseModelId": "gemini-3.5-flash", "displayName": "Gemini 3.5 Flash", "inputTokenLimit": 1048576},
                {"name": "models/gemini-3.5-flash-preview-0514", "baseModelId": "gemini-3.5-flash", "displayName": "dup by baseModelId"},
                {"name": "models/text-embedding-004", "baseModelId": "text-embedding-004", "inputTokenLimit": 2048},
                {"displayName": "unnamed"}
            ],
            "nextPageToken": "tok2"
        });
        let got = parse_models_response(Provider::Google, &v).expect("parses");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "gemini-3.5-flash");
        assert_eq!(got[0].label, "Gemini 3.5 Flash");
        assert_eq!(got[0].context, Some(1_048_576));
        assert_eq!(got[1].label, "text-embedding-004");
    }
    #[test]
    fn parses_cloudflare_sample_preferring_name_over_uuid() {
        let v: Value = serde_json::json!({
            "success": true,
            "result": [
                {"id": "9d1c0f00-uuid", "name": "@cf/meta/llama-3.1-8b-instruct"},
                {"id": "@cf/mistral/mistral-7b-instruct-v0.1"}
            ],
            "result_info": {"page": 1, "per_page": 100, "total_pages": 1}
        });
        let got = parse_models_response(Provider::Cloudflare, &v).expect("parses");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "@cf/meta/llama-3.1-8b-instruct");
        assert_eq!(got[0].label, "@cf/meta/llama-3.1-8b-instruct");
        assert_eq!(got[0].context, None);
        assert_eq!(got[1].id, "@cf/mistral/mistral-7b-instruct-v0.1");
    }
    #[test]
    fn empty_payload_is_an_error_not_an_empty_list() {
        let v: Value = serde_json::json!({"data": []});
        assert!(matches!(
            parse_models_response(Provider::OpenCodeGo, &v),
            Err(ModelsError::Empty {
                provider: Provider::OpenCodeGo
            })
        ));
    }
}
