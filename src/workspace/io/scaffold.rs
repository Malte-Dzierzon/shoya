//! Create the project tree + metadata templates. On import we materialize the
//! canonical layout and write all five metadata files, each with a `honya:data`
//! block so the agents can read/mutate them through the workspace API.

use std::path::Path;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::model::{
    DomainProfile, GlossaryTerm, ModelSet, ProjectStatus, SourceLanguage, TargetLanguage,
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

/// Markdown bullet whose value [`sync_status`] rewrites in STYLE.md / PROJECT.md.
const STATUS_LINE_PREFIX: &str = "- **สถานะ / Status:**";
const STATUS_LINE_PREFIX_EN: &str = "- **Status:**";

const TITLE_TH_LINE_PREFIX: &str = "- **ชื่อไทย / Thai title:**";
const TITLE_TARGET_LINE_PREFIX: &str = "- **Translated title:**";

/// Rewrite PROJECT.md title fields while preserving unrelated body/data.
pub fn set_title(ws: &Workspace, title: &str, translated_title: &str) -> std::io::Result<()> {
    let path = ws.project_md();
    let title = title.trim();
    let translated_title = translated_title.trim();

    let (body, mut meta) = data_block::read_parts::<ProjectMeta>(&path);
    meta.title = title.to_string();
    meta.translated_title = translated_title.to_string();
    let title_prefix = match meta.target_language {
        TargetLanguage::Thai => TITLE_TH_LINE_PREFIX,
        _ => TITLE_TARGET_LINE_PREFIX,
    };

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
        if line.trim_start().starts_with(TITLE_TH_LINE_PREFIX)
            || line.trim_start().starts_with(TITLE_TARGET_LINE_PREFIX)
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

/// Replace the value of the "สถานะ / Status:" bullet, preserving every other line
/// (appended style notes, the synopsis, etc.). Returns the body unchanged when no
/// such line is present.
fn rewrite_status_line(body: &str, label: &str) -> String {
    let mut replaced = false;
    let lines: Vec<String> = body
        .lines()
        .map(|line| {
            let prefix = if line.trim_start().starts_with(STATUS_LINE_PREFIX) {
                Some(STATUS_LINE_PREFIX)
            } else if line.trim_start().starts_with(STATUS_LINE_PREFIX_EN) {
                Some(STATUS_LINE_PREFIX_EN)
            } else {
                None
            };
            if !replaced && let Some(prefix) = prefix {
                replaced = true;
                format!("{prefix} {label}")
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
    let label = match project_meta.target_language {
        TargetLanguage::Thai => status.label_th(),
        _ => status.label_en(),
    };
    // STYLE.md: update both the human-readable line and the machine status field.
    let style_path = ws.style_md();
    if style_path.exists() {
        let (body, mut meta) = data_block::read_parts::<StyleMeta>(&style_path);
        let new_body = rewrite_status_line(&body, label);
        if meta.status != status.slug() || new_body != body {
            meta.status = status.slug().to_string();
            data_block::write_with_data(&style_path, &new_body, &meta)?;
        }
    }

    // PROJECT.md: only the body line — its data block (title/synopsis/models) is
    // written back verbatim from the single read above so the synopsis is never clobbered.
    if project_path.exists() {
        let new_body = rewrite_status_line(&project_body, label);
        if new_body != project_body {
            data_block::write_with_data(&project_path, &new_body, &project_meta)?;
        }
    }

    Ok(())
}

/// Create the project tree and write all root metadata + the first volume.
/// Dir creation is idempotent; root metadata is written only when absent.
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
            &characters::render_table(&[]),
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
            &glossary::render_table(&seed),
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

fn render_project_body(title: &str, date: &str, models: &ModelSet) -> String {
    format!(
        "# {title}\n\
         \n\
         - **สร้างเมื่อ / Created:** {date}\n\
         - **สถานะ / Status:** กำลังนำเข้า (importing)\n\
         \n\
         ## เรื่องย่อ / Synopsis\n\
         \n\
         _ยังไม่มีเรื่องย่อ — แก้ไขได้ที่นี่_\n\
         \n\
         ## โมเดลที่ใช้ / Models\n\
         \n\
         | บทบาท / Role | Model |\n\
         |--------------|-------|\n\
         | Orchestrator | `{orch}` |\n\
         | Translator   | `{trans}` |\n\
         | Reviewer     | `{rev}` |\n\
         \n\
         ## ไฟล์อ้างอิง / Reference files\n\
         \n\
         - `CHARACTERS.md` — ตัวละคร สรรพนาม น้ำเสียง\n\
         - `GLOSSARY.md` — คำศัพท์เฉพาะ ชื่อสถานที่ สกิล\n\
         - `STYLE.md` — แนวทางการเรียบเรียงและน้ำเสียงรวม\n",
        title = title,
        date = date,
        orch = models.orchestrator.model,
        trans = models.translator.model,
        rev = models.reviewer.model,
    )
}

fn render_project_body_for_language(
    title: &str,
    date: &str,
    models: &ModelSet,
    target_language: TargetLanguage,
) -> String {
    if target_language == TargetLanguage::Thai {
        return render_project_body(title, date, models);
    }
    let language = target_language.label();
    format!(
        "# {title}\n\
         \n\
         - **Created:** {date}\n\
         - **Status:** importing\n\
         - **Translation language:** {language}\n\
         \n\
         ## Synopsis\n\
         \n\
         _No synopsis yet — edit this section at any time._\n\
         \n\
         ## Models\n\
         \n\
         | Role | Model |\n\
         |------|-------|\n\
         | Orchestrator | `{orch}` |\n\
         | Translator   | `{trans}` |\n\
         | Reviewer     | `{rev}` |\n\
         \n\
         ## Reference files\n\
         \n\
         - `CHARACTERS.md` — cast, names, forms of address, and voice\n\
         - `GLOSSARY.md` — terminology, places, organizations, and abilities\n\
         - `STYLE.md` — target prose and localization conventions\n",
        orch = models.orchestrator.model,
        trans = models.translator.model,
        rev = models.reviewer.model,
    )
}

fn render_style_body(date: &str) -> String {
    format!(
        "# แนวทางการแปล / Style Guide\n\
         \n\
         - **สร้างเมื่อ / Created:** {date}\n\
         - **สถานะ / Status:** ฉบับร่าง (draft)\n\
         \n\
         ## น้ำเสียงรวม / Overall Tone\n\
         \n\
         _กำหนดน้ำเสียงโดยรวมของงานแปล เช่น ทางการ/กันเอง ระดับความลื่นไหล_\n\
         \n\
         ## หลักการเรียบเรียง / Rendering Principles\n\
         \n\
         1. รักษาอารมณ์ ความรู้สึก และบุคลิกของตัวละครต้นฉบับ เรียบเรียงให้เป็นภาษาไทยที่เป็นธรรมชาติ ไม่แปลตรงตัว\n\
         2. คงองค์ประกอบ Markdown และคำทับศัพท์ตาม GLOSSARY\n\
         3. คงบุคลิกตัวละครและน้ำเสียงตามต้นฉบับ ไม่ตัดทอนหรือเพิ่มเติม\n\
         \n\
         ## ข้อตกลงเฉพาะเรื่อง / Series-specific Conventions\n\
         \n\
         _บันทึกข้อตกลงเฉพาะของซีรีส์นี้ เช่น การทับศัพท์ คำลงท้าย ระบบเรียกขาน_\n",
        date = date,
    )
}

fn render_style_body_for_language(date: &str, target_language: TargetLanguage) -> String {
    if target_language == TargetLanguage::Thai {
        return render_style_body(date);
    }
    if target_language == TargetLanguage::German {
        return render_style_body_german(date);
    }
    let language = target_language.label();
    format!(
        "# Translation Style Guide\n\
         \n\
         - **Created:** {date}\n\
         - **Status:** draft\n\
         - **Target language:** {language}\n\
         \n\
         ## Overall Tone\n\
         \n\
         _Define the book's narrative voice, dialogue register, and degree of localization here._\n\
         \n\
         ## Rendering Principles\n\
         \n\
         1. Preserve the source's emotion, characterization, POV, subtext, and information; write fluent, publication-ready {language} for native readers without literal Japanese syntax or transliteration.\n\
         2. Keep Markdown, 
         ## Series-specific Conventions\n\
         \n\
         _Record romanization, honorific, naming-order, SFX, and dialogue conventions for this series._\n"
    )
}

/// German starter STYLE.md: a neutral, editable template (tone placeholder,
/// Sie/Du rule, terminology binding, German quotes). Adapt it to the book.
/// Uses the English status line so [`sync_status`] keeps working.
fn render_style_body_german(date: &str) -> String {
    format!(
        "# Übersetzungs-Stilguide\n\
         \n\
         - **Created:** {date}\n\
         - **Status:** draft\n\
         - **Target language:** German\n\
         \n\
         ## Ton\n\
         \n\
         - Erzählstimme und Register dieses Buchs hier festhalten (z. B. ruhig/lakonisch/üppig; modern/zeitlos/leicht archaisch).\n\
         - Natürliches, flüssiges li
         \n\
         ## Anrede (Sie/Du)\n\
         \n\
         - Die Anrede folgt den `address forms` in CHARACTERS.md: Fremde, Vorgesetzte, Formelles → Sie; Vertraute je nach Epoche und Verhältnis → Du.\n\
         - Pronomen/nominale Anrede aus CHARACTERS übernehmen, nicht normalisieren.\n\
         \n\
         ## Terminologie (GLOSSARY.md)\n\
         \n\
         - Alle GLOSSARY-Einträge erscheinen exakt in ihrer gesperrten deutschen Form, immer großgeschrieben.\n\
         - Protected:yes-Einträge niemals abwandeln oder neu übersetzen; bei Konflikten einen Kontinuitätshinweis hinterlassen.\n\
         - Keine neuen festen Begriffe ohne GLOSSARY-Eintrag einführen.\n\
         \
         \n\
         ## Anführungszeichen und Rechtschreibung\n\
         \n\
         - Wörtliche Rede in „…“, Zitate im Zitat in ‚…‘; Gedanken kursiv oder in ‚…‘, einheitlich pro Projekt.\n\
         - Korrektes ß/ä/ö/ü; Satzzeichen und Abstände nach Duden.\n\
         - Keine englischen Anführungszeichen oder Einheiten.\n\
         \
         \n\
         ## Konventionen dieser Reihe\n\
         \n\
         _Namen, Titel, Anredeformen, SFX und Dialogkonventionen dieser Reihe hier festhalten; Vorlage an das Buch anpassen._\n"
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
        data.running_recap = match target_language {
            TargetLanguage::Thai => format!("เล่ม: {}", lbl.trim()),
            _ => format!("Volume: {}", lbl.trim()),
        };
    }

    let body = volume::render_body(&data);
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
        for (label, body) in [
            ("th", render_style_body("2026-01-01")),
            (
                "en",
                render_style_body_for_language("2026-01-01", TargetLanguage::English),
            ),
            (
                "de",
                render_style_body_for_language("2026-01-01", TargetLanguage::German),
            ),
        ] {
            assert!(
                body.lines().count() <= 45,
                "{label}: {} lines",
                body.lines().count()
            );
        }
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
        assert!(style.contains("Terminologie (GLOSSARY.md)"));
        assert!(style.contains("- **Status:** draft"));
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
        assert!(project.contains("Status:** in progress"));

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
}
