//! Markdown-body table/style parsing for lexicon files without a
//! domain store (volume-scope `Vol_NN/*.md`) and for STYLE.md blocks.
//!
//! Root GLOSSARY/CHARACTERS go through the domain stores (data block
//! is authoritative); the parsers here mirror the Streamlit
//! `parse_*_body` helpers (`web_ui/components/fs.py`) so volume files
//! the Streamlit UI could edit keep parsing identically. Rendering
//! volume bodies reuses the domain renderers, not copies of them.

use std::collections::HashSet;

pub const DASH: &str = "—";
pub const STYLE_LINE_CAP: usize = 45;

/// Split a `| a | b |` row on unescaped pipes; `\|` is a literal pipe.
pub fn split_md_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if s.ends_with('|') && !s.ends_with("\\|") {
        s = &s[..s.len() - 1];
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            cur.push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if esc {
        cur.push('\\');
    }
    cells.push(cur.trim().to_string());
    cells
}

pub fn is_sep_line(line: &str) -> bool {
    let s = line.trim();
    if !(s.starts_with('|') && s.ends_with('|')) {
        return false;
    }
    let inner: String = s
        .chars()
        .filter(|c| !matches!(c, '|' | ' ' | ':'))
        .collect();
    !inner.is_empty() && inner.chars().all(|c| c == '-')
}

/// Every localized header row for `kind` (`"glossary"`/`"characters"`)
/// across the dedicated-profile languages, via the core label table.
fn header_rows(kind: &str) -> HashSet<Vec<String>> {
    let mut set = HashSet::new();
    for lang in crate::model::TargetLanguage::ALL {
        let labels = crate::model::artifact_labels_for(lang.code());
        let header = if kind == "glossary" {
            labels.glossary_header
        } else {
            labels.characters_header
        };
        set.insert(split_md_row(header));
    }
    set
}

pub fn undash(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t == DASH {
        String::new()
    } else {
        t.to_string()
    }
}

/// Loose bool cell: yes/y/true/1/x/✓/on (case-insensitive) → true.
pub fn normalize_flag(s: &str) -> bool {
    matches!(
        s.trim().to_lowercase().as_str(),
        "yes" | "y" | "true" | "1" | "x" | "✓" | "on"
    )
}

/// UI policy triple: `preferred` | `strict` | `do-not-translate`
/// (aliases + substring rules mirror Streamlit `normalize_policy`).
pub fn normalize_policy(s: &str) -> &'static str {
    let t = s.trim().to_lowercase();
    match t.as_str() {
        "strict" | "hard locked" | "hard-locked" | "hardlocked" => return "strict",
        "do-not-translate" | "do not translate" | "forbidden" => return "do-not-translate",
        "preferred" | "context dependent" | "context-dependent" | "" => return "preferred",
        _ => {}
    }
    if t.contains("hard") || t == "strict" {
        "strict"
    } else if t.contains("forbid") || t.replace('-', " ").contains("not translate") {
        "do-not-translate"
    } else {
        "preferred"
    }
}

/// One parsed glossary body row (Streamlit column vocabulary).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyGlossaryRow {
    pub source: String,
    pub target: String,
    pub romaji: String,
    pub category: String,
    /// UI triple: preferred | strict | do-not-translate.
    pub policy: String,
    pub protected: bool,
    pub do_not_translate: bool,
    pub forbidden: String,
    pub first_ch: String,
    pub notes: String,
}

/// Parse a GLOSSARY.md body table (9 cells/row). Protected is derived:
/// the Rust table shows only the effective policy, so `hard locked`
/// reads back as strict + protected (Streamlit semantics).
pub fn parse_glossary_body(body: &str) -> Vec<BodyGlossaryRow> {
    let headers = header_rows("glossary");
    let mut rows = Vec::new();
    for line in body.lines() {
        let s = line.trim();
        if !s.starts_with('|') || is_sep_line(s) || (s.contains("日本語") && s.contains("Target"))
        {
            continue;
        }
        let cells = split_md_row(s);
        if cells.len() != 9 || headers.contains(&cells) {
            continue;
        }
        let policy = normalize_policy(&cells[4]);
        rows.push(BodyGlossaryRow {
            source: undash(&cells[0]),
            target: undash(&cells[1]),
            romaji: undash(&cells[2]),
            category: undash(&cells[3]),
            protected: policy == "strict",
            policy: policy.to_string(),
            do_not_translate: normalize_flag(&cells[5]),
            forbidden: undash(&cells[6]),
            first_ch: undash(&cells[7]),
            notes: undash(&cells[8]),
        });
    }
    rows
}

/// `Name (a, b)` → `(Name, [a, b])`; also accepts full-width parens.
fn split_jp_aliases(cell: &str) -> (String, Vec<String>) {
    let t = undash(cell);
    for (open, close) in [('(', ')'), ('（', '）')] {
        if t.ends_with(close) && t.contains(open) {
            let inner_start = t.rfind(open).unwrap();
            let name = t[..inner_start].trim();
            if !name.is_empty() {
                let inside = &t[inner_start + open.len_utf8()..t.len() - close.len_utf8()];
                let aliases: Vec<String> = inside
                    .split(',')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_string)
                    .collect();
                return (name.to_string(), aliases);
            }
        }
    }
    (t, Vec::new())
}

/// `Target [jp→tr, …]` → `(Target, [jp, …])`; the bracket is display-only.
fn split_translated(cell: &str) -> (String, Vec<String>) {
    let t = undash(cell);
    if t.ends_with(']') && t.contains(" [") {
        let idx = t.rfind(" [").unwrap();
        let name = t[..idx].trim();
        if !name.is_empty() {
            let inside = &t[idx + 2..t.len() - 1];
            let jps: Vec<String> = inside
                .split(',')
                .map(|e| e.split('→').next().unwrap_or("").trim().to_string())
                .filter(|j| !j.is_empty())
                .collect();
            return (name.to_string(), jps);
        }
    }
    (t, Vec::new())
}

/// One parsed characters body row (all 10 Rust cols + derived Aliases).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyCharacterRow {
    pub id: String,
    pub character: String,
    pub target: String,
    pub romaji: String,
    pub gender: String,
    pub honorific: String,
    pub register: String,
    pub relations: String,
    pub first_ch: String,
    pub notes: String,
    pub aliases: String,
}

/// Parse a CHARACTERS.md body table (10 cells/row). `also_called`
/// bracket mappings fold into `Aliases` as plain names (the bracket
/// form cannot be rebuilt from the view alone — Streamlit shortcut).
pub fn parse_characters_body(body: &str) -> Vec<BodyCharacterRow> {
    let headers = header_rows("characters");
    let mut rows = Vec::new();
    for line in body.lines() {
        let s = line.trim();
        if !s.starts_with('|') || is_sep_line(s) || (s.contains("日本語") && s.contains("Target"))
        {
            continue;
        }
        let cells = split_md_row(s);
        if cells.len() != 10 || headers.contains(&cells) {
            continue;
        }
        let (character, a0) = split_jp_aliases(&cells[1]);
        let (target, a1) = split_translated(&cells[2]);
        let mut seen: Vec<String> = Vec::new();
        for alias in a0.into_iter().chain(a1) {
            if !seen.contains(&alias) {
                seen.push(alias);
            }
        }
        let register = undash(&cells[6]);
        rows.push(BodyCharacterRow {
            id: undash(&cells[0]),
            character,
            target,
            romaji: undash(&cells[3]),
            gender: undash(&cells[4]),
            honorific: undash(&cells[5]),
            register: if register == DASH {
                String::new()
            } else {
                register
            },
            relations: undash(&cells[7]),
            first_ch: undash(&cells[8]),
            notes: undash(&cells[9]),
            aliases: seen.join(", "),
        });
    }
    rows
}

// --------------------------------------------------------------------- style ---

const STYLE_META_WORDS: &[&str] = &[
    "Created",
    "Status",
    "Target language",
    "Zielsprache",
    "Erstellt",
    "Statut",
    "Langue cible",
    "Créé le",
    "ステータス",
    "作成日",
    "対象言語",
    "状態",
    "创建日期",
    "目标语言",
    "状态",
    "작성일",
    "대상 언어",
    "สถานะ",
    "สร้างเมื่อ",
    "ภาษาเป้าหมาย",
];

/// Structural STYLE line: blank, `#` heading, `- **Meta:**` line, or a
/// `_placeholder_` note. Everything else is an editable rule.
pub fn is_style_fixed(line: &str) -> bool {
    let s = line.trim();
    if s.is_empty() || s.starts_with('#') {
        return true;
    }
    if let Some(rest) = s.strip_prefix("- **") {
        if STYLE_META_WORDS.iter().any(|w| rest.starts_with(w)) && rest.contains("**") {
            return true;
        }
    }
    s.len() > 1 && s.starts_with('_') && s.ends_with('_')
}

/// STYLE body → `[(is_fixed, line)]` skeleton; fixed lines are preserved
/// byte-identically (modulo trailing-space trim per line, as Streamlit).
pub fn parse_style_blocks(body: &str) -> Vec<(bool, String)> {
    body.lines()
        .map(|line| (is_style_fixed(line), line.trim_end().to_string()))
        .collect()
}

/// Merge edited rules back into the block skeleton: fixed lines stay,
/// deleted rules vanish, appended rules land at the end (Streamlit
/// `render_style_blocks` semantics).
pub fn render_style_blocks(blocks: &[(bool, String)], rules: &[String]) -> String {
    let clean: Vec<String> = rules
        .iter()
        .map(|r| r.trim_end().to_string())
        .filter(|r| !r.trim().is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut idx = 0;
    for (fixed, text) in blocks {
        if *fixed {
            out.push(text.clone());
        } else if idx < clean.len() {
            out.push(clean[idx].clone());
            idx += 1;
        }
    }
    out.extend(clean.into_iter().skip(idx));
    let joined = out.join("\n");
    let trimmed = joined.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// Body line count against the 45-line style cap.
pub fn style_line_count(body: &str) -> usize {
    let s = body.trim();
    if s.is_empty() { 0 } else { s.lines().count() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glossary_body_round_trip_skips_header_and_sep() {
        let body = "# Glossary\n\n| 日本語 | Target | Romaji | Category | Policy | Do not translate | Forbidden | First chapter | Context/notes |\n|--------|-----|--------|------|--------|---------|---------|-------|----------------|\n| Klein | 克莱恩 | kurain | character | hard locked | ✓ | — | 1 | Moretti |\n";
        let rows = parse_glossary_body(body);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "Klein");
        assert_eq!(rows[0].policy, "strict");
        assert!(rows[0].protected);
        assert!(rows[0].do_not_translate);
    }

    #[test]
    fn style_blocks_preserve_fixed_and_merge_rules() {
        let body = "# STYLE\n\n- **Status:** draft\n\n- rule one\n- rule two\n";
        let blocks = parse_style_blocks(body);
        let rendered = render_style_blocks(&blocks, &["- rule one edited".to_string()]);
        assert!(rendered.contains("- **Status:** draft"), "{rendered}");
        assert!(rendered.contains("- rule one edited"), "{rendered}");
        assert!(!rendered.contains("rule two"), "{rendered}");
    }
}
