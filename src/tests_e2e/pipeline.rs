use super::*;

fn build_sample_epub(path: &std::path::Path) {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    let file = std::fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let add = |zip: &mut ZipWriter<std::fs::File>, name: &str, bytes: &[u8]| {
        zip.start_file(name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    };

    add(&mut zip, "META-INF/container.xml", br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#);

    add(
        &mut zip,
        "OEBPS/content.opf",
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Test Novel</dc:title>
    <dc:creator>Author</dc:creator>
    <dc:language>ja</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="img1" href="images/pic.png" media-type="image/png"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
  </spine>
</package>"#
            .as_bytes(),
    );

    add(
        &mut zip,
        "OEBPS/ch1.xhtml",
        r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>第一章</title></head>
<body>
<p>これは<ruby>漢字<rt>かんじ</rt></ruby>のテストです。</p>
<p><b>太字</b>と<i>斜体</i>。</p>
<p>「こんにちは」と彼は言った。</p>
<p><img src="images/pic.png" alt="x"/></p>
</body></html>"#
            .as_bytes(),
    );

    add(
        &mut zip,
        "OEBPS/images/pic.png",
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\x00fake-png-bytes",
    );

    zip.finish().unwrap();
}

#[tokio::test]
async fn end_to_end_import_and_mock_translate() {
    use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_pipeline};
    use crate::llm::mock::MockClient;
    use crate::workspace::Workspace;

    // Unique scratch dir keyed on pid (no Date/rand available).
    let base = std::env::temp_dir().join(format!("shoya_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let work = base.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let epub_path = base.join("sample.epub");
    build_sample_epub(&epub_path);

    let project_root = base.join("test-novel");
    let images_dir = project_root.join("images");

    let (book, media) =
        crate::epub::import::import_with_media(&epub_path, &work, &images_dir, "images")
            .expect("import_with_media");
    let order = book.reading_order_paths();
    assert_eq!(order.len(), 1, "one spine content doc");

    crate::workspace::scaffold::create_project(
        &project_root,
        "Test Novel",
        &ModelSet::default(),
        1,
    )
    .expect("create_project");
    let ws = Workspace::new(project_root.clone(), 1);

    let doc_path = order[0];
    let xhtml = std::fs::read_to_string(book.disk_path(doc_path)).unwrap();
    let dir = crate::epub::paths::dir_of(doc_path);
    let mut image_map = std::collections::HashMap::new();
    let resolved = crate::epub::paths::resolve_href(&dir, "images/pic.png");
    if let Some(basename) = media.by_resolved_path.get(&resolved) {
        image_map.insert("images/pic.png".to_string(), basename.clone());
    }
    let md = crate::cleanse::xhtml_to_markdown(&xhtml, &image_map);

    assert!(md.contains("漢字 (かんじ)"), "ruby merged: {md}");
    assert!(md.contains("**太字**"), "bold converted: {md}");
    assert!(
        md.contains('“') && md.contains('”'),
        "JP quotes → Thai quotes: {md}"
    );
    assert!(
        md.contains("![Illustration](../../images/pic.png)"),
        "image link: {md}"
    );

    crate::workspace::translation::write_raw(&ws, 1, &md).unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: crate::llm::ClientSet::single(
            Arc::new(MockClient::default()) as Arc<dyn crate::llm::client::LlmClient>
        ),
        ws,
        models: ModelSet::default(),
        cfg: AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    run_pipeline(ctx, vec![1]).await.expect("run_pipeline");

    // Last UsageUpdate must carry BYOK-aware running totals.
    let mut last_run = None;
    let mut chapter_delta = None;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            crate::model::AppEvent::UsageUpdate { run, .. } => last_run = Some(run),
            crate::model::AppEvent::ChapterUsage { chapter: 1, delta } => {
                chapter_delta = Some(delta)
            }
            _ => {}
        }
    }
    let last_run = last_run.expect("at least one UsageUpdate emitted");
    assert!(
        last_run.cost_usd > 0.0,
        "run cost should accumulate from API usage, got {}",
        last_run.cost_usd
    );
    assert!(
        last_run.tokens.total > 0,
        "run token total should accumulate"
    );

    let delta = chapter_delta.expect("ChapterUsage emitted for chapter 1");
    assert!(delta.cost_usd > 0.0 && delta.tokens.total > 0);

    let vol_data = crate::workspace::volume::load(&Workspace::new(project_root.clone(), 1));
    let ch1 = vol_data
        .chapter_usage
        .get("1")
        .expect("chapter 1 usage persisted");
    assert!(
        ch1.cost_usd > 0.0 && ch1.tokens.total > 0,
        "persisted per-chapter usage should be nonzero: {ch1:?}"
    );

    let translated = project_root.join("Vol_01/translated/ch_001.md");
    let out = std::fs::read_to_string(&translated).expect("translated file written");
    assert!(out.contains("honya:chunk"), "chunk marker present: {out}");
    assert!(out.contains("ข้อความแปลจำลอง"), "mock Thai appended: {out}");
    let vol_md = std::fs::read_to_string(project_root.join("Vol_01/VOLUME.md")).unwrap();
    assert!(vol_md.contains("Usage & Cost"), "usage table rendered");

    // Re-scan proves per-project cost survives across sessions.
    let projects = crate::workspace::scan::scan_projects(&base);
    let project = projects
        .iter()
        .find(|p| p.dir == project_root)
        .expect("project re-scanned");
    let scanned = project.volumes[0]
        .chapters
        .iter()
        .find(|c| c.number == 1)
        .expect("chapter 1 scanned");
    let approx = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(approx(scanned.usage.cost_usd, ch1.cost_usd));
    assert_eq!(scanned.usage.tokens.total, ch1.tokens.total);
    assert!(approx(
        project.volumes[0].usage_total().cost_usd,
        ch1.cost_usd
    ));
    assert!(approx(project.usage_total().cost_usd, ch1.cost_usd));

    {
        use crate::export::{EpubOptions, ExportFormat, export_volume, gather_for_language};
        let ws = Workspace::new(project_root.clone(), 1);
        let vol = &project.volumes[0];
        // W4-3: the mock pipeline leaves the chapter NeedsReview, so EPUB
        // export must refuse loudly (gate pinned in epub unit tests); a
        // human clearing the flag via consistency scan / repair is simulated
        // below to keep exercising the happy-path export + reimport.
        let flagged = gather_for_language(
            &ws,
            &project.title,
            &project.id,
            1,
            vol.label.clone(),
            &vol.chapters,
            crate::model::TargetLanguage::Thai,
        )
        .await;
        let (tx_g, _rxg) = tokio::sync::mpsc::unbounded_channel();
        let gate_err = export_volume(
            &ws,
            flagged,
            &[ExportFormat::Epub],
            &EventTx(tx_g),
            EpubOptions::default(),
        )
        .await
        .expect_err("EPUB export must refuse NeedsReview prose");
        assert!(
            gate_err.to_string().contains("NeedsReview"),
            "gate names the reason: {gate_err:#}"
        );
        let mut cleared = vol.chapters.clone();
        for c in &mut cleared {
            if c.status == crate::model::ChapterStatus::NeedsReview {
                c.status = crate::model::ChapterStatus::Done;
            }
        }
        let exbook = gather_for_language(
            &ws,
            &project.title,
            &project.id,
            1,
            vol.label.clone(),
            &cleared,
            crate::model::TargetLanguage::Thai,
        )
        .await;
        let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
        let (paths, _warnings, _epub_telemetry) = export_volume(
            &ws,
            exbook,
            &[
                ExportFormat::Markdown,
                ExportFormat::Epub,
                ExportFormat::Docx,
            ],
            &EventTx(tx2),
            EpubOptions::default(),
        )
        .await
        .expect("export_volume");

        assert_eq!(paths.len(), 3, "one file per requested format");
        for p in &paths {
            let meta = std::fs::metadata(p).expect("export file exists");
            assert!(meta.len() > 0, "export file non-empty: {}", p.display());
            assert!(
                p.parent().is_some_and(|d| d.ends_with("exports")),
                "export lands under exports/: {}",
                p.display()
            );
        }
        let epub = paths
            .iter()
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("epub"))
            .expect("epub produced");
        let reimport = base.join("reexport_work");
        let reimported =
            crate::epub::import::import_epub(epub, &reimport).expect("re-import exported epub");
        assert!(!reimported.spine.is_empty(), "exported epub has a spine");
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// A Translator stream that gets cut off mid-JSON (provider truncation / hitting a
/// token ceiling) must NOT sink the whole chapter. The streamed `translated_text`
/// captured before the cutoff is salvaged onto disk flagged `[REVIEW NEEDED]`, so the
/// run completes and a human can finish that one chunk — never `bail!` with nothing.
#[tokio::test]
async fn partial_translator_stream_is_salvaged_as_needs_review() {
    use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_pipeline};
    use crate::llm::client::{LlmClient, Result as LlmResult};
    use crate::llm::{ChatRequest, ChatResponse, Choice, ResponseFormat, ResponseMessage, Usage};
    use crate::model::AppEvent;
    use crate::workspace::Workspace;
    use async_trait::async_trait;

    const PARTIAL: &str = "สวัสดีนี่คือบทแปลที่ถูกตัดกลางคัน";

    /// Returns a `translation_result` whose JSON is truncated mid-`translated_text`
    /// (no closing quote/brace), mirroring a real stream cutoff. Note the schema-order
    /// violation (`continuity_notes`/`new_characters` first) seen in the wild.
    struct TruncatingTranslatorClient;

    #[async_trait]
    impl LlmClient for TruncatingTranslatorClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<ChatResponse> {
            let schema_name = match &req.response_format {
                Some(ResponseFormat::JsonSchema { json_schema }) => Some(json_schema.name.as_str()),
                _ => None,
            };
            let content = match schema_name {
                Some("translation_result") => format!(
                    "{{\"continuity_notes\":[],\"new_characters\":[],\"new_terms\":[],\
                     \"thought_process\":{{\"scene_analysis\":\"a\",\"glossary_check\":\"b\"}},\
                     \"translated_text\":\"{PARTIAL}"
                ),
                Some("review_result") => "{\"status\":\"approve\",\"feedback\":[]}".to_string(),
                _ => "(mock)".to_string(),
            };
            Ok(ChatResponse {
                id: Some("mock".to_string()),
                model: Some("shoya/mock".to_string()),
                choices: vec![Choice {
                    index: 0,
                    message: ResponseMessage {
                        role: Some("assistant".to_string()),
                        content: Some(content),
                        tool_calls: None,
                    },
                    // A length-capped provider reports "length"; the JSON is truncated
                    // either way, which is what drives the recovery path.
                    finish_reason: Some("length".to_string()),
                }],
                usage: Some(Usage {
                    prompt_tokens: 10,
                    completion_tokens: 5,
                    total_tokens: 15,
                    cost: 0.001,
                    cost_details: None,
                    ..Default::default()
                }),
                service_tier: None,
            })
        }
    }

    let base = std::env::temp_dir().join(format!("shoya_partial_salvage_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project_root = base.join("novel");
    std::fs::create_dir_all(&project_root).unwrap();
    crate::workspace::scaffold::create_project(
        &project_root,
        "Salvage Test",
        &ModelSet::default(),
        1,
    )
    .expect("create_project");
    let ws = Workspace::new(project_root.clone(), 1);
    crate::workspace::translation::write_raw(&ws, 1, "# 第一章\n\nこれはテストの文章です。")
        .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: crate::llm::ClientSet::single(
            Arc::new(TruncatingTranslatorClient) as Arc<dyn LlmClient>
        ),
        ws,
        models: ModelSet::default(),
        cfg: AppConfig::default(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    // Must complete by salvaging, never bail the chapter on a cut-off stream.
    run_pipeline(ctx, vec![1])
        .await
        .expect("run_pipeline salvages the partial instead of bailing");

    let mut needs_review = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::ChunkNeedsReview { chapter: 1, .. } = ev {
            needs_review = true;
        }
    }
    assert!(needs_review, "a ChunkNeedsReview event was emitted");

    let translated = std::fs::read_to_string(project_root.join("Vol_01/translated/ch_001.md"))
        .expect("translated file written despite the cutoff");
    assert!(
        translated.contains(PARTIAL),
        "salvaged partial Thai landed on disk: {translated}"
    );
    assert!(
        translated.contains(crate::workspace::translation::REVIEW_NEEDED_MARKER),
        "salvaged chunk is flagged for manual review: {translated}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// In a multi-volume project, chapter numbers collide across volumes (each `Vol_NN`
/// has its own `ch_001`). A pipeline event must update the *running* volume's
/// chapter (recorded in the checkpoint), never another volume's same-numbered one —
/// even when the cursor (active volume) has moved elsewhere mid-run.
#[test]
fn pipeline_events_route_to_the_running_volume() {
    use crate::app::ActiveProject;
    use crate::model::{
        AppEvent, Chapter, ChapterKind, ChapterStatus, ModelSet, Project, UsageStats, Volume,
    };
    use crate::workspace::Workspace;
    use crate::workspace::session::SessionCheckpoint;

    let dir = std::env::temp_dir().join(format!("shoya_route_vol_{}", std::process::id()));
    let mk_ch = |n: u32| Chapter {
        number: n,
        title: format!("ch{n}"),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Pending,
        source_segments: 1,
        total_chunks: 0,
        committed_chunks: 0,
        skipped_chunks: 0,
        last_run: None,
        usage: UsageStats::default(),
        spine_hrefs: Vec::new(),
    };
    let project = Project {
        id: "novel".to_string(),
        dir: dir.clone(),
        title: "Novel".to_string(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        domain: crate::model::DomainProfile::Literary,
        created: None,
        touched: None,
        volumes: vec![
            Volume {
                number: 1,
                dir: dir.join("Vol_01"),
                label: None,
                chapters: vec![mk_ch(1), mk_ch(2)],
            },
            Volume {
                number: 2,
                dir: dir.join("Vol_02"),
                label: None,
                chapters: vec![mk_ch(1), mk_ch(2)],
            },
        ],
        models: None,
    };
    let mut app = fresh_app();
    app.active = Some(ActiveProject {
        project,
        workspace: Workspace::new(dir.clone(), 1),
        clients: None,
        models: ModelSet::default(),
        vol: 1, // cursor/active volume is Vol.01 ...
    });
    // ... but the in-flight run targets Vol.02.
    app.active_run = Some(SessionCheckpoint::new(
        dir.clone(),
        "novel".to_string(),
        "Novel".to_string(),
        2,
        vec![1],
    ));

    app.on_app_event(AppEvent::ChapterCompleted { chapter: 1 });

    let status = |app: &App, vol: u32, ch: u32| {
        app.active
            .as_ref()
            .unwrap()
            .project
            .volumes
            .iter()
            .find(|v| v.number == vol)
            .unwrap()
            .chapters
            .iter()
            .find(|c| c.number == ch)
            .unwrap()
            .status
    };
    assert_eq!(
        status(&app, 2, 1),
        ChapterStatus::Done,
        "the running volume's chapter is updated"
    );
    assert_eq!(
        status(&app, 1, 1),
        ChapterStatus::Pending,
        "the other volume's same-numbered chapter is untouched"
    );
}

/// Shift-T must re-queue a chapter whose translated file is missing chunks even
/// when its status scans as Done — the legacy shape: chunk markers but no
/// chunks-total marker, from a run interrupted before that marker existed.
#[test]
fn whole_volume_translate_requeues_legacy_partial_chapter() {
    use crate::app::Action;
    use crate::model::{Chapter, ChapterKind, ChapterStatus, Project, UsageStats, Volume};
    use crate::workspace::Workspace;

    let dir = std::env::temp_dir().join(format!("shoya_vol_partial_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::new(dir.clone(), 1);

    let cfg = AppConfig {
        chunk_target_tokens: 4,
        chunk_hard_cap_tokens: 8,
        ..AppConfig::default()
    };
    // Eight distinct ~350-token paragraphs: above the short-chapter rule
    // (≤2200 tokens or ≤6 paragraphs stays whole) so the fixture still
    // chunks into several pieces at this tiny budget.
    let raw = format!(
        "# 第一章\n\n{}",
        (1..=8)
            .map(|i| format!("第{i}文目。{}", "つづきのぶんしょうです。".repeat(25)))
            .collect::<Vec<_>>()
            .join("\n\n")
    );
    crate::workspace::translation::write_raw(&ws, 1, &raw).unwrap();
    let n_chunks = crate::agents::chunk::chunk_chapter(
        &raw,
        cfg.chunk_target_tokens,
        cfg.chunk_hard_cap_tokens,
    )
    .len();
    assert!(n_chunks >= 2, "fixture must chunk into several pieces");

    // Legacy partial: only chunk 0 committed, no chunks-total marker → a scan
    // derives Done for this file.
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    std::fs::write(ws.translated(1), "<!-- honya:chunk 0 -->\nประโยคแรก\n\n").unwrap();
    assert_eq!(
        crate::workspace::scan::derive_status(&dir.join("Vol_01"), 1, ChapterKind::Prose),
        ChapterStatus::Done,
        "legacy partial files scan as Done — exactly why Shift-T must check disk"
    );

    let chapter = Chapter {
        number: 1,
        title: "第一章".to_string(),
        kind: ChapterKind::Prose,
        status: ChapterStatus::Done,
        source_segments: 6,
        total_chunks: 0,
        committed_chunks: 1,
        skipped_chunks: 0,
        last_run: None,
        usage: UsageStats::default(),
        spine_hrefs: Vec::new(),
    };
    let active = ActiveProject {
        project: Project {
            id: "novel".to_string(),
            dir: dir.clone(),
            title: "Novel".to_string(),
            translated_title: String::new(),
            target_language: TargetLanguage::Thai,
            source_language: crate::model::SourceLanguage::Auto,
            domain: crate::model::DomainProfile::Literary,
            created: None,
            touched: None,
            volumes: vec![Volume {
                number: 1,
                dir: dir.join("Vol_01"),
                label: None,
                chapters: vec![chapter],
            }],
            models: None,
        },
        workspace: ws.clone(),
        clients: Some(crate::llm::ClientSet::single(
            Arc::new(crate::llm::mock::MockClient::default())
                as Arc<dyn crate::llm::client::LlmClient>,
        )),
        models: ModelSet::default(),
        vol: 1,
    };

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(EventTx(tx), cfg);
    app.active = Some(active);
    app.screen = Screen::Project;

    // Shift-T on the volume row: the Done-scanning chapter is still incomplete on
    // disk, so the confirm must offer to queue it (not "already fully translated").
    app.on_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::SHIFT));
    match &app.overlay {
        Overlay::Modal(d) => {
            assert!(
                d.body.contains("Queue 1 chapter(s)"),
                "partial chapter must be queued: {}",
                d.body
            );
            match &d.confirm {
                Action::StartTranslation { chapters } => assert_eq!(chapters, &vec![1]),
                other => panic!("expected StartTranslation, got {other:?}"),
            }
        }
        other => panic!("expected confirm modal, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// U13 Generic-E2E (PLAN Fertigkriterium): a generic project runs
/// end-to-end against a mock LLM whose `translation_result` payload
/// carries neither `pov` nor `new_characters` — the chapter commits, no
/// roster/bible files are created, and no fake characters appear.
#[tokio::test]
async fn generic_e2e_without_literary_schema_fields_commits_without_roster() {
    use crate::agents::pipeline::{ChapterQueue, PipelineCtx, RunControl, run_pipeline};
    use crate::llm::mock::MockClient;
    use crate::workspace::Workspace;

    let base = std::env::temp_dir().join(format!("shoya_generic_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project_root = base.join("generic-doc");

    let mut mock = MockClient::new("Der Bericht wurde geprüft und freigegeben.");
    mock.omit_literary_fields = true;

    crate::workspace::scaffold::create_project_for_language_domain(
        &project_root,
        "Bericht",
        &ModelSet::default(),
        1,
        TargetLanguage::German,
        crate::model::DomainProfile::Generic,
    )
    .expect("generic scaffold");
    assert!(
        !project_root.join("CHARACTERS.md").exists(),
        "generic scaffold must not create a roster"
    );

    let ws = Workspace::new(project_root.clone(), 1);
    crate::workspace::translation::write_raw(
        &ws,
        1,
        "# Bericht\n\nDie Brücke wurde im Jahr 2024 geprüft. Der Ausschuss stimmte zu.\n",
    )
    .unwrap();

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = PipelineCtx {
        clients: crate::llm::ClientSet::single(
            Arc::new(mock) as Arc<dyn crate::llm::client::LlmClient>
        ),
        ws,
        models: ModelSet::default(),
        cfg: AppConfig::default(),
        target_language: TargetLanguage::German,
        source_language: crate::model::SourceLanguage::German,
        tx: EventTx(tx),
        ctl: RunControl::new(),
        queue: ChapterQueue::new(vec![]),
    };
    run_pipeline(ctx, vec![1])
        .await
        .expect("generic run_pipeline");

    let translated = project_root.join("Vol_01/translated/ch_001.md");
    let out = std::fs::read_to_string(&translated).expect("generic chapter committed");
    assert!(out.contains("honya:chunk"), "chunk marker present: {out}");
    assert!(
        out.contains("Der Bericht wurde geprüft und freigegeben."),
        "mock generic translation committed: {out}"
    );
    assert!(
        !project_root.join("CHARACTERS.md").exists(),
        "no roster file after the generic run (no fake characters)"
    );
    assert!(
        !project_root.join("Vol_01/VOLUME_BIBLE.md").exists(),
        "no volume bible in generic mode"
    );

    let projects = crate::workspace::scan::scan_projects(&base);
    let project = projects
        .iter()
        .find(|p| p.dir == project_root)
        .expect("generic project re-scanned");
    assert!(
        !project.domain.is_literary(),
        "scan carries the generic profile"
    );

    let _ = std::fs::remove_dir_all(&base);
}
