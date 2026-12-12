//! Shared test doubles for the System One judgements: one fake
//! `DecisionsBackend` for every judgement's test module.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::llm::client::Result as ClientResult;
use crate::llm::decisions::{
    Answer, DecisionsBackend, DecisionsRequest, DecisionsResponse, DecisionsUsage, SystemOneHandle,
};
use crate::model::SystemOne;

/// Canned-answer `DecisionsBackend`: returns the same map on every call and
/// counts calls; `broken()` fails with a 503 instead.
pub struct FakeBackend {
    answers: BTreeMap<String, Answer>,
    calls: AtomicUsize,
    fail: bool,
    usage: DecisionsUsage,
}

impl FakeBackend {
    pub fn answering(answers: &[(&str, Answer)]) -> Self {
        Self::from_map(
            answers
                .iter()
                .map(|(k, a)| ((*k).to_string(), a.clone()))
                .collect(),
        )
    }

    /// Convenience for the common all-Noul shape.
    pub fn nouls(nouls: &[(&str, f64)]) -> Self {
        Self::from_map(
            nouls
                .iter()
                .map(|(k, p)| ((*k).to_string(), Answer::Noul { noul: *p }))
                .collect(),
        )
    }

    fn from_map(answers: BTreeMap<String, Answer>) -> Self {
        Self {
            answers,
            calls: AtomicUsize::new(0),
            fail: false,
            usage: DecisionsUsage::default(),
        }
    }

    pub fn broken() -> Self {
        Self {
            fail: true,
            ..Self::from_map(BTreeMap::new())
        }
    }

    pub fn without(mut self, key: &str) -> Self {
        self.answers.remove(key);
        self
    }
    pub fn with(mut self, key: &str, answer: Answer) -> Self {
        self.answers.insert(key.to_string(), answer);
        self
    }

    /// Reported usage for `decide` (tests pin the billed-token fold).
    pub fn usage(mut self, input_tokens: u32, output_tokens: u32) -> Self {
        self.usage = DecisionsUsage {
            input_tokens,
            output_tokens,
            cost: None,
            ..DecisionsUsage::default()
        };
        self
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

#[async_trait::async_trait]
impl DecisionsBackend for FakeBackend {
    async fn decide(&self, _req: &DecisionsRequest) -> ClientResult<DecisionsResponse> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            return Err(crate::llm::LlmError::Api {
                status: 503,
                message: "upstream down".to_string(),
            });
        }
        Ok(DecisionsResponse {
            answers: self.answers.clone(),
            usage: self.usage,
        })
    }
}

/// Pair a backend with `config`: returns the handle plus a typed clone of
/// the backend for call-count assertions.
pub fn handle(backend: FakeBackend, config: SystemOne) -> (SystemOneHandle, Arc<FakeBackend>) {
    let backend = Arc::new(backend);
    let handle = SystemOneHandle {
        backend: backend.clone(),
        config,
    };
    (handle, backend)
}

/// Same pairing when the caller already holds the backend in an `Arc`.
pub fn handle_arc(backend: &Arc<FakeBackend>, config: SystemOne) -> SystemOneHandle {
    SystemOneHandle {
        backend: backend.clone(),
        config,
    }
}
