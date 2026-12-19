//! Create the project tree + metadata templates. On import we materialize the
//! canonical layout and write all five metadata files, each with a `honya:data`
//! block so the agents can read/mutate them through the workspace API.

use std::path::Path;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::model::{
    DomainProfile, GlossaryTerm, ModelSet, ProjectStatus, SourceLanguage, TargetLanguage,
    artifact_labels_for, export_labels_for, profile_for,
};
use crate::workspace::Workspace;
use crate::workspace::io::data_block;
use crate::workspace::{characters, glossary, volume};

/// PROJECT.md machine payload (kept minimal; expanded by the app over time).
fn legacy_thai_language() -> TargetLanguage {
    TargetLanguage::Thai
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProjectMeta {
    title: String,
    /// Target-language title, empty until set.
    #[serde(default, alias = "title_th")]
    translated_title: String,
    created: String,
    models: ModelSet,
    /// One-line synopsis (free text, human-editable above the block too).
    #[serde(default)]
    synopsis: String,
    /// Legacy projects predate the field and were always Thai; new projects
    /// are stamped with their language at creation.
    #[serde(default = "legacy_thai_language")]
    target_language: TargetLanguage,
    /// Legacy projects predate detection and were always Japanese imports.
    #[serde(default)]
    source_language: SourceLanguage,
    /// Domain profile (P2): serialises as the `domain` string
    /// (`"literary"`/`"generic"`); the `literary_profile` alias keeps
    /// the legacy bool form parseable, and a missing field reads as
    /// literary (the pre-field legacy default). Old binaries ignore
    /// the unknown `domain` field and default `literary_profile` to
    /// `true`, so they read new projects as literary without crashing.
    #[serde(default, alias = "literary_profile")]
    domain: DomainProfile,
}

/// Manual `Default` (U13): a missing/unparseable PROJECT.md must read as
/// literary (`true`), matching the serde field default — the derived
/// `bool` default (`false`) would silently flip legacy/bare projects to
/// generic. Every other field keeps its derived default.
impl Default for ProjectMeta {
    fn default() -> Self {
        Self {
            title: String::new(),
            translated_title: String::new(),
            created: String::new(),
            models: ModelSet::default(),
            synopsis: String::new(),
            target_language: TargetLanguage::default(),
            source_language: SourceLanguage::default(),
            domain: DomainProfile::Literary,
        }
    }
}

/// STYLE.md machine payload — toggles the style-guide rendering reads.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StyleMeta {
    created: String,
    /// Translation progress (`draft` / `in_progress` / `done`); surfaced as the
    /// STYLE.md status line and the Context panel. Kept in sync by [`sync_status`].
    status: String,
}

/// Legacy Markdown status bullets whose value [`sync_status`] rewrites.
/// New files write the target language's localized prefix (W3); these two
/// legacy prefixes stay recognized so existing files are rewritten in the
/// target language instead of being left in TH/EN.
const STATUS_LINE_PREFIX: &str = "- **สถานะ / Status:**";
const STATUS_LINE_PREFIX_EN: &str = "- **Status:**";

const TITLE_TH_LINE_PREFIX: &str = "- **ชื่อไทย / Thai title:**";
const TITLE_TARGET_LINE_PREFIX: &str = "- **Translated title:**";

/// The localized status bullet for `target_language` (W3).
fn status_line_prefix(target_language: TargetLanguage) -> String {
    format!(
        "- **{}:**",
        artifact_labels_for(target_language.code()).status_label
    )
}

/// Every status-bullet prefix ever written: the localized one plus the two
/// legacy prefixes, so `rewrite_status_line` finds the bullet in files
/// scaffolded before W3.
fn known_status_prefixes(target_language: TargetLanguage) -> Vec<String> {
    vec![
        status_line_prefix(target_language),
        STATUS_LINE_PREFIX.to_string(),
        STATUS_LINE_PREFIX_EN.to_string(),
    ]
}

/// The localized "translated title" bullet for `target_language` (W3);
/// the Thai label reproduces the legacy `ชื่อไทย / Thai title` prefix.
fn translated_title_line_prefix(target_language: TargetLanguage) -> String {
    format!(
        "- **{}:**",
        artifact_labels_for(target_language.code()).translated_title_label
    )
}

/// Rewrite PROJECT.md title fields while preserving unrelated body/data.
pub fn set_title(ws: &Workspace, title: &str, translated_title: &str) -> std::io::Result<()> {
    let path = ws.project_md();
    let title = title.trim();
    let translated_title = translated_title.trim();

    let (body, mut meta) = data_block::read_parts::<ProjectMeta>(&path);
    meta.title = title.to_string();
    meta.translated_title = translated_title.to_string();
    let title_prefix = translated_title_line_prefix(meta.target_language);
    let known_title_prefixes = [
        title_prefix.clone(),
        TITLE_TH_LINE_PREFIX.to_string(),
        TITLE_TARGET_LINE_PREFIX.to_string(),
    ];

    let mut heading_rewritten = false;
    let mut lines: Vec<String> = Vec::new();
    for line in body.lines() {
        if !heading_rewritten && line.trim_start().starts_with("# ") {
            heading_rewritten = true;
            lines.push(format!("# {title}"));
            if !translated_title.is_empty() {
                lines.push(format!("{title_prefix} {translated_title}"));
            }
            continue;
        }
        if known_title_prefixes
            .iter()
            .any(|p| line.trim_start().starts_with(p.as_str()))
        {
            continue;
        }
        lines.push(line.to_string());
    }
    if !heading_rewritten {
        // Preserve hand-edited files with no heading.
        let mut head = vec![format!("# {title}")];
        if !translated_title.is_empty() {
            head.push(format!("{title_prefix} {translated_title}"));
        }
        head.extend(lines);
        lines = head;
    }

    data_block::write_with_data(&path, &lines.join("\n"), &meta)
}

pub fn read_translated_title(project_dir: &Path) -> String {
    let meta: ProjectMeta = data_block::read_data_block(&project_dir.join("PROJECT.md"));
    meta.translated_title
}

pub fn read_target_language(project_dir: &Path) -> TargetLanguage {
    let meta: ProjectMeta = data_block::read_data_block(&project_dir.join("PROJECT.md"));
    meta.target_language
}

/// Target language for domain artifact writers (W3): the stored language
/// when PROJECT.md exists, else Thai — the pre-W3 hardcoded body language
/// for bare/legacy workspaces that were never scaffolded.
pub fn read_target_language_or_thai(project_dir: &Path) -> TargetLanguage {
    if project_dir.join("PROJECT.md").exists() {
        read_target_language(project_dir)
    } else {
        TargetLanguage::Thai
    }
}

/// A missing/legacy PROJECT.md predates source detection and is Japanese.
pub fn read_source_language(project_dir: &Path) -> SourceLanguage {
    let meta: ProjectMeta = data_block::read_data_block(&project_dir.join("PROJECT.md"));
    meta.source_language
}

/// Persist an auto-detected source language into PROJECT.md's data block,
/// preserving the body and every other field.
pub fn set_source_language(project_dir: &Path, source: SourceLanguage) -> std::io::Result<()> {
    let path = project_dir.join("PROJECT.md");
    if !path.exists() {
        return Ok(());
    }
    let (body, mut meta) = data_block::read_parts::<ProjectMeta>(&path);
    if meta.source_language == source {
        return Ok(());
    }
    meta.source_language = source;
    data_block::write_with_data(&path, &body, &meta)
}

/// Domain profile (P2): a missing/legacy PROJECT.md predates the field
/// and is literary.
pub fn read_domain_profile(project_dir: &Path) -> DomainProfile {
    let meta: ProjectMeta = data_block::read_data_block(&project_dir.join("PROJECT.md"));
    meta.domain
}

/// Persist the domain profile into PROJECT.md's data block, preserving
/// the body and every other field (mirrors [`set_source_language`]).
pub fn set_domain_profile(project_dir: &Path, domain: DomainProfile) -> std::io::Result<()> {
    let path = project_dir.join("PROJECT.md");
    if !path.exists() {
        return Ok(());
    }
    let (body, mut meta) = data_block::read_parts::<ProjectMeta>(&path);
    if meta.domain == domain {
        return Ok(());
    }
    meta.domain = domain;
    data_block::write_with_data(&path, &body, &meta)
}

/// Replace the status bullet (any known prefix, localized or legacy) with
/// the target language's prefix + `label`, preserving every other line
/// (appended style notes, the synopsis, etc.). Returns the body unchanged
/// when no such line is present.
fn rewrite_status_line(body: &str, new_prefix: &str, known: &[String], label: &str) -> String {
    let mut replaced = false;
    let lines: Vec<String> = body
        .lines()
        .map(|line| {
            let is_status = known
                .iter()
                .any(|p| line.trim_start().starts_with(p.as_str()));
            if !replaced && is_status {
                replaced = true;
                format!("{new_prefix} {label}")
            } else {
                line.to_string()
            }
        })
        .collect();
    lines.join("\n")
}

/// Persist the project's live translation `status` into STYLE.md (body line + data
/// block) and PROJECT.md (body line), surgically — appended style notes, the
/// synopsis, and the rest of each data block are preserved. A no-op for files that
/// don't exist yet, and skips the write when nothing would change.
pub fn sync_status(ws: &Workspace, status: ProjectStatus) -> std::io::Result<()> {
    let project_path = ws.project_md();
    let (project_body, project_meta) = data_block::read_parts::<ProjectMeta>(&project_path);
    let labels = artifact_labels_for(project_meta.target_language.code());
    let label = match status {
        ProjectStatus::Draft => labels.status_draft,
        ProjectStatus::InProgress => labels.status_in_progress,
        ProjectStatus::Done => labels.status_done,
    };
    let new_prefix = status_line_prefix(project_meta.target_language);
    let known = known_status_prefixes(project_meta.target_language);
    // STYLE.md: update both the human-readable line and the machine status field.
    let style_path = ws.style_md();
    if style_path.exists() {
        let (body, mut meta) = data_block::read_parts::<StyleMeta>(&style_path);
        let new_body = rewrite_status_line(&body, &new_prefix, &known, label);
        if meta.status != status.slug() || new_body != body {
            meta.status = status.slug().to_string();
            data_block::write_with_data(&style_path, &new_body, &meta)?;
        }
    }

    // PROJECT.md: only the body line — its data block (title/synopsis/models) is
    // written back verbatim from the single read above so the synopsis is never clobbered.
    if project_path.exists() {
        let new_body = rewrite_status_line(&project_body, &new_prefix, &known, label);
        if new_body != project_body {
            data_block::write_with_data(&project_path, &new_body, &project_meta)?;
        }
    }

    Ok(())
}

/// Create the project tree and write all root metadata + the first volume.
/// Dir creation is idempotent; root metadata is written only when absent.
///
/// Legacy Thai entry point (bundled sample project + tests): the target
/// language is Thai by contract, so the starter artifacts are Thai via
/// the profile labels. Language-selecting callers use
/// [`create_project_for_language`] instead.
pub fn create_project(
    root: &Path,
    title: &str,
    models: &ModelSet,
    vol_number: u32,
) -> std::io::Result<()> {
    create_project_for_language(root, title, models, vol_number, TargetLanguage::Thai)
}

pub fn create_project_for_language(
    root: &Path,
    title: &str,
    models: &ModelSet,
    vol_number: u32,
    target_language: TargetLanguage,
) -> std::io::Result<()> {
    create_project_for_language_domain(
        root,
        title,
        models,
        vol_number,
        target_language,
        DomainProfile::Literary,
    )
}

/// Domain-aware variant (P2): generic projects (`DomainProfile::Generic`)
/// get no CHARACTERS.md roster file (never created, never
/// required — readers already load a missing roster as empty); an
/// existing PROJECT.md keeps its stored profile. GLOSSARY.md (generic
/// terminology) is written in both modes.
pub fn create_project_for_language_domain(
    root: &Path,
    title: &str,
    models: &ModelSet,
    vol_number: u32,
    target_language: TargetLanguage,
    domain: DomainProfile,
) -> std::io::Result<()> {
    let ws = Workspace::new(root.to_path_buf(), vol_number);

    std::fs::create_dir_all(root)?;
    std::fs::create_dir_all(ws.images_dir())?;
    std::fs::create_dir_all(ws.vol_dir.join("raw"))?;
    std::fs::create_dir_all(ws.vol_dir.join("translated"))?;

    let date = Local::now().format("%Y-%m-%d").to_string();

    // Each root metadata file is written only when absent, so re-importing a
    // volume never clobbers a built-up CHARACTERS / GLOSSARY / PROJECT / STYLE.
    let project_language = if ws.project_md().exists() {
        read_target_language(root)
    } else {
        target_language
    };
    let domain = if ws.project_md().exists() {
        read_domain_profile(root)
    } else {
        domain
    };
    if !ws.project_md().exists() {
        let project_meta = ProjectMeta {
            title: title.to_string(),
            translated_title: String::new(),
            created: date.clone(),
            models: models.clone(),
            synopsis: String::new(),
            target_language: project_language,
            source_language: SourceLanguage::default(),
            domain,
        };
        data_block::write_with_data(
            &ws.project_md(),
            &render_project_body_for_language(title, &date, models, project_language),
            &project_meta,
        )?;
    }

    if domain.is_literary() && !ws.characters_md().exists() {
        data_block::write_with_data(
            &ws.characters_md(),
            &characters::render_table_for_language(&[], project_language),
            &EmptyCharacters::default(),
        )?;
    }

    if !ws.glossary_md().exists() {
        // The glossary always starts empty and grows per book through the
        // prepass/Orchestrator loop. CHARACTERS.md always starts empty too.
        let seed: Vec<GlossaryTerm> = Vec::new();
        let stored: Vec<serde_json::Value> = seed
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect();
        data_block::write_with_data(
            &ws.glossary_md(),
            &glossary::render_table_for_language(&seed, project_language),
            &EmptyTerms { terms: stored },
        )?;
    }

    if !ws.style_md().exists() {
        let style_meta = StyleMeta {
            created: date.clone(),
            status: "draft".to_string(),
        };
        data_block::write_with_data(
            &ws.style_md(),
            &render_style_body_for_language(&date, project_language),
            &style_meta,
        )?;
    }

    write_volume_md(&ws, None, project_language)?;

    Ok(())
}

fn render_project_body_for_language(
    title: &str,
    date: &str,
    models: &ModelSet,
    target_language: TargetLanguage,
) -> String {
    let labels = artifact_labels_for(target_language.code());
    let language = profile_for(target_language.code()).label_native.clone();
    format!(
        "# {title}\n\
         \n\
         - **{created}:** {date}\n\
         - **{status}:** {importing}\n\
         - **{target_label}:** {language}\n\
         \n\
         ## {synopsis}\n\
         \n\
         _{synopsis_empty}_\n\
         \n\
         ## {models}\n\
         \n\
         | {role} | Model |\n\
         |--------------|-------|\n\
         | Orchestrator | `{orch}` |\n\
         | Translator   | `{trans}` |\n\
         | Reviewer     | `{rev}` |\n\
         \n\
         ## {reference_files}\n\
         \n\
         - `CHARACTERS.md` — {ref_characters}\n\
         - `GLOSSARY.md` — {ref_glossary}\n\
         - `STYLE.md` — {ref_style}\n",
        created = labels.created_label,
        status = labels.status_label,
        importing = labels.status_importing,
        target_label = labels.target_language_label,
        synopsis = labels.synopsis_label,
        synopsis_empty = labels.synopsis_empty,
        models = labels.models_label,
        role = labels.role_label,
        reference_files = labels.reference_files_label,
        ref_characters = labels.ref_characters,
        ref_glossary = labels.ref_glossary,
        ref_style = labels.ref_style,
        orch = models.orchestrator.model,
        trans = models.translator.model,
        rev = models.reviewer.model,
    )
}

fn render_style_body_for_language(date: &str, target_language: TargetLanguage) -> String {
    let labels = artifact_labels_for(target_language.code());
    let language = profile_for(target_language.code()).label_native.clone();
    format!(
        "# {style_title}\n\
         \n\
         - **{created}:** {date}\n\
         - **{status}:** {draft}\n\
         - **{target_label}:** {language}\n\
         \n\
         ## {tone}\n\
         \n\
         _{tone_hint}_\n\
         \n\
         ## {principles}\n\
         \n\
         1. {p1}\n\
         2. {p2}\n\
         3. {p3}\n\
         \n\
         ## {series}\n\
         \n\
         _{series_hint}_\n",
        style_title = labels.style_title,
        created = labels.created_label,
        status = labels.status_label,
        draft = labels.status_draft,
        target_label = labels.target_language_label,
        tone = labels.tone_heading,
        tone_hint = labels.tone_hint,
        principles = labels.principles_heading,
        p1 = labels.principle_1,
        p2 = labels.principle_2,
        p3 = labels.principle_3,
        series = labels.series_heading,
        series_hint = labels.series_hint,
    )
}

fn write_volume_md(
    ws: &Workspace,
    label: Option<&str>,
    target_language: TargetLanguage,
) -> std::io::Result<()> {
    // Load existing data so re-running never destroys content.
    let mut data = volume::load(ws);

    // Seed the recap only for a brand-new volume with a known label.
    if data.running_recap.trim().is_empty()
        && let Some(lbl) = label.filter(|l| !l.trim().is_empty())
    {
        data.running_recap = format!(
            "{}: {}",
            export_labels_for(target_language.code()).volume,
            lbl.trim()
        );
    }

    let body = volume::render_body_for_language(&data, target_language);
    data_block::write_with_data(&ws.volume_md(), &body, &data)
}

// Empty-payload wrappers matching the characters.rs / glossary.rs block shapes.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct EmptyCharacters {
    characters: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct EmptyTerms {
    terms: Vec<serde_json::Value>,
}

#[cfg(test)]
mod status_tests {
    use super::*;
    use crate::workspace::style;

    #[test]
    fn style_templates_stay_within_line_cap() {
        for target in TargetLanguage::ALL {
            let body = render_style_body_for_language("2026-01-01", target);
            assert!(
                body.lines().count() <= 45,
                "{}: {} lines",
                target.label(),
                body.lines().count()
            );
        }
        // Generic fallback (es): the English template, same cap.
        let es = TargetLanguage::new(crate::model::LanguageCode::new("es").unwrap());
        let body = render_style_body_for_language("2026-01-01", es);
        assert!(
            body.lines().count() <= 45,
            "es: {} lines",
            body.lines().count()
        );
    }

    #[test]
    fn source_language_round_trips_through_project_meta() {
        use crate::model::SourceLanguage;
        let root = temp_root("srclang");
        let _ = std::fs::remove_dir_all(&root);
        // Fresh projects default to Auto (legacy data reads back as Japanese).
        create_project(&root, "Test", &ModelSet::default(), 1).unwrap();
        assert_eq!(read_source_language(&root), SourceLanguage::Auto);

        // The importer stamps what it detected; a rescan keeps it.
        set_source_language(&root, SourceLanguage::English).unwrap();
        assert_eq!(read_source_language(&root), SourceLanguage::English);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// P2: generic projects get no CHARACTERS.md roster (GLOSSARY stays),
    /// the profile round-trips, and a legacy PROJECT.md without the field
    /// reads back as literary.
    #[test]
    fn generic_project_skips_roster_and_legacy_defaults_literary() {
        let root = temp_root("genericdoc");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            read_domain_profile(&temp_root("no-such-project")),
            DomainProfile::Literary,
            "missing PROJECT.md defaults to literary"
        );
        create_project_for_language_domain(
            &root,
            "Doc",
            &ModelSet::default(),
            1,
            TargetLanguage::German,
            DomainProfile::Generic,
        )
        .unwrap();
        assert!(
            !root.join("CHARACTERS.md").exists(),
            "generic scaffold must not create a roster"
        );
        assert!(
            root.join("GLOSSARY.md").exists(),
            "generic terminology file stays"
        );
        assert_eq!(read_domain_profile(&root), DomainProfile::Generic);
        set_domain_profile(&root, DomainProfile::Literary).unwrap();
        assert_eq!(read_domain_profile(&root), DomainProfile::Literary);

        // Legacy: drop the field from the data block — reads as literary.
        let path = root.join("PROJECT.md");
        let (body, mut meta) = data_block::read_parts::<serde_json::Value>(&path);
        meta.as_object_mut().expect("meta object").remove("domain");
        data_block::write_with_data(&path, &body, &meta).unwrap();
        assert_eq!(
            read_domain_profile(&root),
            DomainProfile::Literary,
            "missing field defaults to literary"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    fn default_meta_value() -> serde_json::Value {
        serde_json::to_value(ProjectMeta::default()).expect("default meta serialises")
    }

    #[test]
    fn project_meta_legacy_bool_true_reads_literary() {
        let mut value = default_meta_value();
        let obj = value.as_object_mut().expect("meta object");
        obj.remove("domain");
        obj.insert("literary_profile".into(), serde_json::Value::Bool(true));
        assert_eq!(
            serde_json::from_value::<ProjectMeta>(value)
                .expect("legacy bool true parses")
                .domain,
            DomainProfile::Literary
        );
    }

    #[test]
    fn project_meta_legacy_bool_false_reads_generic() {
        let mut value = default_meta_value();
        let obj = value.as_object_mut().expect("meta object");
        obj.remove("domain");
        obj.insert("literary_profile".into(), serde_json::Value::Bool(false));
        assert_eq!(
            serde_json::from_value::<ProjectMeta>(value)
                .expect("legacy bool false parses")
                .domain,
            DomainProfile::Generic
        );
    }

    #[test]
    fn project_meta_missing_field_reads_literary() {
        let mut value = default_meta_value();
        value.as_object_mut().expect("meta object").remove("domain");
        assert_eq!(
            serde_json::from_value::<ProjectMeta>(value)
                .expect("missing domain parses")
                .domain,
            DomainProfile::Literary
        );
    }

    #[test]
    fn domain_string_round_trips_literary_and_generic() {
        for (domain, text) in [
            (DomainProfile::Literary, "literary"),
            (DomainProfile::Generic, "generic"),
        ] {
            let meta = ProjectMeta {
                domain,
                ..Default::default()
            };
            let value = serde_json::to_value(&meta).expect("meta serialises");
            let obj = value.as_object().expect("meta object");
            assert_eq!(
                obj.get("domain"),
                Some(&serde_json::Value::String(text.into())),
                "serialises as the domain string"
            );
            assert!(
                !obj.contains_key("literary_profile"),
                "only the string field serialises: {obj:?}"
            );
            assert_eq!(
                serde_json::from_value::<ProjectMeta>(value)
                    .expect("meta parses back")
                    .domain,
                domain
            );
        }
    }

    /// P2: every pipeline gate (volume bible, prepass, coherence/style/
    /// curator, structured seeding, `current_pov`) keys on
    /// `domain_profile().is_literary()` — exactly the legacy bool. The
    /// persisted shapes (legacy bool, domain string, missing) must map
    /// to the same gate outcomes the bool produced.
    #[test]
    fn gates_match_legacy_bool_parametrized() {
        let root = temp_root("gatesparam");
        let _ = std::fs::remove_dir_all(&root);
        create_project(&root, "Doc", &ModelSet::default(), 1).unwrap();
        let path = root.join("PROJECT.md");
        let (body, base) = data_block::read_parts::<serde_json::Value>(&path);
        let cases: Vec<(Option<(&str, serde_json::Value)>, bool)> = vec![
            (
                Some(("literary_profile", serde_json::Value::Bool(true))),
                true,
            ),
            (
                Some(("literary_profile", serde_json::Value::Bool(false))),
                false,
            ),
            (
                Some(("domain", serde_json::Value::String("literary".into()))),
                true,
            ),
            (
                Some(("domain", serde_json::Value::String("generic".into()))),
                false,
            ),
            (None, true),
        ];
        for (field, expected_literary) in cases {
            let mut value = base.clone();
            let obj = value.as_object_mut().expect("meta object");
            obj.remove("domain");
            obj.remove("literary_profile");
            if let Some((key, val)) = &field {
                obj.insert((*key).into(), val.clone());
            }
            data_block::write_with_data(&path, &body, &value).unwrap();
            assert_eq!(
                read_domain_profile(&root).is_literary(),
                expected_literary,
                "gate input for persisted shape {field:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_detection_persists_concrete_source_language() {
        use crate::model::{LanguageCode, SourceLanguage};
        let root = temp_root("importlang");
        let _ = std::fs::remove_dir_all(&root);
        create_project(&root, "Test", &ModelSet::default(), 1).unwrap();
        // The import flows stamp `detect(sample)` via set_source_language:
        // a detected script persists as its concrete code, not as Auto.
        let th_sample = "นี่คือเรื่องราวของเด็กชายคนหนึ่ง";
        set_source_language(&root, SourceLanguage::detect(th_sample)).unwrap();
        assert_eq!(
            read_source_language(&root),
            SourceLanguage::Known(LanguageCode::TH)
        );
        // Legacy concrete Japanese data stays exactly as stored (OQ1 c).
        set_source_language(&root, SourceLanguage::Japanese).unwrap();
        assert_eq!(read_source_language(&root), SourceLanguage::Japanese);
        // Undecidable text honestly persists as Auto (never a guessed ja).
        set_source_language(
            &root,
            SourceLanguage::detect("Bonjour le monde ceci est un texte"),
        )
        .unwrap();
        assert_eq!(read_source_language(&root), SourceLanguage::Auto);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn temp_root(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("shoya_status_{}_{}", tag, std::process::id()))
    }

    #[test]
    fn sync_status_updates_style_and_project_surgically() {
        let root = temp_root("sync");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project(&root, "Test", &ModelSet::default(), 1).unwrap();

        // A style note the Orchestrator might append must survive a status sync.
        style::append_note(&ws, "ห้ามแปลชื่อสกิล").unwrap();

        sync_status(&ws, ProjectStatus::Done).unwrap();

        let style = std::fs::read_to_string(ws.style_md()).unwrap();
        assert!(style.contains("สถานะ / Status:** เสร็จสมบูรณ์ (done)"));
        // Machine field flipped too, and the appended note is preserved.
        let meta: StyleMeta = data_block::read_data_block(&ws.style_md());
        assert_eq!(meta.status, "done");
        assert!(style.contains("ห้ามแปลชื่อสกิล"));

        // PROJECT.md's "importing" line advances; its data block is untouched.
        let project = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(project.contains("สถานะ / Status:** เสร็จสมบูรณ์ (done)"));
        assert!(!project.contains("กำลังนำเข้า (importing)"));
        let pmeta: ProjectMeta = data_block::read_data_block(&ws.project_md());
        assert_eq!(pmeta.title, "Test");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn set_title_rewrites_heading_and_thai_bullet() {
        let root = temp_root("title");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project(&root, "陰の実力者", &ModelSet::default(), 1).unwrap();

        set_title(&ws, "陰の実力者になりたくて", "อยากเป็นผู้อยู่เบื้องหลังตัวจริง").unwrap();

        let text = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(text.contains("# 陰の実力者になりたくて"));
        assert!(text.contains("ชื่อไทย / Thai title:** อยากเป็นผู้อยู่เบื้องหลังตัวจริง"));
        assert!(text.contains("สถานะ / Status:**"));
        let meta: ProjectMeta = data_block::read_data_block(&ws.project_md());
        assert_eq!(meta.title, "陰の実力者になりたくて");
        assert_eq!(meta.translated_title, "อยากเป็นผู้อยู่เบื้องหลังตัวจริง");
        assert_eq!(read_translated_title(&root), "อยากเป็นผู้อยู่เบื้องหลังตัวจริง");

        set_title(&ws, "新タイトル", "").unwrap();
        let text = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(text.contains("# 新タイトル"));
        assert!(!text.contains("ชื่อไทย / Thai title:"));
        assert_eq!(read_translated_title(&root), "");
    }

    #[test]
    fn project_meta_accepts_legacy_title_key_and_writes_neutral_key() {
        let mut value = serde_json::to_value(ProjectMeta::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("translated_title");
        object.insert("title_th".into(), serde_json::json!("ชื่อเก่า"));

        let meta: ProjectMeta = serde_json::from_value(value).unwrap();
        assert_eq!(meta.translated_title, "ชื่อเก่า");
        let rewritten = serde_json::to_value(meta).unwrap();
        assert_eq!(rewritten["translated_title"], "ชื่อเก่า");
        assert!(rewritten.get("title_th").is_none());
    }

    #[test]
    fn sync_status_noop_when_unchanged() {
        let root = temp_root("noop");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project(&root, "Test", &ModelSet::default(), 1).unwrap();

        // Fresh project is already "draft"; re-syncing draft must not rewrite the file.
        sync_status(&ws, ProjectStatus::Draft).unwrap();
        let before = std::fs::read_to_string(ws.style_md()).unwrap();
        sync_status(&ws, ProjectStatus::Draft).unwrap();
        let after = std::fs::read_to_string(ws.style_md()).unwrap();
        assert_eq!(before, after);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn english_project_gets_english_style_title_and_status() {
        let root = temp_root("english");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project_for_language(
            &root,
            "夜の影",
            &ModelSet::default(),
            1,
            TargetLanguage::English,
        )
        .unwrap();

        let style = std::fs::read_to_string(ws.style_md()).unwrap();
        assert!(style.contains("publication-ready English"));
        assert!(style.contains("without literal Japanese syntax"));
        assert!(!style.contains("เรียบเรียงให้เป็นภาษาไทย"));

        set_title(&ws, "夜の影", "Shadow of the Night").unwrap();
        sync_status(&ws, ProjectStatus::InProgress).unwrap();
        let project = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(project.contains("Translated title:** Shadow of the Night"));
        assert!(project.contains("Status:** in progress"));
        let meta: ProjectMeta = data_block::read_data_block(&ws.project_md());
        assert_eq!(meta.target_language, TargetLanguage::English);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn adding_a_volume_keeps_the_existing_projects_language() {
        let root = temp_root("existing_language");
        let _ = std::fs::remove_dir_all(&root);
        create_project_for_language(
            &root,
            "夜の影",
            &ModelSet::default(),
            1,
            TargetLanguage::English,
        )
        .unwrap();

        create_project_for_language(
            &root,
            "夜の影",
            &ModelSet::default(),
            2,
            TargetLanguage::Thai,
        )
        .unwrap();

        assert_eq!(read_target_language(&root), TargetLanguage::English);
        let style = std::fs::read_to_string(root.join("STYLE.md")).unwrap();
        assert!(style.contains("publication-ready English"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn german_project_gets_neutral_german_style_and_empty_glossary() {
        let root = temp_root("german");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project_for_language(
            &root,
            "テストの港町",
            &ModelSet::default(),
            1,
            TargetLanguage::German,
        )
        .unwrap();

        let style = std::fs::read_to_string(ws.style_md()).unwrap();
        assert!(style.contains("Übersetzungs-Stilguide"));
        assert!(style.contains("an das Buch anpassen"));
        assert!(style.contains("Sie/Du"));
        assert!(style.contains("GLOSSARY-Einträge"));
        // W3: the status line is localized (was the English "draft" so the
        // pre-W3 sync could find it; sync now knows every prefix).
        assert!(style.contains("- **Status:** Entwurf"));
        assert!(!style.contains("เรียบเรียงให้เป็นภาษาไทย"));
        for banned in [
            "Seher-Pfad",
            "Nachtfalken",
            "Grauer Nebel",
            "Lord of the Mysteries",
            "viktorianisch",
            "Steampunk",
        ] {
            assert!(!style.contains(banned), "neutral style leaks {banned}");
        }

        sync_status(&ws, ProjectStatus::InProgress).unwrap();
        let project = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(project.contains("Status:** in Bearbeitung"));

        let glossary = std::fs::read_to_string(ws.glossary_md()).unwrap();
        // Empty starter: only the table header, no terms.
        for banned in [
            "Klein Moretti",
            "Tingen",
            "Backlund",
            "Nachtfalken",
            "Grauer Nebel",
            "Seher-Pfad",
        ] {
            assert!(
                !glossary.contains(banned),
                "starter glossary leaks {banned}"
            );
        }
        let meta: serde_json::Value = data_block::read_data_block(&ws.glossary_md());
        let terms = meta.get("terms").and_then(|t| t.as_array()).unwrap();
        assert!(terms.is_empty());

        let characters = std::fs::read_to_string(ws.characters_md()).unwrap();
        assert!(!characters.contains("| ID |"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// W3: every dedicated target language scaffolds its starter artifacts
    /// (PROJECT/STYLE/CHARACTERS/GLOSSARY/VOLUME) in that language from the
    /// profile labels — no TH/DE foreign bodies in fr/en/ja files — and a
    /// generic code (`es`) falls back to the English template.
    #[test]
    fn scaffold_artifacts_speak_the_target_language() {
        use crate::model::LanguageCode;
        // (target, style title, status prefix, characters title, glossary
        // title, volume title, synopsis heading)
        let cases: &[(TargetLanguage, &str, &str, &str, &str, &str, &str)] = &[
            (
                TargetLanguage::German,
                "Übersetzungs-Stilguide",
                "- **Status:** Entwurf",
                "# Figuren",
                "# Glossar",
                "# Bandnotizen",
                "## Klappentext",
            ),
            (
                TargetLanguage::English,
                "Translation Style Guide",
                "- **Status:** draft",
                "# Characters",
                "# Glossary",
                "# Volume Notes",
                "## Synopsis",
            ),
            (
                TargetLanguage::French,
                "Guide de style de traduction",
                "- **Statut:** brouillon",
                "# Personnages",
                "# Glossaire",
                "# Notes du tome",
                "## Résumé",
            ),
            (
                TargetLanguage::Japanese,
                "翻訳スタイルガイド",
                "- **ステータス:** 下書き",
                "# 登場人物",
                "# 用語集",
                "# 巻の記録",
                "## あらすじ",
            ),
            (
                TargetLanguage::Chinese,
                "翻译风格指南",
                "- **状态:** 草稿",
                "# 角色",
                "# 术语表",
                "# 卷记录",
                "## 简介",
            ),
            (
                TargetLanguage::Korean,
                "번역 스타일 가이드",
                "- **상태:** 초안",
                "# 인물",
                "# 용어집",
                "# 권 기록",
                "## 줄거리",
            ),
            (
                TargetLanguage::Thai,
                "แนวทางการแปล / Style Guide",
                "- **สถานะ / Status:** ฉบับร่าง (draft)",
                "# ตัวละคร / Characters",
                "# คลังคำศัพท์ / Glossary",
                "# บันทึกเล่ม / Volume Notes",
                "## เรื่องย่อ / Synopsis",
            ),
        ];
        let thai_block = |s: &str| s.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c));
        for (target, style_title, status, chars_title, gloss_title, vol_title, synopsis) in cases {
            let root = temp_root(&format!("w3{}", target.label()));
            let _ = std::fs::remove_dir_all(&root);
            let ws = Workspace::new(root.clone(), 1);
            create_project_for_language(&root, "Title", &ModelSet::default(), 1, *target).unwrap();
            let style = std::fs::read_to_string(ws.style_md()).unwrap();
            let project = std::fs::read_to_string(ws.project_md()).unwrap();
            let chars = std::fs::read_to_string(ws.characters_md()).unwrap();
            let gloss = std::fs::read_to_string(ws.glossary_md()).unwrap();
            let volume = std::fs::read_to_string(ws.volume_md()).unwrap();
            let tag = target.label();
            assert!(style.contains(style_title), "{tag} style: {style_title}");
            assert!(style.contains(status), "{tag} style status: {status}");
            assert!(project.contains(synopsis), "{tag} project: {synopsis}");
            assert!(chars.contains(chars_title), "{tag} chars: {chars_title}");
            assert!(gloss.contains(gloss_title), "{tag} glossary: {gloss_title}");
            assert!(volume.contains(vol_title), "{tag} volume: {vol_title}");
            if *target != TargetLanguage::Thai {
                for (name, body) in [
                    ("STYLE", &style),
                    ("PROJECT", &project),
                    ("CHARACTERS", &chars),
                    ("GLOSSARY", &gloss),
                    ("VOLUME", &volume),
                ] {
                    assert!(!thai_block(body), "{tag} {name} leaks Thai: {body}");
                }
            }
            if *target != TargetLanguage::German {
                assert!(
                    !style.contains("Übersetzungs-Stilguide"),
                    "{tag} style leaks the German starter"
                );
            }
            let _ = std::fs::remove_dir_all(&root);
        }
        // Generic fallback: `es` has no dedicated profile — English labels.
        let es = TargetLanguage::new(LanguageCode::new("es").unwrap());
        let root = temp_root("w3es");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project_for_language(&root, "Title", &ModelSet::default(), 1, es).unwrap();
        let style = std::fs::read_to_string(ws.style_md()).unwrap();
        assert!(
            style.contains("Translation Style Guide"),
            "es style: {style}"
        );
        assert!(style.contains("- **Status:** draft"), "es status: {style}");
        assert!(!thai_block(&style), "es style leaks Thai");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// W3/C: `sync_status` rewrites a legacy EN/TH status line in an FR
    /// project to the localized FR prefix + label, other lines untouched;
    /// `set_title` writes the localized translated-title bullet.
    #[test]
    fn sync_status_localizes_legacy_status_lines() {
        let root = temp_root("w3syncfr");
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(root.clone(), 1);
        create_project_for_language(
            &root,
            "Titre",
            &ModelSet::default(),
            1,
            TargetLanguage::French,
        )
        .unwrap();
        // Simulate a pre-W3 file: English status bullet in STYLE + PROJECT.
        for path in [ws.style_md(), ws.project_md()] {
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.replace("- **Statut:**", "- **Status:**");
            std::fs::write(&path, text).unwrap();
        }
        set_title(&ws, "Titre", "Titel FR").unwrap();
        sync_status(&ws, ProjectStatus::InProgress).unwrap();
        let style = std::fs::read_to_string(ws.style_md()).unwrap();
        assert!(style.contains("- **Statut:** en cours"), "style: {style}");
        assert!(!style.contains("- **Status:**"), "style legacy EN remains");
        let project = std::fs::read_to_string(ws.project_md()).unwrap();
        assert!(
            project.contains("- **Statut:** en cours"),
            "project: {project}"
        );
        assert!(
            project.contains("- **Titre traduit:** Titel FR"),
            "project title bullet: {project}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
