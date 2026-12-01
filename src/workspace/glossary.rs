//! Read/upsert/render GLOSSARY.md. Data block is `{"terms": [GlossaryTerm,...]}`,
//! keyed on the compound (normalized `jp_term`, normalized `category`) so one
//! source name used by different personas/identities keeps separate entries.
//! `render_context_blurb` builds the terminology-control list injected into the
//! Translator prompt.

use serde::{Deserialize, Serialize};

use crate::model::{GlossaryTerm, TargetLanguage, TermPolicy};
use crate::workspace::Workspace;
use crate::workspace::data_block;

/// On-disk JSON payload wrapper for GLOSSARY.md.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct GlossaryBlock {
    #[serde(default)]
    terms: Vec<GlossaryTerm>,
}

/// Load all glossary terms (empty vec when absent/empty).
pub fn load(ws: &Workspace) -> Vec<GlossaryTerm> {
    let block: GlossaryBlock = data_block::read_data_block(&ws.glossary_md());
    block.terms
}

/// Result of a glossary upsert that may be blocked by a controlled terminology rule.
#[derive(Debug, Clone)]
pub enum GlossaryUpsertOutcome {
    Inserted,
    Updated,
    /// The matching existing term is controlled/protected, so an automatic
    /// Orchestrator write was skipped. `conflict` means the attempted rendering
    /// differed from, or would violate, the saved terminology policy. Register
    /// conflicts (TEIL 2: same compound key with a different established
    /// target, or a new source stealing an established German name) also
    /// surface here with `conflict: true`; the attempt is logged to the
    /// `glossary-conflicts.json` sidecar, see [`conflicts`].
    Protected {
        existing: GlossaryTerm,
        conflict: bool,
    },
}

/// Why an automatic glossary write was refused by the conflict guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GlossaryConflictKind {
    /// Same (source, persona/category) already has a different German target.
    TargetOverwrite,
    /// A different entry already owns the attempted German name.
    TargetCollision,
}

/// One refused automatic write, appended to the `glossary-conflicts.json`
/// sidecar next to GLOSSARY.md (best-effort: a failed append never fails the
/// upsert itself).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GlossaryConflict {
    pub at_unix: u64,
    pub kind: GlossaryConflictKind,
    pub jp_term: String,
    pub category: Option<String>,
    pub established: String,
    pub attempted: String,
}

/// Sidecar path holding refused automatic writes, next to GLOSSARY.md.
pub fn conflicts_path(ws: &Workspace) -> std::path::PathBuf {
    ws.root.join("glossary-conflicts.json")
}

/// Read the logged glossary conflicts (empty when none were recorded).
pub fn conflicts(ws: &Workspace) -> Vec<GlossaryConflict> {
    let path = conflicts_path(ws);
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log_conflict(ws: &Workspace, record: &GlossaryConflict) {
    let mut logged = conflicts(ws);
    logged.push(record.clone());
    if let Ok(body) = serde_json::to_string_pretty(&logged) {
        let _ = data_block::atomic_write(&conflicts_path(ws), &body);
    }
}

/// Compound identity of a term: normalized source plus normalized persona or
/// category. Separate entries for e.g. Klein Moretti / Der Narr / Sherlock
/// Moriarty / Gehrman Sparrow never overwrite each other's register or German
/// name, even when they share one source form. Normalization reuses the same
/// [`normalize`] the file already uses for source matching.
fn compound_key(t: &GlossaryTerm) -> (String, String) {
    (
        normalize(&t.jp_term),
        normalize(t.category.as_deref().unwrap_or("")),
    )
}

/// Insert or merge a term (matched on the compound normalized `jp_term` +
/// normalized `category` key) and re-render; on a match, non-empty incoming
/// fields overwrite, missing fields are preserved.
/// This is the trusted/manual path used by the Lexicon and tests; it may edit or
/// clear a protected flag, and it forces through the conflict guard.
pub fn upsert(ws: &Workspace, t: GlossaryTerm) -> std::io::Result<()> {
    upsert_inner(ws, t, false, true).map(|_| ())
}

/// Orchestrator-safe upsert: protected existing terms are terminology locks and
/// are never overwritten by automatic metadata turns. Also runs the conflict
/// guard in non-force mode: an established German target is kept and the
/// attempt is logged instead of overwritten. Use [`upsert_with_options`] with
/// `force = true` only for an explicit human/coherence override.
pub fn upsert_from_orchestrator(
    ws: &Workspace,
    t: GlossaryTerm,
) -> std::io::Result<GlossaryUpsertOutcome> {
    upsert_with_options(ws, t, false)
}

/// [`upsert_from_orchestrator`] with an explicit conflict-guard bypass. All
/// automatic callers default to `force = false`; pass `true` only for an
/// explicit human/coherence decision that intentionally renames an
/// established target.
pub fn upsert_with_options(
    ws: &Workspace,
    t: GlossaryTerm,
    force: bool,
) -> std::io::Result<GlossaryUpsertOutcome> {
    upsert_inner(ws, t, true, force)
}

fn upsert_inner(
    ws: &Workspace,
    mut t: GlossaryTerm,
    respect_protection: bool,
    force: bool,
) -> std::io::Result<GlossaryUpsertOutcome> {
    normalize_term_controls(&mut t);
    let key = compound_key(&t);
    let mut terms = load(ws);
    let outcome;

    if let Some(existing) = terms.iter_mut().find(|e| compound_key(e) == key) {
        if respect_protection && blocks_automatic_update(existing) {
            let conflict = controlled_conflict(existing, &t);
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: existing.clone(),
                conflict,
            });
        }
        let established_target = existing.translated_term.trim().to_string();
        let attempted_target = t.translated_term.trim().to_string();
        if !force
            && !established_target.is_empty()
            && !attempted_target.is_empty()
            && normalize(&attempted_target) != normalize(&established_target)
        {
            log_conflict(
                ws,
                &GlossaryConflict {
                    at_unix: now_unix(),
                    kind: GlossaryConflictKind::TargetOverwrite,
                    jp_term: existing.jp_term.clone(),
                    category: existing.category.clone(),
                    established: established_target.clone(),
                    attempted: attempted_target.clone(),
                },
            );
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: existing.clone(),
                conflict: true,
            });
        }
        merge_into(existing, t);
        outcome = GlossaryUpsertOutcome::Updated;
    } else if !force && !t.translated_term.trim().is_empty() {
        // No compound-key match: an automatic write (often without
        // `category`) must not slip past a source-wide protection lock by
        // inserting a parallel entry next to the locked term.
        if respect_protection
            && let Some(existing) = terms.iter().find(|e| {
                normalize(&e.jp_term) == key.0 && blocks_automatic_update(e)
            })
        {
            let conflict = controlled_conflict(existing, &t);
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: existing.clone(),
                conflict,
            });
        }
        let attempted_key = normalize(&t.translated_term);
        let colliding = terms.iter().find(|e| {
            compound_key(e) != key
                && !e.translated_term.trim().is_empty()
                && normalize(&e.translated_term) == attempted_key
        });
        if let Some(colliding) = colliding {
            log_conflict(
                ws,
                &GlossaryConflict {
                    at_unix: now_unix(),
                    kind: GlossaryConflictKind::TargetCollision,
                    jp_term: t.jp_term.clone(),
                    category: t.category.clone(),
                    established: colliding.translated_term.clone(),
                    attempted: t.translated_term.clone(),
                },
            );
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: colliding.clone(),
                conflict: true,
            });
        }
        terms.push(t);
        outcome = GlossaryUpsertOutcome::Inserted;
    } else {
        terms.push(t);
        outcome = GlossaryUpsertOutcome::Inserted;
    }

    save_all(ws, terms)?;
    Ok(outcome)
}

/// Sort into the stored order and write. Shared so the sort a reader depends on
/// is decided in one place.
fn save_all(ws: &Workspace, mut terms: Vec<GlossaryTerm>) -> std::io::Result<()> {
    // Stable order: category then jp_term.
    terms.sort_by(|a, b| {
        let ca = a.category.as_deref().unwrap_or("");
        let cb = b.category.as_deref().unwrap_or("");
        ca.cmp(cb).then_with(|| a.jp_term.cmp(&b.jp_term))
    });
    let body = render_table(&terms);
    let block = GlossaryBlock { terms };
    data_block::write_with_data(&ws.glossary_md(), &body, &block)
}

/// Replace the stored term outright, inserting when absent.
///
/// [`upsert`] merges, because an automatic metadata turn may only ever add. A
/// human editing the form is authoritative, including about what should no
/// longer be there — clearing a gloss or emptying the forbidden list has to
/// mean it.
/// Replace the stored term with this one outright (compound key: normalized
/// `jp_term` + normalized `category`), inserting when absent. Human edits pass
/// the loaded entry back, so the compound match resolves the right persona
/// entry even when two identities share one source name.
pub fn replace(ws: &Workspace, mut t: GlossaryTerm) -> std::io::Result<()> {
    normalize_term_controls(&mut t);
    let key = compound_key(&t);
    let mut terms = load(ws);
    match terms.iter().position(|e| compound_key(e) == key) {
        Some(i) => terms[i] = t,
        None => terms.push(t),
    }
    save_all(ws, terms)
}

/// Remove the term(s) whose normalized `jp_term` matches. No-op if absent.
/// Source-level on purpose: the callers pass a bare source string, so deleting
/// one name clears every persona entry sharing it; re-add the surviving
/// identities afterwards when that is not what was meant.
pub fn remove(ws: &Workspace, jp_term: &str) -> std::io::Result<()> {
    let key = normalize(jp_term);
    let mut terms = load(ws);
    let before = terms.len();
    terms.retain(|t| normalize(&t.jp_term) != key);
    if terms.len() == before {
        return Ok(());
    }
    save_all(ws, terms)
}

/// Query terms by case-insensitive substring `query` (jp_term/translated_term/romaji/
/// gloss/policy) and optional exact `category` / `policy` / protected-only flag,
/// capped at `limit` (0 means no cap).
pub fn get(
    ws: &Workspace,
    query: Option<&str>,
    category: Option<&str>,
    policy: Option<TermPolicy>,
    protected_only: bool,
    limit: usize,
) -> Vec<GlossaryTerm> {
    let terms = load(ws);
    let q = query
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let cat = category
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    let mut out: Vec<GlossaryTerm> = terms
        .into_iter()
        .filter(|t| !protected_only || blocks_automatic_update(t))
        .filter(|t| policy.is_none_or(|want| effective_policy(t) == want))
        .filter(|t| match &cat {
            Some(want) => t
                .category
                .as_deref()
                .map(|c| c.trim().to_lowercase())
                .map(|c| c == *want)
                .unwrap_or(false),
            None => true,
        })
        .filter(|t| match &q {
            Some(needle) => term_matches(t, needle),
            None => true,
        })
        .collect();

    if limit > 0 && out.len() > limit {
        out.truncate(limit);
    }
    out
}

/// Render the human-readable Markdown body for GLOSSARY.md.
pub fn render_table(terms: &[GlossaryTerm]) -> String {
    let mut s = String::new();
    s.push_str("# คลังคำศัพท์ / Glossary\n\n");

    if terms.is_empty() {
        s.push_str("_ยังไม่มีคำศัพท์ที่บันทึกไว้ — เพิ่มได้ผ่านเครื่องมือของ Orchestrator หรือหน้าจอ Lexicon_\n");
        return s;
    }

    s.push_str(
        "| 日本語 | เป้าหมาย / Target | Romaji | หมวด | นโยบาย | ห้ามแปล | ห้ามใช้ | บทแรก | บริบท/คำอธิบาย |\n",
    );
    s.push_str(
        "|--------|-----|--------|------|--------|---------|---------|-------|----------------|\n",
    );
    for t in terms {
        let dnt = match t.do_not_translate {
            Some(true) => "✓",
            _ => "—",
        };
        let forbidden = forbidden_renderings(t).join(", ");
        let notes = [t.context_rule.as_deref(), t.gloss.as_deref()]
            .into_iter()
            .flatten()
            .filter(|v| !v.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&t.jp_term),
            cell(&t.translated_term),
            opt(&t.romaji),
            opt(&t.category),
            cell(policy_label(effective_policy(t))),
            dnt,
            cell(&forbidden),
            t.first_seen_chapter
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string()),
            cell(&notes),
        ));
    }
    s
}

/// Render the terminology-control blurb for the Translator prompt: one bullet per
/// term with explicit policy semantics (hard lock / preferred / forbidden /
/// context-dependent); empty list → "".
#[cfg(test)]
pub fn render_context_blurb(terms: &[GlossaryTerm]) -> String {
    render_context_blurb_for_language(terms, TargetLanguage::Thai)
}

pub fn render_context_blurb_for_language(
    terms: &[GlossaryTerm],
    target_language: TargetLanguage,
) -> String {
    if target_language == TargetLanguage::German {
        return render_context_blurb_german(terms);
    }
    if target_language != TargetLanguage::Thai {
        return render_context_blurb_english(terms);
    }
    if terms.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    s.push_str("คำศัพท์ที่กำหนดไว้ (อ่านนโยบายทุกข้อก่อนแปล):\n");
    s.push_str("- HARD_LOCKED: ต้องใช้คำที่กำหนดแบบตรงตัว ห้ามเปลี่ยนเอง\n");
    s.push_str("- PREFERRED: ควรใช้คำที่กำหนดเป็นค่าเริ่มต้น แต่ปรับได้เมื่อไวยากรณ์/บริบทจำเป็น\n");
    s.push_str("- FORBIDDEN: ห้ามใช้คำแปลที่ระบุไว้กับศัพท์ญี่ปุ่นนี้\n");
    s.push_str("- CONTEXT_DEPENDENT: เลือกคำตามกฎบริบทที่ระบุ\n");
    for t in terms {
        let jp = t.jp_term.trim();
        let translated = prompt_translated_rendering(t);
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
                if forbidden.is_empty() {
                    s.push_str(" | ห้ามใช้คำแปลที่ระบุในหมายเหตุ");
                } else {
                    s.push_str(" | ห้ามใช้: ");
                    s.push_str(&forbidden.join(", "));
                }
            }
            _ => {
                s.push_str(" → ");
                s.push_str(if translated.is_empty() {
                    "—"
                } else {
                    translated
                });
            }
        }
        if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
            s.push_str(&format!(" [{}]", cat.trim()));
        }
        if matches!(t.do_not_translate, Some(true)) {
            s.push_str(" [ห้ามแปล/คงคำเดิม]");
        }
        if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
            s.push_str(&format!(" [กฎบริบท: {}]", rule.trim()));
        }
        if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
            s.push_str(&format!(" [หมายเหตุ: {}]", gloss.trim()));
        }
        s.push('\n');
    }
    s
}

fn render_context_blurb_english(terms: &[GlossaryTerm]) -> String {
    if terms.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "Controlled terminology. Legacy `translated_term`/`forbidden_translations` fields contain English target renderings in this run:\n\
         - HARD_LOCKED: use the saved form exactly.\n\
         - PREFERRED: use the saved form by default; adjust only when English grammar genuinely requires it.\n\
         - FORBIDDEN: never use the listed rendering for this Japanese term.\n\
         - CONTEXT_DEPENDENT: follow the saved context rule.\n",
    );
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
                if forbidden.is_empty() {
                    s.push_str(" | avoid the rendering described in the note");
                } else {
                    s.push_str(" | forbidden: ");
                    s.push_str(&forbidden.join(", "));
                }
            }
            _ => {
                s.push_str(" → ");
                let target = t.translated_term.trim();
                s.push_str(if target.is_empty() { "—" } else { target });
            }
        }
        if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
            s.push_str(&format!(" [{}]", cat.trim()));
        }
        if matches!(t.do_not_translate, Some(true)) {
            s.push_str(" [retain exactly]");
        }
        if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
            s.push_str(&format!(" [context rule: {}]", rule.trim()));
        }
        if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
            s.push_str(&format!(" [note: {}]", gloss.trim()));
        }
        s.push('\n');
    }
    s
}

/// German twin of [`render_context_blurb_english`]: same row contract, German
/// wording — locked rows are canonical, context-dependent rows follow their rule.
fn render_context_blurb_german(terms: &[GlossaryTerm]) -> String {
    if terms.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "Festgelegte Begriffe. Die Felder `translated_term`/`forbidden_translations` enthalten in diesem Durchgang deutsche Zielformen:\n\
         - HARD_LOCKED: die gespeicherte Form exakt verwenden.\n\
         - PREFERRED: die gespeicherte Form als Standard verwenden; nur anpassen, wenn die deutsche Grammatik es wirklich verlangt.\n\
         - FORBIDDEN: die gelistete Wiedergabe für diesen japanischen Begriff nie verwenden.\n\
         - CONTEXT_DEPENDENT: der gespeicherten Kontextregel folgen.\n",
    );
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
                if forbidden.is_empty() {
                    s.push_str(" | die in der Anmerkung beschriebene Wiedergabe meiden");
                } else {
                    s.push_str(" | verboten: ");
                    s.push_str(&forbidden.join(", "));
                }
            }
            _ => {
                s.push_str(" → ");
                let target = t.translated_term.trim();
                s.push_str(if target.is_empty() { "—" } else { target });
            }
        }
        if let Some(cat) = t.category.as_deref().filter(|c| !c.trim().is_empty()) {
            s.push_str(&format!(" [{}]", cat.trim()));
        }
        if matches!(t.do_not_translate, Some(true)) {
            s.push_str(" [exakt beibehalten]");
        }
        if let Some(rule) = t.context_rule.as_deref().filter(|r| !r.trim().is_empty()) {
            s.push_str(&format!(" [Kontextregel: {}]", rule.trim()));
        }
        if let Some(gloss) = t.gloss.as_deref().filter(|g| !g.trim().is_empty()) {
            s.push_str(&format!(" [Anmerkung: {}]", gloss.trim()));
        }
        s.push('\n');
    }
    s
}

fn merge_into(target: &mut GlossaryTerm, incoming: GlossaryTerm) {
    if !incoming.jp_term.trim().is_empty() {
        target.jp_term = incoming.jp_term;
    }
    if !incoming.translated_term.trim().is_empty() {
        target.translated_term = incoming.translated_term;
    }
    merge_opt(&mut target.romaji, incoming.romaji);
    merge_opt(&mut target.category, incoming.category);
    merge_opt(&mut target.gloss, incoming.gloss);
    if incoming.policy.is_some() {
        target.policy = incoming.policy;
    }
    if !incoming.forbidden_translations.is_empty() {
        target.forbidden_translations = normalized_list(incoming.forbidden_translations);
    }
    merge_opt(&mut target.context_rule, incoming.context_rule);
    if incoming.protected.is_some() {
        target.protected = incoming.protected;
    }
    if incoming.do_not_translate.is_some() {
        target.do_not_translate = incoming.do_not_translate;
    }
    if incoming.first_seen_chapter.is_some() {
        target.first_seen_chapter = match (target.first_seen_chapter, incoming.first_seen_chapter) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, b) => b,
            (a, None) => a,
        };
    }
}

fn normalize_term_controls(t: &mut GlossaryTerm) {
    t.forbidden_translations = normalized_list(std::mem::take(&mut t.forbidden_translations));
    if let Some(policy) = t.policy
        && matches!(
            policy,
            TermPolicy::HardLocked | TermPolicy::Forbidden | TermPolicy::ContextDependent
        )
        && t.protected.is_none()
    {
        t.protected = Some(true);
    }
    if is_uncontrolled_preferred(t) {
        t.translated_term = prompt_translated_rendering(t).to_string();
    }
}

fn prompt_translated_rendering(t: &GlossaryTerm) -> &str {
    let translated = t.translated_term.trim();
    if is_uncontrolled_preferred(t) {
        strip_trailing_parenthetical_gloss(translated)
    } else {
        translated
    }
}

fn is_uncontrolled_preferred(t: &GlossaryTerm) -> bool {
    matches!(effective_policy(t), TermPolicy::Preferred)
        && !matches!(t.protected, Some(true))
        && !matches!(t.do_not_translate, Some(true))
}

fn strip_trailing_parenthetical_gloss(value: &str) -> &str {
    let mut rendered = value.trim();
    loop {
        let (open, close) = if rendered.ends_with(')') {
            ('(', ')')
        } else if rendered.ends_with('）') {
            ('（', '）')
        } else {
            return rendered;
        };
        let close_idx = rendered.len() - close.len_utf8();
        let Some(open_idx) = rendered[..close_idx].rfind(open) else {
            return rendered;
        };
        let base = rendered[..open_idx].trim_end();
        let gloss = rendered[open_idx + open.len_utf8()..close_idx].trim();
        if base.is_empty()
            || gloss.is_empty()
            || gloss.contains('\n')
            || gloss.chars().count() > 64
            || !base.chars().any(is_thai_char)
        {
            return rendered;
        }
        rendered = base;
    }
}

fn is_thai_char(ch: char) -> bool {
    matches!(ch as u32, 0x0E00..=0x0E7F)
}

fn normalized_list(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let v = value.trim();
        if !v.is_empty() && !out.iter().any(|existing| existing == v) {
            out.push(v.to_string());
        }
    }
    out
}

/// Effective policy for an entry. Legacy rows without `policy` but with
/// `protected=true` are treated as hard locks for backwards compatibility.
pub fn effective_policy(t: &GlossaryTerm) -> TermPolicy {
    t.policy.unwrap_or({
        if matches!(t.protected, Some(true)) {
            TermPolicy::HardLocked
        } else {
            TermPolicy::Preferred
        }
    })
}

/// True when an automatic Orchestrator upsert must not rewrite the term. Hard
/// locks, forbidden/context-dependent rules, and explicit legacy `protected=true`
/// rows are all human controls.
pub fn blocks_automatic_update(t: &GlossaryTerm) -> bool {
    matches!(t.protected, Some(true))
        || matches!(
            effective_policy(t),
            TermPolicy::HardLocked | TermPolicy::Forbidden | TermPolicy::ContextDependent
        )
}

/// Forbidden Thai renderings for this term. For a `forbidden` policy, `translated_term`
/// itself is also interpreted as a forbidden rendering.
pub fn forbidden_renderings(t: &GlossaryTerm) -> Vec<String> {
    let mut out = Vec::new();
    if matches!(effective_policy(t), TermPolicy::Forbidden) && !t.translated_term.trim().is_empty()
    {
        out.push(t.translated_term.trim().to_string());
    }
    for value in &t.forbidden_translations {
        let v = value.trim();
        if !v.is_empty() && !out.iter().any(|existing| existing == v) {
            out.push(v.to_string());
        }
    }
    out
}

pub fn policy_label(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "hard locked",
        TermPolicy::Preferred => "preferred",
        TermPolicy::Forbidden => "forbidden",
        TermPolicy::ContextDependent => "context dependent",
    }
}

fn policy_prompt_label(policy: TermPolicy) -> &'static str {
    match policy {
        TermPolicy::HardLocked => "HARD_LOCKED",
        TermPolicy::Preferred => "PREFERRED",
        TermPolicy::Forbidden => "FORBIDDEN",
        TermPolicy::ContextDependent => "CONTEXT_DEPENDENT",
    }
}

fn controlled_conflict(existing: &GlossaryTerm, incoming: &GlossaryTerm) -> bool {
    let incoming_translation = incoming.translated_term.trim();
    if let Some(incoming_policy) = incoming.policy
        && incoming_policy != effective_policy(existing)
    {
        return true;
    }

    match effective_policy(existing) {
        TermPolicy::HardLocked => {
            if !incoming_translation.is_empty()
                && incoming_translation != existing.translated_term.trim()
            {
                return true;
            }
            if let Some(incoming_dnt) = incoming.do_not_translate
                && incoming_dnt != existing.do_not_translate.unwrap_or(false)
            {
                return true;
            }
            false
        }
        TermPolicy::Forbidden => {
            !incoming_translation.is_empty()
                && forbidden_renderings(existing)
                    .iter()
                    .any(|forbidden| forbidden == incoming_translation)
        }
        TermPolicy::ContextDependent => {
            !incoming_translation.is_empty()
                && !existing.translated_term.trim().is_empty()
                && incoming_translation != existing.translated_term.trim()
        }
        TermPolicy::Preferred => {
            matches!(existing.protected, Some(true))
                && !incoming_translation.is_empty()
                && incoming_translation != existing.translated_term.trim()
        }
    }
}

fn merge_opt(slot: &mut Option<String>, incoming: Option<String>) {
    if let Some(v) = incoming
        && !v.trim().is_empty()
    {
        *slot = Some(v);
    }
}

/// Normalize a jp_term for keying: lowercase, U+2019 folding, separator
/// folding, genitive + plural-`s` stripping. Guards the metadata loop where the
/// Orchestrator writes the same term in slightly different surface forms
/// ("Nighthawk" vs "nighthawks", "Klein's" vs "Klein", "night-hawk" vs
/// "night hawk").
fn normalize(s: &str) -> String {
    let mut key = s.trim().to_lowercase().replace('’', "'");
    for suffix in ["'s", "’s", "'"] {
        if let Some(stem) = key.strip_suffix(suffix) {
            key = stem.to_string();
            break;
        }
    }
    // Plural -s/-es (never the -ss of "glass"): "nighthawks" -> "nighthawk",
    // "glasses" -> "glass", "churches" -> "church".
    if key.ends_with("sses") {
        key.truncate(key.len() - 2);
    } else if key.ends_with("zzes") {
        key.truncate(key.len() - 3);
    } else if ["ches", "shes", "xes", "zes"]
        .iter()
        .any(|e| key.ends_with(e))
    {
        key.truncate(key.len() - 2);
    } else if key.ends_with('s') && !key.ends_with("ss") && !key.ends_with("'") {
        key.truncate(key.len() - 1);
    }
    key.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_' | '・' | '\'' | '’'))
        .collect()
}

fn term_matches(t: &GlossaryTerm, needle: &str) -> bool {
    // Term-ish fields match in both directions (query 「聖剣エクスカリバー」 finds
    // the stored 聖剣); prose fields only forward, since a long query trivially
    // "contains" short prose fragments.
    let names = [
        t.jp_term.to_lowercase(),
        t.translated_term.to_lowercase(),
        t.romaji.as_deref().unwrap_or("").to_lowercase(),
    ];
    if names
        .iter()
        .any(|h| crate::workspace::characters::contains_either(h, needle))
    {
        return true;
    }

    let mut prose = vec![
        t.gloss.as_deref().unwrap_or("").to_lowercase(),
        t.context_rule.as_deref().unwrap_or("").to_lowercase(),
        policy_label(effective_policy(t)).to_lowercase(),
    ];
    prose.extend(t.forbidden_translations.iter().map(|v| v.to_lowercase()));
    if prose.iter().any(|h| h.contains(needle)) {
        return true;
    }

    // Reading channel: a kana query (ブレイブ) reaches the romaji field.
    let Some(reading) = crate::workspace::kana::kana_to_romaji(needle) else {
        return false;
    };
    let stored = t.romaji.as_deref().unwrap_or("").to_lowercase();
    let jp_reading = crate::workspace::kana::kana_to_romaji(&t.jp_term).unwrap_or_default();
    crate::workspace::characters::contains_either(&stored, &reading)
        || crate::workspace::characters::contains_either(&jp_reading.to_lowercase(), &reading)
}

fn cell(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    trimmed.replace('|', "\\|").replace('\n', " ")
}

fn opt(s: &Option<String>) -> String {
    match s {
        Some(v) if !v.trim().is_empty() => cell(v),
        _ => "—".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "honya_glossary_{tag}_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&base).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    /// The defect `replace` exists for: `upsert` merges, so clearing a field in
    /// the edit form left the old value on disk. Deleting has to be possible.
    #[test]
    fn replace_clears_what_upsert_would_have_kept() {
        let (base, ws) = temp_ws("replace_clears");
        let seeded = GlossaryTerm {
            jp_term: "鬱ロック".into(),
            translated_term: "อุตสึร็อค".into(),
            gloss: Some("a genre".into()),
            forbidden_translations: vec!["ร็อคเศร้า".into()],
            ..GlossaryTerm::default()
        };
        upsert(&ws, seeded.clone()).unwrap();

        // Merging leaves both behind, however empty the incoming entry is.
        let cleared = GlossaryTerm {
            gloss: None,
            forbidden_translations: Vec::new(),
            ..seeded.clone()
        };
        upsert(&ws, cleared.clone()).unwrap();
        let kept = &load(&ws)[0];
        assert_eq!(kept.gloss.as_deref(), Some("a genre"));
        assert_eq!(kept.forbidden_translations.len(), 1);

        // Replacing means it.
        replace(&ws, cleared).unwrap();
        let after = &load(&ws)[0];
        assert_eq!(after.gloss, None, "a cleared gloss must actually clear");
        assert!(after.forbidden_translations.is_empty());
        assert_eq!(after.translated_term, "อุตสึร็อค", "the rest survives");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The metadata-loop guard: the Orchestrator writing the same term three
    /// times in slightly different surface forms must update one entry, not
    /// insert three.
    #[test]
    fn upsert_dedupes_case_genitive_plural_and_separators() {
        let (base, ws) = temp_ws("upsert_dedup");
        let entry = |jp: &str| GlossaryTerm {
            jp_term: jp.into(),
            translated_term: "Nachtschwinge".into(),
            ..GlossaryTerm::default()
        };
        for form in [
            "Nighthawk",
            "nighthawks",
            "Night-Hawk",
            "night hawk",
            "NIGHTHAWK",
        ] {
            upsert(&ws, entry(form)).unwrap();
        }
        let terms = load(&ws);
        assert_eq!(terms.len(), 1, "surface variants must merge: {terms:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    fn term(
        translated_term: &str,
        policy: Option<TermPolicy>,
        protected: Option<bool>,
    ) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: "鬱ロック".to_string(),
            translated_term: translated_term.to_string(),
            romaji: Some("Utsu-rokku".to_string()),
            category: Some("concept".to_string()),
            gloss: None,
            policy,
            forbidden_translations: Vec::new(),
            context_rule: None,
            protected,
            do_not_translate: None,
            first_seen_chapter: None,
        }
    }

    #[test]
    fn generated_preferred_term_drops_trailing_original_gloss() {
        let mut generated = term("อุตสึร็อก (Utsu-Rock)", None, None);

        normalize_term_controls(&mut generated);

        assert_eq!(generated.translated_term, "อุตสึร็อก");
    }

    #[test]
    fn legacy_glossary_block_loads_then_rewrites_neutral_keys() {
        let (base, ws) = temp_ws("legacy_block");
        std::fs::write(
            ws.glossary_md(),
            r#"# Glossary

<!-- honya:data
{"terms":[{"jp_term":"魔法","thai_term":"เวทมนตร์","forbidden_thai":["มายากล"]}]}
honya:data -->
"#,
        )
        .unwrap();

        let loaded = load(&ws);
        assert_eq!(loaded[0].translated_term, "เวทมนตร์");
        assert_eq!(loaded[0].forbidden_translations, ["มายากล"]);
        upsert(&ws, loaded[0].clone()).unwrap();

        let rewritten = std::fs::read_to_string(ws.glossary_md()).unwrap();
        assert!(rewritten.contains("\"translated_term\""));
        assert!(rewritten.contains("\"forbidden_translations\""));
        assert!(!rewritten.contains("\"thai_term\""));
        assert!(!rewritten.contains("\"forbidden_thai\""));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_preferred_gloss_is_not_injected_as_story_rendering() {
        let legacy = term("อุตสึร็อก (Utsu-Rock)", Some(TermPolicy::Preferred), None);

        let context = render_context_blurb(&[legacy]);

        assert!(context.contains("PREFERRED | 鬱ロック (Utsu-rokku) → อุตสึร็อก [concept]"));
        assert!(!context.contains("→ อุตสึร็อก (Utsu-Rock)"));
    }

    #[test]
    fn controlled_exact_term_keeps_parenthetical_rendering() {
        let mut locked = term("อุตสึร็อก (Utsu-Rock)", Some(TermPolicy::HardLocked), None);

        normalize_term_controls(&mut locked);

        assert_eq!(locked.translated_term, "อุตสึร็อก (Utsu-Rock)");
        assert!(render_context_blurb(&[locked]).contains("→ อุตสึร็อก (Utsu-Rock)"));
    }

    #[test]
    fn german_blurb_uses_german_wording_with_hard_locked_row() {
        let locked = term("Elena Marsh", Some(TermPolicy::HardLocked), Some(true));

        let blurb = render_context_blurb_for_language(&[locked], TargetLanguage::German);

        assert!(blurb.contains("Festgelegte Begriffe"));
        assert!(blurb.contains("HARD_LOCKED | 鬱ロック"));
        assert!(blurb.contains("→ Elena Marsh"));
        assert!(!blurb.contains("Controlled terminology"));
        assert!(!blurb.contains("use the saved form exactly"));
    }

    #[test]
    fn german_blurb_empty_stays_empty() {
        assert!(render_context_blurb_for_language(&[], TargetLanguage::German).is_empty());
    }

    fn person_term(jp: &str, translated: &str, persona: &str) -> GlossaryTerm {
        GlossaryTerm {
            jp_term: jp.into(),
            translated_term: translated.into(),
            category: Some(persona.into()),
            ..GlossaryTerm::default()
        }
    }

    /// TEIL 2: one source name shared by two identities keeps two entries and
    /// neither register/description overwrites the other — on both the manual
    /// (force) and the automatic path.
    #[test]
    fn compound_key_separates_personas_sharing_one_source() {
        let (base, ws) = temp_ws("compound_persona");
        upsert(&ws, person_term("愚者", "Der Narr", "Klein Moretti")).unwrap();
        upsert(&ws, person_term("愚者", "Der Tor", "Gehrman Sparrow")).unwrap();

        let terms = load(&ws);
        assert_eq!(terms.len(), 2, "same source, different persona: {terms:?}");
        let klein = terms
            .iter()
            .find(|t| t.category.as_deref() == Some("Klein Moretti"))
            .expect("klein entry survives");
        assert_eq!(klein.translated_term, "Der Narr");
        let gehrman = terms
            .iter()
            .find(|t| t.category.as_deref() == Some("Gehrman Sparrow"))
            .expect("gehrman entry survives");
        assert_eq!(gehrman.translated_term, "Der Tor");

        // Automatic path must not merge them either.
        let outcome = upsert_from_orchestrator(
            &ws,
            person_term("愚者", "Der Narr (Anwärter)", "Klein Moretti"),
        )
        .unwrap();
        assert!(
            matches!(
                outcome,
                GlossaryUpsertOutcome::Protected { conflict: true, .. }
            ),
            "renaming an established persona target needs force: {outcome:?}"
        );
        let terms = load(&ws);
        assert_eq!(terms.len(), 2, "conflict keeps both entries: {terms:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// TEIL 2: overwriting an established German target without force is
    /// refused, the entry is kept, and the attempt lands in the sidecar.
    #[test]
    fn conflict_guard_keeps_established_target_and_logs() {
        let (base, ws) = temp_ws("conflict_overwrite");
        upsert(&ws, person_term("愚者", "Der Narr", "Klein Moretti")).unwrap();

        let outcome = upsert_from_orchestrator(
            &ws,
            person_term("愚者", "Der Seher", "Klein Moretti"),
        )
        .unwrap();
        let existing = match outcome {
            GlossaryUpsertOutcome::Protected {
                existing,
                conflict: true,
            } => existing,
            other => panic!("expected blocked conflict, got {other:?}"),
        };
        assert_eq!(existing.translated_term, "Der Narr");

        let terms = load(&ws);
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].translated_term, "Der Narr", "established wins");

        let logged = conflicts(&ws);
        assert_eq!(logged.len(), 1, "one conflict logged: {logged:?}");
        assert_eq!(logged[0].kind, GlossaryConflictKind::TargetOverwrite);
        assert_eq!(logged[0].established, "Der Narr");
        assert_eq!(logged[0].attempted, "Der Seher");
        assert!(conflicts_path(&ws).exists(), "sidecar file written");

        // Explicit force renames (human/coherence override path).
        let forced = upsert_with_options(
            &ws,
            person_term("愚者", "Der Seher", "Klein Moretti"),
            true,
        )
        .unwrap();
        assert!(
            matches!(forced, GlossaryUpsertOutcome::Updated),
            "force overwrites: {forced:?}"
        );
        assert_eq!(load(&ws)[0].translated_term, "Der Seher");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// TEIL 2: a new source name may not steal the German name of a different
    /// figure/faction; the insert is blocked and logged.
    #[test]
    fn conflict_guard_blocks_new_source_stealing_german_name() {
        let (base, ws) = temp_ws("conflict_collision");
        upsert(&ws, person_term("シャーロック", "Sherlock Moriarty", "Moriarty")).unwrap();

        let outcome = upsert_from_orchestrator(
            &ws,
            person_term("探偵", "Sherlock Moriarty", "Detective"),
        )
        .unwrap();
        match outcome {
            GlossaryUpsertOutcome::Protected {
                conflict: true, ..
            } => {}
            other => panic!("expected TargetCollision, got {other:?}"),
        }

        let terms = load(&ws);
        assert_eq!(terms.len(), 1, "thief insert blocked: {terms:?}");
        assert_eq!(terms[0].jp_term, "シャーロック");
        assert_eq!(conflicts(&ws).len(), 1);
        assert_eq!(conflicts(&ws)[0].kind, GlossaryConflictKind::TargetCollision);

        // Same German name on the SAME compound key is an update path, and a
        // genuinely new name still inserts.
        let fresh = upsert_from_orchestrator(&ws, person_term("怪盗", "Der Phantomdieb", "Detective")).unwrap();
        assert!(
            matches!(fresh, GlossaryUpsertOutcome::Inserted),
            "unrelated name still inserts: {fresh:?}"
        );
        assert_eq!(load(&ws).len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }
}
