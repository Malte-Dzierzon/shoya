//! Active-provider readout for the ops failover rotator.
//!
//! Read-only: the TUI renders which provider serves calls right now, the
//! rotator (`ops/model_rotator.py`) is the only writer. Every shape
//! mismatch degrades to `None` — a missing or corrupt state file never
//! disturbs the run panel.

/// `provider` or `provider:model` from a `failover_state.json` document.
pub fn parse_active_provider(text: &str) -> Option<String> {
    let doc: serde_json::Value = serde_json::from_str(text).ok()?;
    let active = doc.get("active")?;
    let provider = active.get("provider")?.as_str()?;
    let provider = provider.trim();
    if provider.is_empty() {
        return None;
    }
    let model = active
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .trim();
    if model.is_empty() {
        return Some(provider.to_string());
    }
    Some(format!("{provider}:{model}"))
}

/// The currently serving provider, or `None` when the rotator never ran.
pub fn active_provider() -> Option<String> {
    let path = crate::config::config_dir().join("failover_state.json");
    let text = std::fs::read_to_string(path).ok()?;
    parse_active_provider(&text)
}

#[cfg(test)]
mod tests {
    use super::parse_active_provider;

    #[test]
    fn parses_provider_and_model() {
        let text = r#"{"active":{"provider":"open-router","model":"x/y"},
            "updated":"s","reason":"http 429","history":[]}"#;
        assert_eq!(
            parse_active_provider(text).as_deref(),
            Some("open-router:x/y")
        );
    }

    #[test]
    fn provider_without_model_still_reads() {
        let text = r#"{"active":{"provider":"google"}}"#;
        assert_eq!(parse_active_provider(text).as_deref(), Some("google"));
    }

    #[test]
    fn corrupt_or_empty_state_reads_as_none() {
        for text in [
            "",
            "not json",
            "{}",
            r#"{"active":{}}"#,
            r#"{"active":{"provider":"  "}}"#,
            r#"{"active":{"provider":42}}"#,
        ] {
            assert_eq!(parse_active_provider(text), None, "input: {text}");
        }
    }
}
