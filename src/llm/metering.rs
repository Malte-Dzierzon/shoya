//! Prefix-hash cache metering: correlate the provider-reported cached-token
//! share ([`Usage::cached_tokens`]) with the static system prefix a request
//! actually sent.
//!
//! The fingerprint covers only the leading `system` messages — per the
//! KV-cache contract (`AGENT.md` §2.4) those carry the static style/bible
//! text every chunk of a run shares, so identical fingerprints across calls
//! mean the cacheable prefix did not drift. Dynamic user/tool content is
//! never hashed. This module only measures: it never alters a request, and
//! recording is best-effort (a poisoned lock recovers instead of failing).

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::llm::{ChatRequest, Message, Role, Usage};

/// Fingerprint of a request's static system prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefixFingerprint {
    /// First 8 bytes (little-endian) of the SHA-256 over the leading system
    /// messages; see [`prefix_fingerprint`].
    pub hash: u64,
    /// How many leading `system` messages fed the hash.
    pub system_messages: usize,
    /// Total content chars of those messages.
    pub system_chars: usize,
}

impl PrefixFingerprint {
    /// Fixed-width hex form, for log lines and map keys.
    pub fn hex(&self) -> String {
        format!("{:016x}", self.hash)
    }
}

/// Hash the leading consecutive `system` messages of `messages`.
///
/// Each message is length-prefixed before hashing, so boundaries between
/// messages cannot be smeared into a different prefix with the same bytes.
/// Hashing stops at the first non-`system` message: everything after it is
/// per-call content and must not move the fingerprint.
pub fn prefix_fingerprint(messages: &[Message]) -> PrefixFingerprint {
    let mut hasher = Sha256::new();
    let mut system_messages = 0usize;
    let mut system_chars = 0usize;
    for message in messages {
        if message.role != Role::System {
            break;
        }
        let content = message.content.as_deref().unwrap_or("");
        hasher.update(b"system");
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(content.as_bytes());
        system_messages += 1;
        system_chars += content.chars().count();
    }
    let digest = hasher.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    PrefixFingerprint {
        hash: u64::from_le_bytes(first),
        system_messages,
        system_chars,
    }
}

/// Aggregated cache counters for one prefix fingerprint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrefixStats {
    /// Successful responses carrying a usage record under this prefix.
    pub requests: u64,
    /// Sum of `prompt_tokens` over those responses.
    pub prompt_tokens: u64,
    /// Sum of [`Usage::cached_tokens`] over those responses.
    pub cached_tokens: u64,
}

impl PrefixStats {
    /// Cached share of prompt tokens, `0.0` before any prompt token arrives.
    pub fn cache_hit_rate(&self) -> f64 {
        if self.prompt_tokens == 0 {
            0.0
        } else {
            self.cached_tokens as f64 / self.prompt_tokens as f64
        }
    }
}

/// Per-prefix aggregation of cache metering. Keyed by fingerprint hex so
/// snapshots sort deterministically.
#[derive(Debug, Clone, Default)]
pub struct CacheMeter {
    by_prefix: BTreeMap<String, PrefixStats>,
}

impl CacheMeter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one metered response into its prefix bucket (saturating adds).
    pub fn record(&mut self, fingerprint: &PrefixFingerprint, usage: &Usage) {
        let entry = self.by_prefix.entry(fingerprint.hex()).or_default();
        entry.requests = entry.requests.saturating_add(1);
        entry.prompt_tokens = entry
            .prompt_tokens
            .saturating_add(u64::from(usage.prompt_tokens));
        entry.cached_tokens = entry
            .cached_tokens
            .saturating_add(u64::from(usage.cached_tokens()));
    }

    /// `(prefix hex, stats)` pairs in ascending hex order.
    pub fn snapshot(&self) -> Vec<(String, PrefixStats)> {
        self.by_prefix
            .iter()
            .map(|(hex, stats)| (hex.clone(), *stats))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.by_prefix.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_prefix.is_empty()
    }
}

static GLOBAL_METER: LazyLock<Mutex<CacheMeter>> = LazyLock::new(|| Mutex::new(CacheMeter::new()));

fn global_meter() -> &'static Mutex<CacheMeter> {
    &GLOBAL_METER
}

/// Meter one successful response: fingerprint `req`'s system prefix, fold
/// `usage` into the global registry, and leave one `cache-meter` line in the
/// wire-debug log. A missing usage record (endpoint reported none) meters
/// nothing — there is no cached share to attribute.
pub fn record_response(req: &ChatRequest, usage: Option<&Usage>) {
    let Some(usage) = usage else {
        return;
    };
    let fingerprint = prefix_fingerprint(&req.messages);
    {
        // Short lock, never held across an await; a poisoned lock recovers
        // its data instead of dropping the measurement path.
        let mut meter = global_meter()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        meter.record(&fingerprint, usage);
    }
    crate::llm::debug_log::append(&format!(
        "cache-meter prefix={} system_msgs={} system_chars={} prompt_tokens={} cached_tokens={}",
        fingerprint.hex(),
        fingerprint.system_messages,
        fingerprint.system_chars,
        usage.prompt_tokens,
        usage.cached_tokens(),
    ));
}

/// Snapshot of the process-global meter: `(prefix hex, stats)` pairs in
/// ascending hex order. This is the production read path for pipeline
/// telemetry and the debug snapshot; empty until the first metered
/// response lands.
pub fn global_snapshot() -> Vec<(String, PrefixStats)> {
    global_meter()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(specs: &[(&str, &str)]) -> Vec<Message> {
        specs
            .iter()
            .map(|(role, text)| match *role {
                "system" => Message::system(*text),
                "assistant" => Message::assistant(*text),
                _ => Message::user(*text),
            })
            .collect()
    }

    #[test]
    fn fingerprint_ignores_dynamic_tail() {
        let a = messages(&[("system", "style"), ("user", "chunk one")]);
        let b = messages(&[("system", "style"), ("user", "chunk two")]);
        assert_eq!(prefix_fingerprint(&a), prefix_fingerprint(&b));
    }

    #[test]
    fn fingerprint_tracks_system_drift_and_stops_at_first_non_system() {
        let base = messages(&[("system", "style A"), ("user", "x")]);
        let drifted = messages(&[("system", "style B"), ("user", "x")]);
        assert_ne!(
            prefix_fingerprint(&base).hash,
            prefix_fingerprint(&drifted).hash
        );

        // A system message after a user turn is not part of the KV prefix.
        let late = messages(&[("user", "x"), ("system", "style A")]);
        let fp = prefix_fingerprint(&late);
        assert_eq!(fp.system_messages, 0);
        assert_eq!(fp.system_chars, 0);
    }

    #[test]
    fn fingerprint_is_boundary_safe() {
        let split = messages(&[("system", "ab"), ("system", "c")]);
        let joined = messages(&[("system", "abc")]);
        assert_ne!(
            prefix_fingerprint(&split).hash,
            prefix_fingerprint(&joined).hash
        );
    }

    #[test]
    fn meter_aggregates_per_prefix_with_hit_rate() {
        let fp = prefix_fingerprint(&messages(&[("system", "style")]));
        let mut meter = CacheMeter::new();
        assert!(meter.is_empty());
        meter.record(
            &fp,
            &Usage {
                prompt_tokens: 100,
                prompt_tokens_details: Some(crate::llm::PromptTokensDetails { cached_tokens: 80 }),
                ..Usage::default()
            },
        );
        meter.record(
            &fp,
            &Usage {
                prompt_tokens: 100,
                cache_read_input_tokens: 20,
                ..Usage::default()
            },
        );
        assert_eq!(meter.len(), 1);
        let snapshot = meter.snapshot();
        let [(hex, stats)] = snapshot.as_slice() else {
            panic!("one prefix bucket");
        };
        assert_eq!(hex, &fp.hex());
        assert_eq!(stats.requests, 2);
        assert_eq!(stats.prompt_tokens, 200);
        assert_eq!(stats.cached_tokens, 100);
        assert_eq!(stats.cache_hit_rate(), 0.5);
    }

    #[test]
    fn record_response_without_usage_meters_nothing() {
        let req = ChatRequest::new("m", messages(&[("system", "style")]));
        record_response(&req, None);
    }
}
