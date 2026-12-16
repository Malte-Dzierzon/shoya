//! Background glossary writer (M2): a process-wide single-writer task that
//! serializes every automatic glossary upsert.
//!
//! Parallel chunk commits each run their own orchestrator metadata turn, so
//! concurrent `upsert_glossary_term` calls used to interleave their
//! load/modify/save_all cycles on the same `GLOSSARY.md` and silently lose
//! terms ("translated but not inserted"). Every automatic write now flows
//! through one FIFO task that rebuilds the [`Workspace`] per job and calls
//! [`glossary::upsert_with_options`] with `force = false` — the exact same
//! guards (A–D) and the full compound `(norm(jp_term), norm(category))` key
//! as the direct path, so behavior is identical except for the serialization.
//! The blurb path (`top_k_terms_for_chunk`) is never touched.
//!
//! Backpressure: the queue is bounded ([`GLOSSARY_QUEUE_CAP`]); a full queue
//! falls back to the inline direct upsert in the caller and counts the event
//! (no loss, no hot-path stall). Outside a Tokio runtime there is no worker
//! and every call goes direct. Shutdown is implicit: dropping the last
//! sender reference ends the task after it drains.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::{mpsc, oneshot};

use crate::model::GlossaryTerm;
use crate::workspace::{Workspace, glossary};

/// Bounded queue depth (plan M2.1): full means inline fallback, never block.
pub const GLOSSARY_QUEUE_CAP: usize = 512;

/// One automatic glossary write. `first_seen_chapter` is already stamped on
/// `term` by the caller; the worker never invents terms.
pub struct GlossaryJob {
    pub root: PathBuf,
    pub vol_dir: PathBuf,
    pub term: GlossaryTerm,
}

struct Envelope {
    job: GlossaryJob,
    reply: oneshot::Sender<std::io::Result<glossary::GlossaryUpsertOutcome>>,
}

/// Process-wide single glossary writer. `Clone` shares the same queue.
#[derive(Clone)]
pub struct GlossaryWorker {
    tx: mpsc::Sender<Envelope>,
    submitted: Arc<AtomicU64>,
    inline_fallbacks: Arc<AtomicU64>,
}

impl GlossaryWorker {
    fn new(tx: mpsc::Sender<Envelope>) -> Self {
        Self {
            tx,
            submitted: Arc::new(AtomicU64::new(0)),
            inline_fallbacks: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Jobs accepted through the queue so far (diagnostics/testing).
    pub fn submitted(&self) -> u64 {
        self.submitted.load(Ordering::Relaxed)
    }

    /// Jobs written inline because the queue was full or the task was gone
    /// (diagnostics/testing; correctness is identical either way).
    pub fn inline_fallbacks(&self) -> u64 {
        self.inline_fallbacks.load(Ordering::Relaxed)
    }

    /// Enqueue an automatic upsert and await its outcome. Never blocks on a
    /// full queue: overflow (or a dead task) runs the same guarded upsert
    /// inline in the caller instead. The upsert is idempotent (merge by
    /// compound key), so a duplicate run after a half-applied write is safe.
    pub async fn upsert(
        &self,
        job: GlossaryJob,
    ) -> std::io::Result<glossary::GlossaryUpsertOutcome> {
        // Fallback copies: if the task dies between send and reply, the job
        // is gone with the envelope, so keep what the inline retry needs.
        let fallback_ws = Workspace {
            root: job.root.clone(),
            vol_dir: job.vol_dir.clone(),
        };
        let fallback_term = job.term.clone();
        let (reply_tx, reply_rx) = oneshot::channel();
        let env = Envelope {
            job,
            reply: reply_tx,
        };
        match self.tx.try_send(env) {
            Ok(()) => {
                self.submitted.fetch_add(1, Ordering::Relaxed);
                match reply_rx.await {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        self.inline_fallbacks.fetch_add(1, Ordering::Relaxed);
                        glossary::upsert_with_options(&fallback_ws, fallback_term, false)
                    }
                }
            }
            Err(mpsc::error::TrySendError::Full(env)) => self.inline_fallback_with(env.job),
            Err(mpsc::error::TrySendError::Closed(env)) => self.inline_fallback_with(env.job),
        }
    }

    fn inline_fallback_with(
        &self,
        job: GlossaryJob,
    ) -> std::io::Result<glossary::GlossaryUpsertOutcome> {
        self.inline_fallbacks.fetch_add(1, Ordering::Relaxed);
        let ws = Workspace {
            root: job.root,
            vol_dir: job.vol_dir,
        };
        glossary::upsert_with_options(&ws, job.term, false)
    }
}

async fn run(mut rx: mpsc::Receiver<Envelope>) {
    while let Some(env) = rx.recv().await {
        // Isolation-safe rebuild per call (the `WorkspaceTools` pattern):
        // no shared mutable workspace state crosses jobs.
        let ws = Workspace {
            root: env.job.root,
            vol_dir: env.job.vol_dir,
        };
        let outcome = glossary::upsert_with_options(&ws, env.job.term, false);
        // The caller went away: nothing left to report to.
        let _ = env.reply.send(outcome);
    }
}

/// The process-wide worker, spawned once under the current runtime.
/// `None` outside a Tokio runtime — and when the spawning runtime is gone
/// (its task died with it): callers then use the direct upsert, which is
/// the same guarded path, only without cross-task serialization.
pub fn shared() -> Option<GlossaryWorker> {
    static CELL: std::sync::OnceLock<GlossaryWorker> = std::sync::OnceLock::new();
    if let Some(worker) = CELL.get() {
        if worker.tx.is_closed() {
            return None;
        }
        return Some(worker.clone());
    }
    // No runtime here (sync context): no worker, direct upsert.
    if tokio::runtime::Handle::try_current().is_err() {
        return None;
    }
    Some(CELL.get_or_init(|| spawn().0).clone())
}

/// Spawn a worker on the current runtime without touching the process-wide
/// cell. Production uses [`shared`]; tests use this so parallel test
/// runtimes never share (and never inherit a dead) worker task.
pub(crate) fn spawn() -> (GlossaryWorker, tokio::task::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(GLOSSARY_QUEUE_CAP);
    let worker = GlossaryWorker::new(tx);
    let handle = tokio::spawn(run(rx));
    (worker, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ws(tag: &str) -> (PathBuf, Workspace) {
        let base = std::env::temp_dir().join(format!(
            "shoya-glossary-worker-{}-{}",
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Vol_01")).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    fn term(jp: &str, translated: &str, category: Option<&str>) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.to_string(),
            translated_term: translated.to_string(),
            romaji: None,
            category: category.map(str::to_string),
            gloss: None,
            policy: None,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected: None,
            do_not_translate: Some(false),
            first_seen_chapter: Some(1),
            ..Default::default()
        }
    }

    fn job(ws: &Workspace, term: GlossaryTerm) -> GlossaryJob {
        GlossaryJob {
            root: ws.root.clone(),
            vol_dir: ws.vol_dir.clone(),
            term,
        }
    }

    #[tokio::test]
    async fn worker_inserts_term_through_guarded_path() {
        let (base, ws) = temp_ws("insert");
        let (worker, _handle) = spawn();
        let outcome = worker
            .upsert(job(&ws, term("聖剣", "ดาบศักดิ์สิทธิ์", Some("item"))))
            .await
            .unwrap();
        assert!(matches!(outcome, glossary::GlossaryUpsertOutcome::Inserted));
        let terms = glossary::load(&ws);
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].translated_term, "ดาบศักดิ์สิทธิ์");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn worker_respects_protected_terms() {
        let (base, ws) = temp_ws("protected");
        glossary::upsert(
            &ws,
            GlossaryTerm {
                protected: Some(true),
                ..term("聖剣", "ดาบศักดิ์สิทธิ์", Some("item"))
            },
        )
        .unwrap();
        let (worker, _handle) = spawn();
        let outcome = worker
            .upsert(job(&ws, term("聖剣", "ดาบเทพ", Some("item"))))
            .await
            .unwrap();
        match outcome {
            glossary::GlossaryUpsertOutcome::Protected { existing, conflict } => {
                assert_eq!(existing.translated_term, "ดาบศักดิ์สิทธิ์");
                assert!(conflict);
            }
            other => panic!("expected Protected, got {other:?}"),
        }
        // Manual entry untouched.
        let terms = glossary::load(&ws);
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].translated_term, "ดาบศักดิ์สิทธิ์");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn worker_serializes_concurrent_upserts() {
        let (base, ws) = temp_ws("serial");
        let (worker, _handle) = spawn();
        let mut handles = Vec::new();
        for i in 0..16u32 {
            let w = worker.clone();
            let j = job(
                &ws,
                term(
                    &format!("用語{i:02}"),
                    &format!("คำศัพท์{i:02}"),
                    Some("item"),
                ),
            );
            handles.push(tokio::spawn(async move { w.upsert(j).await }));
        }
        for h in handles {
            let outcome = h.await.unwrap().unwrap();
            assert!(matches!(outcome, glossary::GlossaryUpsertOutcome::Inserted));
        }
        // No lost update: all 16 terms present.
        let terms = glossary::load(&ws);
        assert_eq!(terms.len(), 16);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn full_queue_falls_back_inline() {
        let (tx, _rx) = mpsc::channel::<Envelope>(1);
        // Fill the single slot with a job whose reply nobody reads, then the
        // worker under test has nowhere to send: every further job must go
        // inline instead of blocking.
        let (stuck_reply_tx, _stuck_reply_rx) = oneshot::channel();
        let (base, ws) = temp_ws("full");
        tx.try_send(Envelope {
            job: job(&ws, term("停滞", "หยุดนิ่ง", Some("item"))),
            reply: stuck_reply_tx,
        })
        .unwrap();
        let worker = GlossaryWorker::new(tx);
        let before = worker.inline_fallbacks();
        let outcome = worker
            .upsert(job(&ws, term("迅速", "รวดเร็ว", Some("item"))))
            .await
            .unwrap();
        assert!(matches!(outcome, glossary::GlossaryUpsertOutcome::Inserted));
        assert_eq!(worker.inline_fallbacks(), before + 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
