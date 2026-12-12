//! Glossary prompt-blurb rendering for the three target languages. One row
//! contract, per-language labels — the wording is byte-identical to the three
//! former per-language renderers (KV-cache stability).

use crate::model::{GlossaryTerm, TargetLanguage, TermPolicy};

use super::{
    effective_policy, forbidden_renderings, policy_prompt_label, prompt_translated_rendering,
};

struct BlurbLabels {
    header: &'static str,
    forbidden_empty: &'static str,
    forbidden_prefix: &'static str,
    retain_suffix: &'static str,
    context_rule_prefix: &'static str,
    note_prefix: &'static str,
    /// TH blurbs route the target through `prompt_translated_rendering`
    /// (parenthetical-gloss stripping); EN/DE print `translated_term` as-is.
    prompt_rendering: bool,
}

const THAI: BlurbLabels = BlurbLabels {
    header: "คำศัพท์ที่กำหนดไว้ (อ่านนโยบายทุกข้อก่อนแปล):\n\
        - HARD_LOCKED: ต้องใช้คำที่กำหนดแบบตรงตัว ห้ามเปลี่ยนเอง\n\
        - PREFERRED: ควรใช้คำที่กำหนดเป็นค่าเริ่มต้น แต่ปรับได้เมื่อไวยากรณ์/บริบทจำเป็น\n\
        - FORBIDDEN: ห้ามใช้คำแปลที่ระบุไว้กับศัพท์ญี่ปุ่นนี้\n\
        - CONTEXT_DEPENDENT: เลือกคำตามกฎบริบทที่ระบุ\n",
    forbidden_empty: "ห้ามใช้คำแปลที่ระบุในหมายเหตุ",
    forbidden_prefix: "ห้ามใช้: ",
    retain_suffix: " [ห้ามแปล/คงคำเดิม]",
    context_rule_prefix: "กฎบริบท: ",
    note_prefix: "หมายเหตุ: ",
    prompt_rendering: true,
};

const ENGLISH: BlurbLabels = BlurbLabels {
    header: "Controlled terminology. Legacy `translated_term`/`forbidden_translations` fields contain English target renderings in this run:\n\
        - HARD_LOCKED: use the saved form exactly.\n\
        - PREFERRED: use the saved form by default; adjust only when English grammar genuinely requires it.\n\
        - FORBIDDEN: never use the listed rendering for this Japanese term.\n\
        - CONTEXT_DEPENDENT: follow the saved context rule.\n",
    forbidden_empty: "avoid the rendering described in the note",
    forbidden_prefix: "forbidden: ",
    retain_suffix: " [retain exactly]",
    context_rule_prefix: "context rule: ",
    note_prefix: "note: ",
    prompt_rendering: false,
};

const GERMAN: BlurbLabels = BlurbLabels {
    header: "Festgelegte Begriffe. Die Felder `translated_term`/`forbidden_translations` enthalten in diesem Durchgang deutsche Zielformen:\n\
        - HARD_LOCKED: die gespeicherte Form exakt verwenden.\n\
        - PREFERRED: die gespeicherte Form als Standard verwenden; nur anpassen, wenn die deutsche Grammatik es wirklich verlangt.\n\
        - FORBIDDEN: die gelistete Wiedergabe für diesen japanischen Begriff nie verwenden.\n\
        - CONTEXT_DEPENDENT: der gespeicherten Kontextregel folgen.\n",
    forbidden_empty: "die in der Anmerkung beschriebene Wiedergabe meiden",
    forbidden_prefix: "verboten: ",
    retain_suffix: " [exakt beibehalten]",
    context_rule_prefix: "Kontextregel: ",
    note_prefix: "Anmerkung: ",
    prompt_rendering: false,
};

pub fn render_context_blurb_for_language(
    terms: &[GlossaryTerm],
    target_language: TargetLanguage,
) -> String {
    let labels = match target_language {
        TargetLanguage::German => &GERMAN,
        TargetLanguage::Thai => &THAI,
        _ => &ENGLISH,
    };
    render_blurb(terms, labels)
}

fn render_blurb(terms: &[GlossaryTerm], labels: &BlurbLabels) -> String {
    if terms.is_empty() {
        return String::new();
    }
    let mut s = String::from(labels.header);
    for t in terms {
        let jp = t.jp_term.trim();
        if jp.is_empty() {
            continue;
        }
        let policy = effective_policy(t);
        s.push_str("- ");
        s.push_str(policy_prompt_label(policy));
        s.push_str(" | ");
        s.push_str(jp);
        if let Some(romaji) = t.romaji.as_deref().filter(|r| !r.trim().is_empty()) {
            s.push_str(&format!(" ({})", romaji.trim()));
        }
        match policy {
            TermPolicy::Forbidden => {
                let forbidden = forbidden_renderings(t);
                s.push_str(" | ");
                if forbidden.is_empty() {
                    s.push_str(labels.forbidden_empty);
                } else {
                    s.push_str(labels.forbidden_prefix);
                    s.push_str(&forbidden.join(", "));
                }
            }
            _ => {
                s.push_str(" → ");
                let target = if labels.prompt_rendering {
                    prompt_translated_rendering(t)
                } else {
                    t.translated_term.trim()
                };
                s.push_str(if target.is_empty() { "—" } else { target });
            }
        }
        if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
            s.push_str(&format!(" [{}]", cat.trim()));
        }
        if matches!(t.do_not_translate, Some(true)) {
            s.push_str(labels.retain_suffix);
        }
        if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
            s.push_str(&format!(" [{}{}]", labels.context_rule_prefix, rule.trim()));
        }
        if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
            s.push_str(&format!(" [{}{}]", labels.note_prefix, gloss.trim()));
        }
        s.push('\n');
    }
    s
}
