//! RAII call guards + the [`LlmClient`] decorator behind the debug bus.
//!
//! Split from [`crate::debug::bus`] to keep both modules under the size cap:
//! the bus owns records, snapshots and files; this module owns the live
//! guards the transports hold during a call.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;

use crate::debug::bus::{CallLive, DebugScope, Recorder, global};
use crate::llm::client::{LlmClient, Result as LlmResult};
use crate::llm::{ChatRequest, StreamDelta, Usage};

/// Per-call debug attribution. It travels beside the request (a task-local
/// set by [`with_scope`]) instead of on [`ChatRequest`], so the wire type
/// stays independent of the debug bus.
#[derive(Debug, Clone, Default)]
pub struct CallMeta {
    pub scope: DebugScope,
}

tokio::task_local! {
    static CALL_META: CallMeta;
}

impl CallMeta {
    /// The metadata of the enclosing [`with_scope`] call, or the default.
    pub fn current() -> Self {
        CALL_META.try_with(Clone::clone).unwrap_or_default()
    }
}

/// Run `f` with `scope` attached to every LLM call it awaits.
pub async fn with_scope<F: Future>(scope: Option<DebugScope>, f: F) -> F::Output {
    CALL_META
        .scope(
            CallMeta {
                scope: scope.unwrap_or_default(),
            },
            f,
        )
        .await
}

/// RAII guard for one LLM call. [`Drop`] closes an unfinished call as
/// abandoned so a cancelled task can never leak a row into the snapshot.
pub struct LlmCall {
    recorder: Recorder,
    id: String,
    live: Arc<CallLive>,
    finished: Arc<AtomicBool>,
}

impl LlmCall {
    pub(crate) fn new(recorder: Recorder, id: String, live: Arc<CallLive>) -> Self {
        Self {
            recorder,
            id,
            live,
            finished: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Account one streamed delta (content feeds the tok/s estimate).
    pub fn delta(&self, delta: &StreamDelta<'_>) {
        self.live.add_delta(delta);
    }

    pub fn finish(self, usage: Option<&Usage>, error: Option<String>) {
        self.recorder.finish_llm(&self, usage, error);
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn live(&self) -> &Arc<CallLive> {
        &self.live
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub(crate) fn mark_finished(&self) -> bool {
        self.finished
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

impl Drop for LlmCall {
    fn drop(&mut self) {
        if !self.is_finished() {
            self.recorder.finish_llm(
                self,
                None,
                Some("abandoned before the transport returned".to_string()),
            );
        }
    }
}

/// RAII guard for one tool execution.
pub struct ToolCall {
    recorder: Recorder,
    id: String,
    finished: Arc<AtomicBool>,
}

impl ToolCall {
    pub(crate) fn new(recorder: Recorder, id: String) -> Self {
        Self {
            recorder,
            id,
            finished: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn finish(self, ok: bool, detail: impl Into<String>) {
        self.recorder.finish_tool(&self, ok, detail.into());
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn mark_finished(&self) -> bool {
        self.finished
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

impl Drop for ToolCall {
    fn drop(&mut self) {
        if self
            .finished
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.recorder
                .finish_tool(self, false, "abandoned".to_string());
        }
    }
}

/// [`LlmClient`] decorator recording every call (counts + timings only).
/// Scheduler identity delegates to the inner client, so rate-limit gating
/// and failover keep working byte-identically.
pub struct DebugClient {
    inner: Arc<dyn LlmClient>,
    provider: &'static str,
    recorder: Recorder,
}

impl DebugClient {
    pub fn wrap(inner: Arc<dyn LlmClient>, provider: &'static str) -> Arc<dyn LlmClient> {
        Arc::new(Self {
            inner,
            provider,
            recorder: global().clone(),
        }) as Arc<dyn LlmClient>
    }

    #[cfg(test)]
    pub fn wrap_with(
        inner: Arc<dyn LlmClient>,
        provider: &'static str,
        recorder: Recorder,
    ) -> Arc<dyn LlmClient> {
        Arc::new(Self {
            inner,
            provider,
            recorder,
        }) as Arc<dyn LlmClient>
    }
}

#[async_trait]
impl LlmClient for DebugClient {
    async fn chat(&self, req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        let call = self
            .recorder
            .start_llm(self.provider, &req.model, &CallMeta::current(), false);
        match self.inner.chat(req).await {
            Ok(resp) => {
                let usage = resp.usage;
                call.finish(usage.as_ref(), None);
                Ok(resp)
            }
            Err(e) => {
                let msg = e.to_string();
                call.finish(None, Some(msg.clone()));
                Err(e)
            }
        }
    }

    fn scheduler_key(&self) -> String {
        self.inner.scheduler_key()
    }

    async fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut (dyn for<'a> FnMut(StreamDelta<'a>) + Send),
    ) -> LlmResult<crate::llm::ChatResponse> {
        let call = self
            .recorder
            .start_llm(self.provider, &req.model, &CallMeta::current(), true);
        let mut track = |delta: StreamDelta<'_>| {
            call.delta(&delta);
            on_delta(delta);
        };
        match self.inner.chat_stream(req, &mut track).await {
            Ok(resp) => {
                let usage = resp.usage;
                call.finish(usage.as_ref(), None);
                Ok(resp)
            }
            Err(e) => {
                let msg = e.to_string();
                call.finish(None, Some(msg.clone()));
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{FEED_FILE, SNAPSHOT_FILE};
    use crate::llm::providers::mock::MockClient;

    fn test_recorder(tag: &str) -> Recorder {
        let dir =
            std::env::temp_dir().join(format!("shoya-debugcalls-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Recorder::with_paths(dir.join(FEED_FILE), dir.join(SNAPSHOT_FILE))
    }

    #[tokio::test]
    async fn debug_client_records_start_and_finish() {
        let recorder = test_recorder("client");
        let inner = Arc::new(MockClient::default()) as Arc<dyn LlmClient>;
        let client = DebugClient::wrap_with(inner, "openrouter", recorder.clone());
        let req = ChatRequest::new("test/model", vec![crate::llm::Message::user("hi")]);
        let mut seen = String::new();
        let mut push = |d: StreamDelta<'_>| {
            if let StreamDelta::Content(t) = d {
                seen.push_str(t);
            }
        };
        let resp = with_scope(
            Some(DebugScope::new("translator").with_chapter(3)),
            client.chat_stream(&req, &mut push),
        )
        .await
        .unwrap();
        assert!(!seen.is_empty(), "mock streams content through the wrapper");
        assert!(resp.usage.is_some());

        let lines = recorder.feed_lines();
        assert!(lines.len() >= 2, "start + finish: {lines:?}");
        let start: crate::debug::bus::DebugRecord = serde_json::from_str(&lines[0]).unwrap();
        let finish: crate::debug::bus::DebugRecord =
            serde_json::from_str(&lines[lines.len() - 1]).unwrap();
        match (&start, &finish) {
            (
                crate::debug::bus::DebugRecord::LlmStarted {
                    provider,
                    model,
                    agent,
                    chapter,
                    ..
                },
                crate::debug::bus::DebugRecord::LlmFinished {
                    ok,
                    completion_tokens,
                    ..
                },
            ) => {
                assert_eq!(provider, "openrouter");
                assert_eq!(model, "test/model");
                assert_eq!(agent, "translator");
                assert_eq!(*chapter, Some(3));
                assert!(*ok);
                assert!(*completion_tokens > 0);
            }
            _ => panic!("unexpected record pair: {start:?} / {finish:?}"),
        }
        assert!(
            recorder.snapshot().active_calls.is_empty(),
            "finish clears the live row"
        );
    }
}
