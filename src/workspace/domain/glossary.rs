//! Read/upsert/render GLOSSARY.md. Data block is `{"terms": [GlossaryTerm,...]}`,
//! keyed on the compound (normalized `jp_term`, normalized `category`) so one
//! source name used by different personas/identities keeps separate entries.
//! `render_context_blurb` builds the terminology-control list injected into the
//! Translator prompt.

use serde::{Deserialize, Serialize};

use super::{cell, lexicon_lock, opt_cell as opt};
use crate::model::{GlossaryTerm, TargetLanguage, TermPolicy, artifact_labels_for};
use crate::workspace::Workspace;
use crate::workspace::io::data_block;

/// Curator write-guard: the lore Curator's automatic glossary path. Only
/// addition: protected/controlled rows still refuse automatic writes.
#[path = "glossary/curator_guard.rs"]
pub mod curator_guard;
#[path = "glossary/memory.rs"]
mod memory;
#[path = "glossary/morphology.rs"]
pub mod morphology;
#[path = "glossary/render.rs"]
pub mod render;
pub use morphology::{
    german_rendering_present, parse_context_rule_branches, triggered_context_renderings,
};
pub use render::render_context_blurb_for_language;

/// On-disk JSON payload wrapper for GLOSSARY.md.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct GlossaryBlock {
    #[serde(default)]
    terms: Vec<GlossaryTerm>,
}

/// Load all glossary terms (empty vec when absent/empty).
pub fn load(ws: &Workspace) -> Vec<GlossaryTerm> {
    let mut block: GlossaryBlock = data_block::read_data_block(&ws.glossary_md());
    for term in &mut block.terms {
        memory::normalize_loaded(term);
    }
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
        existing: Box<GlossaryTerm>,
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

pub fn conflicts(ws: &Workspace) -> Vec<GlossaryConflict> {
    data_block::read_json_or_default(&conflicts_path(ws))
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
    // Best-effort logging: a failed append never fails the upsert itself.
    let _ = data_block::atomic_write_json(&conflicts_path(ws), &logged);
}

/// Canonical category for keying: trimmed/lowercased, known free-form
/// aliases mapped to the closed schema enum (`skill|place|org|item|title|
/// concept|sfx|other`), everything else normalized like a source form so
/// distinct personas (`Klein Moretti` vs `Gehrman Sparrow`) stay distinct.
/// `None`/blank stays empty — an empty category is *unknown*, not a
/// category of its own; [`upsert_inner`] treats it as a wildcard side.
fn normalize_category(category: Option<&str>) -> String {
    let raw = category.unwrap_or("").trim().to_lowercase();
    if raw.is_empty() {
        return String::new();
    }
    let collapsed = raw
        .split([' ', '-', '_', '\t'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let canonical = match collapsed.as_str() {
        "item" | "items" | "object" | "objects" | "weapon" | "weapons" | "artifact"
        | "artifacts" | "artefact" | "artefacts" | "equipment" | "prop" | "props" => Some("item"),
        "place" | "places" | "location" | "locations" | "place name" | "setting" | "settings" => {
            Some("place")
        }
        "org" | "orgs" | "organization" | "organizations" | "organisation" | "organisations"
        | "faction" | "factions" | "group" | "groups" => Some("org"),
        "skill" | "skills" | "ability" | "abilities" | "technique" | "techniques" | "spell"
        | "spells" | "magic" | "power" | "powers" => Some("skill"),
        "title" | "titles" | "epithet" | "epithets" | "honorific" | "honorifics" => Some("title"),
        "concept" | "concepts" | "term" | "terms" => Some("concept"),
        "sfx" | "sound effect" | "sound effects" | "onomatopoeia" => Some("sfx"),
        "other" | "others" | "misc" | "miscellaneous" | "general" | "unknown" => Some("other"),
        _ => None,
    };
    canonical.map_or_else(|| normalize(&collapsed), str::to_string)
}

/// Compound identity of a term: normalized source plus normalized persona or
/// category. Separate entries for e.g. Klein Moretti / Der Narr / Sherlock
/// Moriarty / Gehrman Sparrow never overwrite each other's register or German
/// name, even when they share one source form. Normalization reuses the same
/// [`normalize`] the file already uses for source matching.
fn compound_key(t: &GlossaryTerm) -> (String, String) {
    (
        normalize(&t.jp_term),
        normalize_category(t.category.as_deref()),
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
    // Serialize the whole load→modify→save cycle per GLOSSARY.md: parallel
    // chapter tasks must not lose each other's terms (B4). Sync IO only —
    // the guard never spans an `.await`; see `lexicon_lock`.
    let lock = lexicon_lock::lock_for(&ws.glossary_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    normalize_term_controls(&mut t);
    memory::prepare_incoming(&mut t, ws);
    let key = compound_key(&t);
    let mut terms = load(ws);
    let outcome;

    if let Some(existing) = terms.iter_mut().find(|e| compound_key(e) == key) {
        if respect_protection && blocks_automatic_update(existing) {
            let conflict = controlled_conflict(existing, &t);
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: Box::new(existing.clone()),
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
                existing: Box::new(existing.clone()),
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
            && let Some(existing) = terms
                .iter()
                .find(|e| normalize(&e.jp_term) == key.0 && blocks_automatic_update(e))
        {
            let conflict = controlled_conflict(existing, &t);
            return Ok(GlossaryUpsertOutcome::Protected {
                existing: Box::new(existing.clone()),
                conflict,
            });
        }
        // Cross-category duplicate guard: an empty category is unknown, not
        // a persona of its own. When either side has none, a same-source
        // entry is the same identity for automatic writes — a different
        // German target is a logged TargetOverwrite, the same target merges
        // instead of inserting a parallel row. Two distinct non-empty
        // categories keep their persona split untouched.
        if respect_protection {
            let incoming_unknown_category = key.1.is_empty();
            let same_identity = |e: &GlossaryTerm| {
                normalize(&e.jp_term) == key.0
                    && (incoming_unknown_category
                        || normalize_category(e.category.as_deref()).is_empty())
            };
            let attempted_target = normalize(&t.translated_term);
            let same_target_idx = terms.iter().position(|e| {
                same_identity(e) && normalize(&e.translated_term) == attempted_target
            });
            if let Some(idx) = same_target_idx {
                merge_into(&mut terms[idx], t);
                save_all(ws, terms)?;
                return Ok(GlossaryUpsertOutcome::Updated);
            }
            if let Some(idx) = terms.iter().position(same_identity) {
                if terms[idx].translated_term.trim().is_empty() {
                    merge_into(&mut terms[idx], t);
                    save_all(ws, terms)?;
                    return Ok(GlossaryUpsertOutcome::Updated);
                }
                log_conflict(
                    ws,
                    &GlossaryConflict {
                        at_unix: now_unix(),
                        kind: GlossaryConflictKind::TargetOverwrite,
                        jp_term: terms[idx].jp_term.clone(),
                        category: terms[idx].category.clone(),
                        established: terms[idx].translated_term.clone(),
                        attempted: t.translated_term.clone(),
                    },
                );
                return Ok(GlossaryUpsertOutcome::Protected {
                    existing: Box::new(terms[idx].clone()),
                    conflict: true,
                });
            }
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
                existing: Box::new(colliding.clone()),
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
    for term in &mut terms {
        memory::ensure_id(term);
    }
    // Stable order: category then jp_term.
    terms.sort_by(|a, b| {
        let ca = a.category.as_deref().unwrap_or("");
        let cb = b.category.as_deref().unwrap_or("");
        ca.cmp(cb).then_with(|| a.jp_term.cmp(&b.jp_term))
    });
    let body = render_table_for_language(&terms, ws.target_language());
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
    memory::ensure_id(&mut t);
    memory::confirm(&mut t);
    let lock = lexicon_lock::lock_for(&ws.glossary_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let key = compound_key(&t);
    let mut terms = load(ws);
    match terms.iter().position(|e| compound_key(e) == key) {
        Some(i) => terms[i] = t,
        None => terms.push(t),
    }
    save_all(ws, terms)
}

/// Replace the whole stored term list outright (human grid edit: the
/// caller already merged deletions/insertions against a fresh load).
/// Same per-term normalization/confirmation as [`replace`], one locked
/// load→save cycle; the stored order is decided by [`save_all`].
pub fn replace_all(ws: &Workspace, mut terms: Vec<GlossaryTerm>) -> std::io::Result<()> {
    let lock = lexicon_lock::lock_for(&ws.glossary_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    for term in &mut terms {
        normalize_term_controls(term);
        memory::ensure_id(term);
        memory::confirm(term);
    }
    save_all(ws, terms)
}

/// Remove the term(s) whose normalized `jp_term` matches. No-op if absent.
/// Source-level on purpose: the callers pass a bare source string, so deleting
/// one name clears every persona entry sharing it; re-add the surviving
/// identities afterwards when that is not what was meant.
pub fn remove(ws: &Workspace, jp_term: &str) -> std::io::Result<()> {
    let key = normalize(jp_term);
    let lock = lexicon_lock::lock_for(&ws.glossary_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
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
        .map(|s| normalize_category(Some(s)))
        .filter(|s| !s.is_empty());

    let mut out: Vec<GlossaryTerm> = terms
        .into_iter()
        .filter(|t| !protected_only || blocks_automatic_update(t))
        .filter(|t| policy.is_none_or(|want| effective_policy(t) == want))
        .filter(|t| match &cat {
            Some(want) => normalize_category(t.category.as_deref()) == *want,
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

/// Render the human-readable Markdown body for GLOSSARY.md in the
/// project's target language (W3: profile artifact labels).
pub fn render_table_for_language(
    terms: &[GlossaryTerm],
    target_language: TargetLanguage,
) -> String {
    let labels = artifact_labels_for(target_language.code());
    let mut s = String::new();
    s.push_str(&format!("# {}\n\n", labels.glossary_title));

    if terms.is_empty() {
        s.push_str(&format!("_{}_\n", labels.glossary_empty));
        return s;
    }

    s.push_str(labels.glossary_header);
    s.push('\n');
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

/// Legacy Thai rendering (byte-identical to the pre-W3 `render_table`):
/// kept for bare workspaces without a PROJECT.md and existing callers.
pub fn render_table(terms: &[GlossaryTerm]) -> String {
    render_table_for_language(terms, TargetLanguage::Thai)
}

/// Cap for glossary rows injected into a chunk prompt (Top-K by surface-form
/// match). The candidate pool is already surface-matched upstream and capped at
/// 80 (`MAX_GLOSSARY_IN_CTX` in pipeline); the blurb keeps the K most specific
/// matches so worst-case prompt cost stays bounded. Retune with the
/// `glossary-blurb …B→…B` log line as the speed-vs-accuracy gauge.
pub const TOP_K_GLOSSARY_BLURB: usize = 20;

/// Word character for [`term_in_chunk`] token boundaries: the same
/// alphanumeric/`_` class the audit's word scans use.
fn is_term_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Scripts written without word separation (kana/kanji, Thai) have no
/// token boundaries a boundary test could check; a substring test is the
/// only occurrence signal they have.
fn is_unsegmented_script_char(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{0e00}'..='\u{0e7f}')
}

/// Case-insensitive, token-boundary term test with English inflection
/// tolerance: the term matches when its token sequence occurs in the chunk
/// as whole tokens — the last token may also carry an `s`/`es`/`ed`/`ing`
/// ending (plus the silent-`e` drop for `ed`/`ing` on e-stems), so inflected
/// forms still match as tokens (`boxes` for `box`, `making` for `make`,
/// `walked` for `walk`). A term that occurs only as a substring inside
/// another word (`art` in `partly`) does not match: short terms otherwise
/// pull unrelated chunks into the prompt blurb and the stem guard.
/// Apostrophes and hyphens are separators on both sides, so `klein's`
/// tokenizes to the same sequence as ``klein s``.
///
/// Two rule-based exceptions keep the substring test: terms in scripts
/// written without word separation (kana/kanji, Thai — no boundary exists
/// to test) and purely punctuation/symbol terms (no tokens at all).
///
/// Single home for chunk matching: the pipeline snapshot filter and the
/// Top-K blurb re-filter both go through here (the pipeline's
/// `presync::term_in_chunk` delegates), so a term matched upstream can
/// never be dropped by a divergent plain-contains re-test downstream.
pub fn term_in_chunk(chunk_text_lower: &str, term: &str) -> bool {
    let needle = term.to_lowercase();
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    if needle.chars().any(is_unsegmented_script_char) {
        return chunk_text_lower.contains(needle);
    }
    let needle_tokens: Vec<&str> = needle
        .split(|c: char| !is_term_word_char(c))
        .filter(|t| !t.is_empty())
        .collect();
    if needle_tokens.is_empty() {
        return chunk_text_lower.contains(needle);
    }
    // Inflection variants exist only as whole last tokens, never prefixes.
    let last = needle_tokens[needle_tokens.len() - 1];
    let mut last_variants: Vec<String> = vec![last.to_string()];
    if last.is_ascii() && last.len() >= 3 {
        last_variants.push(format!("{last}s"));
        last_variants.push(format!("{last}es"));
        last_variants.push(format!("{last}ed"));
        last_variants.push(format!("{last}ing"));
        if let Some(stem) = last.strip_suffix('e') {
            last_variants.push(format!("{stem}ed"));
            last_variants.push(format!("{stem}ing"));
        }
    }
    let single = needle_tokens.len() == 1;
    let first_candidates: Vec<String> = if single {
        last_variants.clone()
    } else {
        vec![needle_tokens[0].to_string()]
    };
    // Next whole-token span at or after `from` (separators skipped).
    let next_token = |from: usize| -> Option<(usize, usize)> {
        let mut start: Option<usize> = None;
        for (i, ch) in chunk_text_lower[from..].char_indices() {
            let at = from + i;
            if is_term_word_char(ch) {
                if start.is_none() {
                    start = Some(at);
                }
            } else if let Some(s) = start {
                return Some((s, at));
            }
        }
        start.map(|s| (s, chunk_text_lower.len()))
    };
    for cand in &first_candidates {
        let mut pos = 0usize;
        while pos < chunk_text_lower.len() {
            let Some(rel) = chunk_text_lower[pos..].find(cand.as_str()) else {
                break;
            };
            let s = pos + rel;
            let e = s + cand.len();
            pos = s + chunk_text_lower[s..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
            // Left boundary: the candidate must start a token.
            if chunk_text_lower[..s]
                .chars()
                .next_back()
                .is_some_and(is_term_word_char)
            {
                continue;
            }
            if single {
                if !chunk_text_lower[e..]
                    .chars()
                    .next()
                    .is_some_and(is_term_word_char)
                {
                    return true;
                }
                continue;
            }
            // Multi-token: first token must end at a separator, then each
            // following token must equal its needle token (last: a variant).
            if chunk_text_lower[e..]
                .chars()
                .next()
                .is_some_and(is_term_word_char)
            {
                continue;
            }
            let mut cur = e;
            let mut matched = true;
            for (idx, tok) in needle_tokens.iter().enumerate().skip(1) {
                let Some((ts, te)) = next_token(cur) else {
                    matched = false;
                    break;
                };
                cur = te;
                let span = &chunk_text_lower[ts..te];
                let ok = if idx == needle_tokens.len() - 1 {
                    last_variants.iter().any(|v| v == span)
                } else {
                    span == *tok
                };
                if !ok {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
    }
    false
}

/// Blurb priority of a term's effective policy: a hard lock must reach the
/// prompt whenever its source appears (the audit enforces the locked
/// rendering), a forbidden rendering must be visible to be avoided, a
/// context rule carries explicit instructions — all before a mere
/// preferred default. Length only breaks ties within a rank.
fn policy_priority(t: &GlossaryTerm) -> u8 {
    match effective_policy(t) {
        TermPolicy::HardLocked => 0,
        TermPolicy::Forbidden => 1,
        TermPolicy::ContextDependent => 2,
        TermPolicy::Preferred => 3,
    }
}

/// Stable policy-first ordering (HardLocked/Forbidden/ContextDependent
/// before Preferred, input order kept within a rank). Callers truncating a
/// matched term list to a prompt cap must sort through here first so a cap
/// can never cut a short controlled term behind long preferred ones.
pub fn sort_terms_by_policy_priority(terms: &mut [GlossaryTerm]) {
    terms.sort_by_key(policy_priority);
}

/// Glossary rows for the prompt blurb, scoped to the Top-K surface-form
/// matches in `chunk_text`: keeps rows whose `jp_term` matches via
/// [`term_in_chunk`] (the same inflection-tolerant test the snapshot
/// matched with), policy first ([`sort_terms_by_policy_priority`] order),
/// then longest source form for specificity (stable for ties), truncated
/// to `k`. Pure filter — stored terms are never edited, Protected or
/// otherwise.
pub fn top_k_terms_for_chunk(
    terms: &[GlossaryTerm],
    chunk_text: &str,
    k: usize,
) -> Vec<GlossaryTerm> {
    let chunk_lower = chunk_text.to_lowercase();
    let mut matched: Vec<&GlossaryTerm> = terms
        .iter()
        .filter(|t| term_in_chunk(&chunk_lower, t.jp_term.trim()))
        .collect();
    matched.sort_by(|a, b| {
        policy_priority(a)
            .cmp(&policy_priority(b))
            .then_with(|| b.jp_term.chars().count().cmp(&a.jp_term.chars().count()))
    });
    matched.into_iter().take(k).cloned().collect()
}

/// Mark speculative terms derived from an older digest/bible version as
/// [`crate::model::Provenance::Veraltet`]. Returns the number of entries
/// changed; writes atomically through the existing glossary path only when
/// something actually changed.
pub fn invalidate_stale(ws: &Workspace, current_version: &str) -> std::io::Result<usize> {
    let volume = ws.volume_number();
    let lock = lexicon_lock::lock_for(&ws.glossary_md());
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut terms = load(ws);
    let mut invalidated = 0usize;
    for term in &mut terms {
        if term.memory.invalidate_if_stale(current_version, volume) {
            invalidated += 1;
        }
    }
    if invalidated > 0 {
        save_all(ws, terms)?;
    }
    Ok(invalidated)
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
        target.forbidden_translations = dedup_sorted(incoming.forbidden_translations);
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
    target.memory.merge_from(&incoming.memory);
}

fn normalize_term_controls(t: &mut GlossaryTerm) {
    t.forbidden_translations = dedup_sorted(std::mem::take(&mut t.forbidden_translations));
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

fn dedup_sorted(values: Vec<String>) -> Vec<String> {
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

#[cfg(test)]
mod tests;
