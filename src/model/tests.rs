//! Model unit tests (from model.rs; unchanged).

use super::*;
use std::path::PathBuf;
fn ch(number: u32, kind: ChapterKind, status: ChapterStatus) -> Chapter {
    Chapter {
        number,
        title: String::new(),
        kind,
        status,
        source_segments: 0,
        total_chunks: 0,
        committed_chunks: 0,
        skipped_chunks: 0,
        last_run: None,
        usage: UsageStats::default(),
        spine_hrefs: Vec::new(),
    }
}

fn project(volumes: Vec<Vec<Chapter>>) -> Project {
    Project {
        id: "p".into(),
        dir: PathBuf::from("/tmp/p"),
        title: "p".into(),
        translated_title: String::new(),
        target_language: TargetLanguage::Thai,
        source_language: crate::model::SourceLanguage::Auto,
        created: None,
        touched: None,
        volumes: volumes
            .into_iter()
            .enumerate()
            .map(|(i, chapters)| Volume {
                number: i as u32 + 1,
                dir: PathBuf::from("/tmp/p"),
                label: None,
                chapters,
            })
            .collect(),
        models: None,
    }
}

#[test]
fn draft_when_nothing_translated() {
    let p = project(vec![vec![
        ch(1, ChapterKind::Prose, ChapterStatus::Pending),
        ch(2, ChapterKind::Prose, ChapterStatus::Pending),
    ]]);
    let pr = p.translation_progress();
    assert_eq!(pr.status, ProjectStatus::Draft);
    assert_eq!((pr.done, pr.total), (0, 2));
}

#[test]
fn in_progress_when_some_done_or_active() {
    let partial = project(vec![vec![
        ch(1, ChapterKind::Prose, ChapterStatus::Done),
        ch(2, ChapterKind::Prose, ChapterStatus::Pending),
    ]]);
    assert_eq!(
        partial.translation_progress().status,
        ProjectStatus::InProgress
    );

    let running = project(vec![vec![
        ch(1, ChapterKind::Prose, ChapterStatus::Translating),
        ch(2, ChapterKind::Prose, ChapterStatus::Pending),
    ]]);
    assert_eq!(
        running.translation_progress().status,
        ProjectStatus::InProgress
    );
}

#[test]
fn done_spans_all_volumes_and_ignores_non_prose() {
    // Image-only / empty pages don't gate completion; NeedsReview counts as done.
    let p = project(vec![
        vec![
            ch(1, ChapterKind::Prose, ChapterStatus::Done),
            ch(2, ChapterKind::ImageOnly, ChapterStatus::Pending),
        ],
        vec![ch(1, ChapterKind::Prose, ChapterStatus::NeedsReview)],
    ]);
    let pr = p.translation_progress();
    assert_eq!(pr.status, ProjectStatus::Done);
    assert_eq!((pr.done, pr.total), (2, 2));
}

#[test]
fn second_volume_pending_keeps_project_in_progress() {
    // Finishing vol 1 but adding an untranslated vol 2 is not "done".
    let p = project(vec![
        vec![ch(1, ChapterKind::Prose, ChapterStatus::Done)],
        vec![ch(1, ChapterKind::Prose, ChapterStatus::Pending)],
    ]);
    assert_eq!(p.translation_progress().status, ProjectStatus::InProgress);
}

#[test]
fn legacy_string_config_deserializes_to_openrouter_agent() {
    // Pre-multi-provider configs stored each agent as a bare model-id string.
    let json = r#""google/gemini-3-flash-preview""#;
    let a: AgentModel = serde_json::from_str(json).unwrap();
    assert_eq!(a.provider, Provider::OpenRouter);
    assert_eq!(a.model, "google/gemini-3-flash-preview");
    assert_eq!(a.effort, None);
}

#[test]
fn full_agent_object_round_trips() {
    let a = AgentModel::new(
        Provider::Tokenrouter,
        "google/gemini-3-flash-preview",
        Some(Effort::High),
    );
    let json = serde_json::to_string(&a).unwrap();
    let back: AgentModel = serde_json::from_str(&json).unwrap();
    assert_eq!(a, back);
    // Provider serializes kebab-case, effort lowercase.
    assert!(json.contains("\"tokenrouter\""));
    assert!(json.contains("\"high\""));
}

#[test]
fn cloudflare_provider_round_trips() {
    let a = AgentModel::new(Provider::Cloudflare, "@cf/meta/llama-3.1-8b-instruct", None);
    let json = serde_json::to_string(&a).unwrap();
    let back: AgentModel = serde_json::from_str(&json).unwrap();
    assert_eq!(back.provider, Provider::Cloudflare);
    assert_eq!(back.model, "@cf/meta/llama-3.1-8b-instruct");
    assert!(json.contains("\"cloudflare\""));
}

#[test]
fn system_one_round_trips_and_defaults_to_off() {
    let g = SystemOne::default();
    assert!(!g.enabled, "System One must be opt-in as a whole");
    assert_eq!(g.review_gate, ReviewGateMode::Off);
    assert_eq!(g.provider, DecisionsProvider::OpenRouter);
    assert_eq!(g.model, "typesafe/jev-1.13");
    assert!(
        g.audit,
        "features are pre-armed so one switch turns the suite on"
    );
    assert!(
        !g.feature(SystemOneFeature::Audit),
        "a pre-armed feature stays inert while the master switch is off"
    );
    assert!(!g.any_feature_on());

    let json = serde_json::to_string(&g).unwrap();
    assert_eq!(serde_json::from_str::<SystemOne>(&json).unwrap(), g);
    assert!(json.contains("\"open-router\""));

    let standalone = SystemOne {
        enabled: true,
        review_gate: ReviewGateMode::Standalone,
        provider: DecisionsProvider::TypeSafe,
        model: "jev-latest".to_string(),
        min_confidence: 0.65,
        ..SystemOne::default()
    };
    let json = serde_json::to_string(&standalone).unwrap();
    assert!(json.contains("\"standalone\""));
    assert!(json.contains("\"type-safe\""));
    assert_eq!(
        serde_json::from_str::<SystemOne>(&json).unwrap(),
        standalone
    );
}

#[test]
fn master_switch_gates_every_feature() {
    let mut s = SystemOne {
        enabled: true,
        review_gate: ReviewGateMode::Gate,
        ..SystemOne::default()
    };
    assert!(SystemOneFeature::ALL.iter().all(|f| s.feature(*f)));
    assert_eq!(s.review_gate_mode(), ReviewGateMode::Gate);

    s.enabled = false;
    assert!(
        SystemOneFeature::ALL.iter().all(|f| !s.feature(*f)),
        "the master switch must override every per-feature toggle"
    );
    assert_eq!(s.review_gate_mode(), ReviewGateMode::Off);
    assert!(!s.any_feature_on());
}

#[test]
fn individual_features_toggle_independently() {
    let mut s = SystemOne {
        enabled: true,
        ..SystemOne::default()
    };
    *s.feature_mut(SystemOneFeature::Segmentation) = false;
    assert!(!s.feature(SystemOneFeature::Segmentation));
    assert!(s.feature(SystemOneFeature::Audit));
    assert!(
        s.any_feature_on(),
        "one feature off must not disarm the rest"
    );
}

/// A config written before System One existed must still load, with it off.
#[test]
fn config_without_system_one_still_loads() {
    let cfg: AppConfig = serde_json::from_str(
        r#"{"models":{"orchestrator":"a","translator":"b","reviewer":"c"},
            "max_attempts":3,"chunk_target_tokens":1000,"chunk_hard_cap_tokens":1200,
            "continuity_sentences":10,"parallel_lookahead":true,
            "referer":null,"title":null}"#,
    )
    .unwrap();
    assert!(!cfg.system_one.enabled);
    assert_eq!(cfg.system_one.review_gate, ReviewGateMode::Off);
    assert_eq!(cfg.system_one.model, "typesafe/jev-1.13");
    assert!(cfg.typesafe_api_key.is_none());
}

/// The pre-`system_one` `review_gate` block keeps its gate and gains nothing
/// else — an upgrade must never silently start making extra calls.
#[test]
fn legacy_review_gate_block_migrates_without_arming_new_features() {
    let cfg: AppConfig = serde_json::from_str(
        r#"{"models":{"orchestrator":"a","translator":"b","reviewer":"c"},
            "max_attempts":3,"chunk_target_tokens":1000,"chunk_hard_cap_tokens":1200,
            "continuity_sentences":10,"parallel_lookahead":true,
            "referer":null,"title":null,
            "review_gate":{"mode":"standalone","provider":"type-safe",
                           "model":"jev-latest","min_confidence":0.7}}"#,
    )
    .unwrap();
    let s = &cfg.system_one;
    assert!(s.enabled, "a configured gate stays on across the upgrade");
    assert_eq!(s.review_gate, ReviewGateMode::Standalone);
    assert_eq!(s.provider, DecisionsProvider::TypeSafe);
    assert_eq!(s.model, "jev-latest");
    assert!((s.min_confidence - 0.7).abs() < 1e-9);
    assert!(
        SystemOneFeature::ALL.iter().all(|f| !s.feature(*f)),
        "judgements added after the config was written must default off"
    );
}

/// The same legacy block with the gate off must not turn the master switch on.
#[test]
fn legacy_review_gate_off_stays_entirely_off() {
    let cfg: AppConfig = serde_json::from_str(
        r#"{"models":{"orchestrator":"a","translator":"b","reviewer":"c"},
            "max_attempts":3,"chunk_target_tokens":1000,"chunk_hard_cap_tokens":1200,
            "continuity_sentences":10,"parallel_lookahead":true,
            "referer":null,"title":null,"review_gate":{"mode":"off"}}"#,
    )
    .unwrap();
    assert!(!cfg.system_one.enabled);
    assert!(!cfg.system_one.any_feature_on());
}

/// A malformed threshold must not wedge a judgement permanently open or shut.
#[test]
fn confidence_threshold_is_clamped() {
    let mut g = SystemOne {
        min_confidence: 4.2,
        ..SystemOne::default()
    };
    assert_eq!(g.confidence_threshold(), 1.0);
    g.min_confidence = -1.0;
    assert_eq!(g.confidence_threshold(), 0.0);
}

#[test]
fn agent_model_remembers_model_per_provider() {
    assert_eq!(Provider::OpenCodeGo.default_model(), "deepseek-v3.2");
    let mut a = AgentModel::openrouter("openrouter/model");
    a.switch_provider(Provider::Cloudflare, None);
    assert_eq!(a.model, Provider::Cloudflare.default_model());

    a.set_model("@cf/custom/model");
    a.switch_provider(Provider::OpenRouter, None);
    assert_eq!(a.model, "openrouter/model");

    a.switch_provider(Provider::Cloudflare, None);
    assert_eq!(a.model, "@cf/custom/model");
}

#[test]
fn provider_model_memory_round_trips() {
    let mut a = AgentModel::openrouter("openrouter/model");
    a.switch_provider(Provider::Cloudflare, None);
    a.set_model("@cf/custom/model");

    let json = serde_json::to_string(&a).unwrap();
    let back: AgentModel = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back.provider_models
            .get(&Provider::OpenRouter)
            .map(String::as_str),
        Some("openrouter/model")
    );
    assert_eq!(
        back.provider_models
            .get(&Provider::Cloudflare)
            .map(String::as_str),
        Some("@cf/custom/model")
    );
}

#[test]
fn object_defaults_provider_and_effort_when_omitted() {
    let a: AgentModel = serde_json::from_str(r#"{"model":"x"}"#).unwrap();
    assert_eq!(a.provider, Provider::OpenRouter);
    assert_eq!(a.effort, None);
}

#[test]
fn reasoning_param_maps_effort_or_is_none() {
    assert!(AgentModel::openrouter("x").reasoning_param().is_none());
    let p = AgentModel::new(Provider::OpenRouter, "x", Some(Effort::Xhigh))
        .reasoning_param()
        .unwrap();
    assert_eq!(p, serde_json::json!({"effort": "xhigh"}));
}

#[test]
fn legacy_modelset_with_bare_strings_still_loads() {
    // A whole ModelSet written by an old build (all strings, no `refine`).
    let json = r#"{
        "orchestrator": "a/o",
        "translator": "a/t",
        "reviewer": "a/r"
    }"#;
    let ms: ModelSet = serde_json::from_str(json).unwrap();
    assert_eq!(ms.translator, AgentModel::openrouter("a/t"));
    assert_eq!(ms.refine, default_refine_model()); // serde default fills it
}

#[test]
fn legacy_upstream_config_parses_losslessly() {
    // Old build: ModelSet without `refine`, agents as bare strings,
    // `target_language` instead of `preferred_language`, no opencode keys,
    // no `service_tier`, no `system_one`.
    let cfg: AppConfig = serde_json::from_str(
        r#"{"models":{"orchestrator":"a/o","translator":"a/t","reviewer":"a/r"},
            "max_attempts":5,"chunk_target_tokens":1000,"chunk_hard_cap_tokens":1200,
            "continuity_sentences":10,
            "target_language":"thai",
            "referer":"https://github.com/altqx/shoya","title":"shoya",
            "api_key":"sk-test"}"#,
    )
    .unwrap();
    assert_eq!(cfg.models.orchestrator, AgentModel::openrouter("a/o"));
    assert_eq!(cfg.models.translator, AgentModel::openrouter("a/t"));
    assert_eq!(cfg.models.reviewer, AgentModel::openrouter("a/r"));
    assert_eq!(cfg.models.refine, default_refine_model());
    assert_eq!(cfg.max_attempts, 5);
    assert_eq!(cfg.preferred_language, TargetLanguage::Thai);
    assert_eq!(cfg.api_key.as_deref(), Some("sk-test"));
    assert!(cfg.opencode_api_key.is_none());
    assert!(cfg.service_tier.is_none());
    assert!(!cfg.system_one.enabled);
}

#[test]
fn app_config_defaults_missing_preferred_language_to_german() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value.as_object_mut().unwrap().remove("preferred_language");

    let cfg: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(cfg.preferred_language, TargetLanguage::German);
}

#[test]
fn source_language_detect_label_and_serde() {
    assert_eq!(SourceLanguage::Japanese.label(), "Japanese");
    assert_eq!(SourceLanguage::English.raw_label(), "English (Source)");
    assert_eq!(SourceLanguage::default(), SourceLanguage::Auto);
    assert_eq!(
        SourceLanguage::detect("彼女は笑った。強い光が差した。"),
        SourceLanguage::Japanese
    );
    assert_eq!(
        SourceLanguage::detect(" conjugated 한국어 text "),
        SourceLanguage::Korean
    );
    assert_eq!(
        SourceLanguage::detect("他说今天天气很好非常适合出门散步"),
        SourceLanguage::Chinese
    );
    assert_eq!(
        SourceLanguage::detect("Der Wind heulte und der Regen fiel."),
        SourceLanguage::German
    );
    assert_eq!(
        SourceLanguage::detect("The bright light fell across the quiet platform."),
        SourceLanguage::English
    );
    // Empty/ambiguous input stays Auto.
    assert_eq!(SourceLanguage::detect(""), SourceLanguage::Auto);
    assert_eq!(SourceLanguage::detect("12345 … —"), SourceLanguage::Auto);
    let ja: SourceLanguage = serde_json::from_str(r#""japanese""#).unwrap();
    assert_eq!(ja, SourceLanguage::Japanese);
    assert_eq!(
        serde_json::to_value(SourceLanguage::English).unwrap(),
        "english"
    );
}

#[test]
fn german_target_language_label_code_cycle_and_serde() {
    assert_eq!(TargetLanguage::German.label(), "German");
    assert_eq!(TargetLanguage::German.code(), "de");
    assert_eq!(TargetLanguage::Thai.cycled(), TargetLanguage::English);
    assert_eq!(TargetLanguage::English.cycled(), TargetLanguage::German);
    assert_eq!(TargetLanguage::German.cycled(), TargetLanguage::English);
    // Legacy data still parses even though Thai is no longer selectable.
    let th: TargetLanguage = serde_json::from_str(r#""thai""#).unwrap();
    assert_eq!(th, TargetLanguage::Thai);
    assert_eq!(TargetLanguage::default(), TargetLanguage::German);
    let de: TargetLanguage = serde_json::from_str(r#""german""#).unwrap();
    assert_eq!(de, TargetLanguage::German);
    assert_eq!(
        serde_json::to_value(TargetLanguage::German).unwrap(),
        "german"
    );
}

#[test]
fn app_config_defaults_missing_parallel_lookahead_to_enabled() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value.as_object_mut().unwrap().remove("parallel_lookahead");

    let cfg: AppConfig = serde_json::from_value(value).unwrap();
    assert!(cfg.parallel_lookahead);

    let disabled = AppConfig {
        parallel_lookahead: false,
        ..AppConfig::default()
    };
    let loaded: AppConfig =
        serde_json::from_value(serde_json::to_value(disabled).unwrap()).unwrap();
    assert!(!loaded.parallel_lookahead);
}

#[test]
fn app_config_defaults_parallel_pool_fields() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.parallel_workers, 3);
    assert_eq!(cfg.worker_stagger_ms, 400);
    assert_eq!(cfg.review_mode, ReviewMode::GuardFallback);
    assert_eq!(cfg.orchestrator_mode, OrchestratorMode::ChapterPreSync);
    assert_eq!(cfg.parallel_workers_clamped(), 3);

    let over = AppConfig {
        parallel_workers: 99,
        ..AppConfig::default()
    };
    assert_eq!(over.parallel_workers_clamped(), 8);
    let under = AppConfig {
        parallel_workers: 0,
        ..AppConfig::default()
    };
    assert_eq!(under.parallel_workers_clamped(), 1);

    assert_eq!(ReviewMode::GuardFallback.label(), "guard-fallback");
    assert_eq!(ReviewMode::Always.label(), "always");
    assert_eq!(ReviewMode::Selective.label(), "selective");
    assert_eq!(ReviewMode::GuardFallback.cycled(true), ReviewMode::Always);
    assert_eq!(ReviewMode::Always.cycled(true), ReviewMode::Selective);
    assert_eq!(
        ReviewMode::Selective.cycled(true),
        ReviewMode::GuardFallback
    );
    assert_eq!(
        ReviewMode::GuardFallback.cycled(false),
        ReviewMode::Selective
    );
    assert_eq!(OrchestratorMode::ChapterPreSync.label(), "chapter-pre-sync");
    assert_eq!(OrchestratorMode::PerChunk.label(), "per-chunk");
    assert_eq!(
        OrchestratorMode::ChapterPreSync.cycled(true),
        OrchestratorMode::PerChunk
    );
    assert_eq!(ReviewMode::default(), ReviewMode::GuardFallback);
    assert_eq!(
        OrchestratorMode::default(),
        OrchestratorMode::ChapterPreSync
    );
}

#[test]
fn app_config_defaults_and_clamps_parallel_chapters() {
    let cfg = AppConfig::default();
    assert_eq!(
        cfg.parallel_chapters, 2,
        "default window overlaps two chapters"
    );
    assert_eq!(cfg.parallel_chapters_clamped(), 2);

    let over = AppConfig {
        parallel_chapters: 99,
        ..AppConfig::default()
    };
    assert_eq!(over.parallel_chapters_clamped(), 4, "hard cap is 4");
    let under = AppConfig {
        parallel_chapters: 0,
        ..AppConfig::default()
    };
    assert_eq!(
        under.parallel_chapters_clamped(),
        1,
        "floor is the serial driver"
    );

    // Legacy config files without the field migrate to the default.
    let legacy: AppConfig =
        serde_json::from_value(serde_json::json!({ "parallel_workers": 3 })).unwrap();
    assert_eq!(legacy.parallel_chapters, 2);
}

#[test]
fn app_config_round_trips_english_preferred_language() {
    let cfg = AppConfig {
        preferred_language: TargetLanguage::English,
        ..AppConfig::default()
    };
    let value = serde_json::to_value(&cfg).unwrap();
    assert_eq!(value["preferred_language"], "english");
    assert!(value.get("target_language").is_none());

    let loaded: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(loaded.preferred_language, TargetLanguage::English);
}

#[test]
fn app_config_migrates_legacy_target_language_to_preference() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("preferred_language");
    object.insert("target_language".into(), serde_json::json!("english"));

    let cfg: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(cfg.preferred_language, TargetLanguage::English);
}

#[test]
fn legacy_target_field_names_load_and_serialize_as_neutral_names() {
    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "novel",
        "dir": "/tmp/novel",
        "title": "小説",
        "title_th": "นิยาย"
    }))
    .unwrap();
    assert_eq!(project.translated_title, "นิยาย");
    assert_eq!(project.target_language, TargetLanguage::Thai);
    let project_json = serde_json::to_value(&project).unwrap();
    assert_eq!(project_json["translated_title"], "นิยาย");
    assert!(project_json.get("title_th").is_none());

    let character: Character = serde_json::from_value(serde_json::json!({
        "id": "rin",
        "jp_name": "鈴",
        "thai_name": "ริน",
        "also_called": [{"jp": "鈴ちゃん", "thai": "รินจัง"}]
    }))
    .unwrap();
    assert_eq!(character.translated_name, "ริน");
    assert_eq!(character.also_called[0].translated_name, "รินจัง");
    let character_json = serde_json::to_value(&character).unwrap();
    assert_eq!(character_json["translated_name"], "ริน");
    assert_eq!(character_json["also_called"][0]["translated_name"], "รินจัง");
    assert!(character_json.get("thai_name").is_none());
    assert!(character_json["also_called"][0].get("thai").is_none());

    let term: GlossaryTerm = serde_json::from_value(serde_json::json!({
        "jp_term": "魔法",
        "thai_term": "เวทมนตร์",
        "forbidden_thai": ["มายากล"]
    }))
    .unwrap();
    assert_eq!(term.translated_term, "เวทมนตร์");
    assert_eq!(term.forbidden_translations, ["มายากล"]);
    let term_json = serde_json::to_value(&term).unwrap();
    assert_eq!(term_json["translated_term"], "เวทมนตร์");
    assert_eq!(term_json["forbidden_translations"][0], "มายากล");
    assert!(term_json.get("thai_term").is_none());
    assert!(term_json.get("forbidden_thai").is_none());

    let volume: VolumeData = serde_json::from_value(serde_json::json!({
        "synopsis_th": "เรื่องย่อ",
        "style_examples": [{"jp": "彼は笑った。", "th": "เขาหัวเราะ"}]
    }))
    .unwrap();
    assert_eq!(volume.translated_synopsis, "เรื่องย่อ");
    assert_eq!(volume.style_examples[0].translated_text, "เขาหัวเราะ");
    let volume_json = serde_json::to_value(&volume).unwrap();
    assert_eq!(volume_json["translated_synopsis"], "เรื่องย่อ");
    assert_eq!(
        volume_json["style_examples"][0]["translated_text"],
        "เขาหัวเราะ"
    );
    assert!(volume_json.get("synopsis_th").is_none());
    assert!(volume_json["style_examples"][0].get("th").is_none());
}

#[test]
fn legacy_translator_discovery_fields_remain_readable() {
    let out: TranslatorOut = serde_json::from_value(serde_json::json!({
        "thought_process": {"scene_analysis": "", "glossary_check": ""},
        "translated_text": "ข้อความ",
        "new_characters": [{
            "jp_name": "鈴",
            "thai_name": "ริน",
            "gender": "female",
            "notes": ""
        }],
        "new_terms": [{
            "jp_term": "魔法",
            "thai_term": "เวทมนตร์",
            "category": "concept",
            "gloss": "",
            "forbidden_thai": ["มายากล"]
        }]
    }))
    .unwrap();

    assert_eq!(out.new_characters[0].translated_name, "ริน");
    assert_eq!(out.new_terms[0].translated_term, "เวทมนตร์");
    assert_eq!(out.new_terms[0].forbidden_translations, ["มายากล"]);
    let value = serde_json::to_value(out).unwrap();
    assert!(value["new_characters"][0].get("thai_name").is_none());
    assert!(value["new_terms"][0].get("thai_term").is_none());
    assert_eq!(value["new_characters"][0]["translated_name"], "ริน");
    assert_eq!(value["new_terms"][0]["translated_term"], "เวทมนตร์");
}

#[test]
fn effort_cycles_through_all_levels_and_back_to_off() {
    let mut e = None;
    let order = [
        Some(Effort::Minimal),
        Some(Effort::Low),
        Some(Effort::Medium),
        Some(Effort::High),
        Some(Effort::Xhigh),
        None,
    ];
    for want in order {
        e = Effort::cycled(e);
        assert_eq!(e, want);
    }
}

#[test]
fn reviewer_feedback_text_drops_empty_items() {
    let review = ReviewerOut {
        status: ReviewVerdict::Reject,
        feedback: vec![
            "  fix honorific  ".to_string(),
            String::new(),
            "   ".to_string(),
            "fix pronoun".to_string(),
        ],
    };

    assert_eq!(review.feedback_text(), "fix honorific; fix pronoun");
}

#[test]
fn modelset_loads_without_repair_slot_and_falls_back() {
    let legacy = serde_json::json!({
        "orchestrator": {"provider": "open-router", "model": "a"},
        "translator": {"provider": "open-router", "model": "b"},
        "reviewer": {"provider": "open-router", "model": "c"},
        "refine": {"provider": "open-router", "model": "d"}
    });
    let set: ModelSet = serde_json::from_value(legacy).expect("legacy loads");
    assert!(set.repair.is_none());
    assert_eq!(set.repair_model().model, "c");
}

#[test]
fn repair_model_prefers_repair_then_reviewer() {
    let mut set = ModelSet::default();
    assert_eq!(set.repair_model().model, set.reviewer.model);
    set.repair = Some(AgentModel::openrouter("custom/repair"));
    assert_eq!(set.repair_model().model, "custom/repair");
}

#[test]
fn modelset_loads_without_curator_slot_and_falls_back() {
    let legacy = serde_json::json!({
        "orchestrator": {"provider": "open-router", "model": "a"},
        "translator": {"provider": "open-router", "model": "b"},
        "reviewer": {"provider": "open-router", "model": "c"},
        "refine": {"provider": "open-router", "model": "d"}
    });
    let set: ModelSet = match serde_json::from_value(legacy) {
        Ok(s) => s,
        Err(e) => {
            panic!("legacy loads: {e}");
        }
    };
    assert!(set.curator.is_none());
    assert_eq!(set.curator_or_orchestrator().model, "a");
}

#[test]
fn curator_model_prefers_curator_then_orchestrator() {
    let mut set = ModelSet::default();
    assert_eq!(set.curator_or_orchestrator().model, set.orchestrator.model);
    set.curator = Some(AgentModel::openrouter("custom/curator"));
    assert_eq!(set.curator_or_orchestrator().model, "custom/curator");
    set.curator = None;
    set.orchestrator.set_model("custom/orch");
    assert_eq!(set.curator_or_orchestrator().model, "custom/orch");
}

#[test]
fn curator_slot_remembers_active_model_per_provider() {
    let mut set = ModelSet {
        curator: Some(AgentModel::openrouter("custom/curator")),
        ..ModelSet::default()
    };
    set.remember_active_models();
    let remembered = match set
        .curator
        .as_ref()
        .and_then(|c| c.provider_models.get(&Provider::OpenRouter))
    {
        Some(m) => m.clone(),
        None => {
            panic!("curator remembers its model");
        }
    };
    assert_eq!(remembered, "custom/curator");
}

#[test]
fn app_config_timeout_defaults_and_clamps() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.request_timeout_secs, 120);
    assert_eq!(cfg.timeout(), std::time::Duration::from_secs(120));
    let zero = AppConfig {
        request_timeout_secs: 0,
        ..AppConfig::default()
    };
    assert_eq!(zero.timeout(), std::time::Duration::from_secs(1));
}

#[test]
fn app_config_chunk_defaults() {
    assert_eq!(default_chunk_target_tokens(), 2500);
    assert_eq!(default_chunk_hard_cap_tokens(), 3400);
    assert_eq!(default_first_token_timeout_secs(), 35);
    let cfg = AppConfig::default();
    assert_eq!(cfg.chunk_target_tokens, 2500);
    assert_eq!(cfg.chunk_hard_cap_tokens, 3400);
    assert_eq!(cfg.first_token_timeout_secs, 35);
}
