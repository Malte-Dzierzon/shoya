/// Live diagnosis: translate the first untranslated Vol_01 chapter (ch_032)
/// of the real shelf project end to end with the real `config.json` + stored
/// OpenCode Go key. Opt-in — spends real budget:
/// `cargo test --release live_translate_single_untranslated_chapter -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "live: spends real OpenCode Go budget on one shelf chapter"]
async fn live_translate_single_untranslated_chapter() {
    use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl};
    use crate::llm::client::ClientSet;
    use crate::model::{AppEvent, EventTx, SourceLanguage, TargetLanguage};
    use crate::workspace::Workspace;
    use std::path::PathBuf;

    let cfg = crate::config::load();
    assert!(
        !cfg.models.translator.model.trim().is_empty(),
        "real config must define a translator model"
    );
    eprintln!(
        "live models: {}/{}/{}",
        cfg.models.translator.model, cfg.models.reviewer.model, cfg.models.orchestrator.model
    );
    eprintln!(
        "live cfg: max_attempts={} chunk_target={} first_token={}s",
        cfg.max_attempts, cfg.chunk_target_tokens, cfg.first_token_timeout_secs
    );
    let clients = ClientSet::build(&cfg).expect("real clients from stored keys");
    let Some(shelf) = std::env::var_os("SHOYA_LIVE_SHELF") else {
        eprintln!("SHOYA_LIVE_SHELF not set — opt-in live test skipped");
        return;
    };
    let root = PathBuf::from(shelf);
    let ws = Workspace::new(root, 1);
    let raw = std::fs::read_to_string(ws.raw(32)).expect("Vol_01/raw/ch_032.md present");
    assert!(!raw.trim().is_empty(), "raw chapter must not be empty");
    assert!(
        !ws.translated(32).exists(),
        "ch_032 already translated — pick the next missing chapter"
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients,
        ws: ws.clone(),
        models: cfg.models.clone(),
        cfg: cfg.clone(),
        target_language: TargetLanguage::German,
        source_language: SourceLanguage::English,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::default(),
    };
    let start = std::time::Instant::now();
    crate::agents::pipeline::run_pipeline(ctx, vec![32])
        .await
        .expect("live pipeline run");
    let elapsed = start.elapsed();

    // Drain events for token/cost totals + the decision path.
    let mut tokens_in = 0u64;
    let mut tokens_out = 0u64;
    let mut cost = 0.0f64;
    while let Ok(ev) = rx.try_recv() {
        match &ev {
            AppEvent::ChapterUsage { delta, .. } => {
                tokens_in += delta.tokens.prompt as u64;
                tokens_out += delta.tokens.completion as u64;
                cost += delta.cost_usd;
            }
            AppEvent::TranslatorReturned { tokens, .. } => {
                tokens_in += tokens.prompt as u64;
                tokens_out += tokens.completion as u64;
            }
            AppEvent::TranslatorRequested { chunk, attempt, .. } => {
                eprintln!("event: TranslatorRequested ch32 chunk{chunk} attempt{attempt}");
            }
            AppEvent::ChunkRetry {
                chunk,
                attempt,
                max,
                feedback,
                ..
            } => {
                eprintln!(
                    "event: ChunkRetry chunk{chunk} attempt{attempt}/{max} fb={:.120}",
                    feedback
                );
            }
            AppEvent::Error { context, msg } => {
                eprintln!("event: Error[{context}] {:.300}", msg);
            }
            _ => {}
        }
    }
    let out = std::fs::read_to_string(ws.translated(32)).expect("translation committed");
    let preview: String = out.lines().take(15).collect::<Vec<_>>().join("\n");
    eprintln!("live ch_032: {elapsed:?}, in={tokens_in} out={tokens_out} cost=${cost:.4}");
    eprintln!("preview:\n{preview}");
    assert!(
        !out.contains("ÜBERPRÜFUNG ERFORDERLICH"),
        "chapter needs no review: {preview}"
    );
}
