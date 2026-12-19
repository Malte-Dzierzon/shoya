//! Character roster rendering: CHARACTERS.md table and translator-prompt blurbs.

use crate::model::{Character, TargetLanguage, artifact_labels_for};

use super::super::{cell, opt_cell as opt};
use super::matching::source_side_alias;

/// Trimmed source-side aliases (JP surface forms tying bare mentions to this
/// character); shared by the translator-prompt blurbs so they cannot drift.
fn source_aliases(c: &Character) -> Vec<&str> {
    c.aliases
        .iter()
        .map(|a| a.trim())
        .filter(|a| source_side_alias(a))
        .collect()
}

/// Render the human-readable Markdown body for CHARACTERS.md in the
/// project's target language (W3: profile artifact labels).
pub fn render_table_for_language(chars: &[Character], target_language: TargetLanguage) -> String {
    let labels = artifact_labels_for(target_language.code());
    let mut s = String::new();
    s.push_str(&format!("# {}\n\n", labels.characters_title));

    if chars.is_empty() {
        s.push_str(&format!("_{}_\n", labels.characters_empty));
        return s;
    }

    s.push_str(labels.characters_header);
    s.push('\n');
    s.push_str("|----|--------|-----|--------|-----|----------|------------------|---------------|-------|----------|\n");
    for c in chars {
        let rels = if c.relationships.is_empty() {
            "—".to_string()
        } else {
            c.relationships
                .iter()
                .map(|r| format!("{} → {}", r.relation, r.target_id))
                .collect::<Vec<_>>()
                .join("; ")
        };
        let jp = if c.aliases.is_empty() {
            cell(&c.jp_name)
        } else {
            cell(&format!("{} ({})", c.jp_name, c.aliases.join(", ")))
        };
        let translated = if c.also_called.is_empty() {
            cell(&c.translated_name)
        } else {
            let calls = c
                .also_called
                .iter()
                .filter(|a| !a.jp.trim().is_empty())
                .map(|a| {
                    let translated = if a.translated_name.trim().is_empty() {
                        c.translated_name.trim()
                    } else {
                        a.translated_name.trim()
                    };
                    format!("{}→{}", a.jp.trim(), translated)
                })
                .collect::<Vec<_>>()
                .join(", ");
            cell(&format!("{} [{}]", c.translated_name, calls))
        };
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&c.id),
            jp,
            translated,
            opt(&c.romaji),
            opt(&c.gender),
            opt(&c.honorific),
            opt(&c.speech_style),
            cell(&rels),
            c.first_seen_chapter
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string()),
            opt(&c.notes),
        ));
    }
    s
}

/// Legacy Thai rendering (byte-identical to the pre-W3 `render_table`):
/// kept for bare workspaces without a PROJECT.md and existing callers.
pub fn render_table(chars: &[Character]) -> String {
    render_table_for_language(chars, TargetLanguage::Thai)
}

/// Render the character blurb for the Translator/Reviewer prompt: one `日本語 → ไทย`
/// bullet plus honorific/speech-style (pronoun/register the spec needs for
/// continuity); empty roster → "".
#[cfg(test)]
pub fn render_context_blurb(chars: &[Character]) -> String {
    render_context_blurb_for_language(chars, TargetLanguage::Thai)
}

pub fn render_context_blurb_for_language(
    chars: &[Character],
    target_language: TargetLanguage,
) -> String {
    if target_language == TargetLanguage::German {
        return render_context_blurb_german(chars);
    }
    if target_language != TargetLanguage::Thai {
        return render_context_blurb_english(chars);
    }
    if chars.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    s.push_str("ตัวละคร — ชื่อไทยหลัง → คือรูปเต็ม/รูปหลักและการสะกดที่ตายตัว (canonical) ห้ามสะกดต่างหรือบัญญัติชื่อไทยใหม่ แต่ห้ามขยายผิวคำสั้นใน SOURCE_JP ให้เป็นชื่อเต็มโดยอัตโนมัติ: ถ้าต้นฉบับใช้แค่นามสกุล/ชื่อ/alias ให้ใช้รูปไทยสั้นที่ตรงผิวคำนั้นอย่างเป็นธรรมชาติ; ถ้ามีรายการ \"เรียกอีกชื่อ\" ให้ใช้ mapping นั้นตรงตัว:\n");
    for c in chars {
        let jp = c.jp_name.trim();
        if jp.is_empty() {
            continue;
        }
        s.push_str("- ");
        s.push_str(jp);
        // Alias hits keep bare-name mentions tied to this character.
        let aliases: Vec<&str> = source_aliases(c);
        if !aliases.is_empty() {
            s.push_str(&format!(" (=คนเดียวกัน: {})", aliases.join(", ")));
        }
        s.push_str(" → ");
        s.push_str(if c.translated_name.trim().is_empty() {
            "—"
        } else {
            c.translated_name.trim()
        });
        push_detail_tail(&mut s, c, c.translated_name.trim(), &THAI_TAIL);
        s.push('\n');
    }
    s
}

/// Per-language labels for the shared detail tail. TH additionally maps the
/// stored `male`/`female` gender values to Thai; EN/DE print them verbatim.
struct TailLabels {
    gender: &'static str,
    honorific: &'static str,
    voice: &'static str,
    alternate: &'static str,
    by_format: &'static str,
    thai_gender: bool,
}

const THAI_TAIL: TailLabels = TailLabels {
    gender: "เพศ",
    honorific: "คำลงท้าย",
    voice: "น้ำเสียง",
    alternate: "เรียกอีกชื่อ",
    by_format: "{jp}→{target} (โดย {by})",
    thai_gender: true,
};
const ENGLISH_TAIL: TailLabels = TailLabels {
    gender: "gender",
    honorific: "address/honorific",
    voice: "voice",
    alternate: "alternate addresses",
    by_format: "{jp}→{target} (used by {by})",
    thai_gender: false,
};
const GERMAN_TAIL: TailLabels = TailLabels {
    gender: "Geschlecht",
    honorific: "Anrede",
    voice: "Stimme",
    alternate: "alias-Adressen",
    by_format: "{jp}→{target} (von {by} verwendet)",
    thai_gender: false,
};

/// Shared per-character tail: gender, honorific, voice and the per-form
/// alternate-address list, in the target language's labels.
fn push_detail_tail(s: &mut String, c: &Character, canonical: &str, labels: &TailLabels) {
    if let Some(gender) = c.gender.as_deref().filter(|x| !x.trim().is_empty()) {
        let gender = gender.trim();
        let gender = if labels.thai_gender {
            match gender {
                "male" => "ชาย",
                "female" => "หญิง",
                other => other,
            }
        } else {
            gender
        };
        s.push_str(&format!(" [{}: {}]", labels.gender, gender));
    }
    if let Some(honorific) = c.honorific.as_deref().filter(|x| !x.trim().is_empty()) {
        s.push_str(&format!(" [{}: {}]", labels.honorific, honorific.trim()));
    }
    if let Some(voice) = c.speech_style.as_deref().filter(|x| !x.trim().is_empty()) {
        s.push_str(&format!(" [{}: {}]", labels.voice, voice.trim()));
    }
    let calls: Vec<String> = c
        .also_called
        .iter()
        .filter(|a| !a.jp.trim().is_empty())
        .map(|a| {
            let target = if a.translated_name.trim().is_empty() {
                canonical
            } else {
                a.translated_name.trim()
            };
            match a.by.as_deref().map(str::trim).filter(|by| !by.is_empty()) {
                Some(by) => labels
                    .by_format
                    .replace("{jp}", a.jp.trim())
                    .replace("{target}", target)
                    .replace("{by}", by),
                None => format!("{}→{}", a.jp.trim(), target),
            }
        })
        .collect();
    if !calls.is_empty() {
        s.push_str(&format!(" [{}: {}]", labels.alternate, calls.join(", ")));
    }
}

fn render_context_blurb_english(chars: &[Character]) -> String {
    if chars.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "Characters. The rendering after → is the canonical English spelling/identity anchor stored in `translated_name`; never invent a variant. Do not expand a short SOURCE_JP surface into the full name. Use each exact alternate address mapping when present:\n",
    );
    for c in chars {
        let jp = c.jp_name.trim();
        if jp.is_empty() {
            continue;
        }
        s.push_str("- ");
        s.push_str(jp);
        let aliases: Vec<&str> = source_aliases(c);
        if !aliases.is_empty() {
            s.push_str(&format!(" (= same person: {})", aliases.join(", ")));
        }
        s.push_str(" → ");
        let canonical = c.translated_name.trim();
        s.push_str(if canonical.is_empty() {
            "—"
        } else {
            canonical
        });
        push_detail_tail(&mut s, c, canonical, &ENGLISH_TAIL);
        s.push('\n');
    }
    s
}

fn render_context_blurb_german(chars: &[Character]) -> String {
    if chars.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    s.push_str("Figuren — der deutsche Name nach → ist die kanonische Vollform mit fester Schreibung; keine abweichende Schreibung und keine neu erfundenen deutschen Namen. Kurze SOURCE_JP-Oberflächen aber nicht automatisch zur Vollform erweitern: Steht im Original nur Nachname/Vorname/Alias, die passende kurze deutsche Form natürlich verwenden; bei Einträgen unter „auch genannt“ gilt exakt dieses Mapping. Anrede (Sie/Du) folgt den address forms, nicht dem Namen:\n");
    for c in chars {
        let jp = c.jp_name.trim();
        if jp.is_empty() {
            continue;
        }
        s.push_str("- ");
        s.push_str(jp);
        let canonical = c.translated_name.trim();
        if !canonical.is_empty() {
            s.push('→');
            s.push_str(canonical);
        }
        push_detail_tail(&mut s, c, canonical, &GERMAN_TAIL);
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests;
