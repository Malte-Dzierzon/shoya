//! Parallel-chunk guard, span repair and German stem checks (from `pipeline.rs`; unchanged).

use super::presync::term_in_chunk;
use crate::agents::audit;
use crate::model::{Character, GlossaryTerm, TargetLanguage};
use crate::workspace::glossary;
use crate::workspace::translation::contains_review_banner;

/// Guard bounds for the parallel single-pass path.
const PARALLEL_GUARD_MIN_RATIO: f64 = 0.85;
const PARALLEL_GUARD_MAX_RATIO: f64 = 1.45;
/// The length-ratio guard only applies to chunks with enough source text to
/// judge; one-liners vary too much for a ratio to mean anything.
const PARALLEL_GUARD_RATIO_MIN_CHARS: usize = 50;

// PARALLEL-2
/// Deterministic post-pass over one translated chunk: mechanical audit rules,
/// length ratio, leftover prompt/file blocks, and address consistency. Returns
/// the failure list (empty means PASS). Never calls a model. Terms arrive
/// pre-filtered for the chunk (see the chapter snapshot): the guard itself
/// performs no file reads.
/// Verdict of the parallel guard: `errors` block (repair / needs-review),
/// `advisory` findings never block — the pool has no LLM Reviewer, so they
/// ride along in the repair prompt when a repair happens anyway and are
/// logged otherwise (same tier rationale as the serial `assess_draft`).
pub(super) struct ParallelGuardVerdict {
    pub(super) errors: Vec<String>,
    pub(super) advisory: Vec<String>,
}

pub(super) fn guard_parallel_translation(
    terms: &[GlossaryTerm],
    characters: &[Character],
    target: TargetLanguage,
    source: &str,
    translated: &str,
) -> ParallelGuardVerdict {
    let mut errors = audit::audit_translation_mechanical(target, source, translated, terms);
    if target == TargetLanguage::German {
        // The stem verdict supersedes the audit's exact-substring complaints
        // for the same terms: an inflected form must not read as a violation,
        // while a genuinely absent stem fails with the term list for repair.
        errors.retain(|e| !e.starts_with("hard-locked glossary term"));
        let missing = missing_glossary_stems(translated, terms);
        if !missing.is_empty() {
            errors.push(format!(
                "missing glossary stem(s) in translated_text (inflected forms are fine): {}; use the listed rendering(s)",
                missing.join(", ")
            ));
        }
    }
    // Canonical character names are hard here exactly as in `assess_draft`:
    // the roster pins `jp_name` to `translated_name` like a HardLocked term,
    // so a missing canonical rendering enters Guard→Repair→Re-Guard.
    errors.extend(audit::hard_character_name_findings(
        source, translated, characters,
    ));
    // Exact paragraph mapping first: one source paragraph in, one out. A
    // dropped or merged paragraph is an omission no ratio can excuse, and
    // block counting never fuzzy-matches.
    let (source_paras, translated_paras) = (
        paragraph_block_count(source),
        paragraph_block_count(translated),
    );
    if source_paras != translated_paras {
        errors.push(format!(
            "paragraph count {translated_paras} != source {source_paras}: translate every paragraph exactly once, no merging, no splitting"
        ));
    }
    for marker in ["<!-- honya:", "REVIEWER_FEEDBACK", "SOURCE_WINDOW"] {
        if translated.contains(marker) {
            errors.push(format!(
                "remove leftover block `{marker}` from translated_text"
            ));
        }
    }
    if contains_review_banner(translated) {
        errors.push("remove leftover review banner from translated_text".to_string());
    }
    if target == TargetLanguage::German && german_address_mix(translated) {
        errors.push(
            "mixed formal/informal address (Sie vs du): pick one for the whole chunk".to_string(),
        );
    }
    // Fuzzy length ratio runs last: a chunk with an exact shape match is
    // never failed by approximate bounds alone.
    if source.chars().count() >= PARALLEL_GUARD_RATIO_MIN_CHARS {
        let ratio = translated.chars().count().max(1) as f64 / source.chars().count().max(1) as f64;
        if !(PARALLEL_GUARD_MIN_RATIO..=PARALLEL_GUARD_MAX_RATIO).contains(&ratio) {
            errors.push(format!(
                "length ratio {ratio:.2} outside 0.85-1.45: translate fully, no summary, no padding"
            ));
        }
    }
    // Advisory tier: alias/address forms (confidence-graded; speaker/context
    // decides) and Preferred/ContextDependent deviations. For German the DE
    // stem guard above is already the hard superset for Preferred terms, so
    // the advisory copy would only duplicate it.
    let mut advisory = audit::advisory_findings_with_references_mechanical(
        target,
        source,
        translated,
        characters,
        Vec::new(),
    );
    if target != TargetLanguage::German {
        advisory.extend(audit::preferred_term_findings(
            target, source, translated, terms,
        ));
    }
    ParallelGuardVerdict { errors, advisory }
}

/// Blank-line paragraph blocks in a chunk; a lone trailing newline is not a
/// paragraph. Exact by construction — the guard's first check.
pub(super) fn paragraph_block_count(text: &str) -> usize {
    let mut count = 0;
    let mut in_block = false;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            in_block = false;
        } else if !in_block {
            count += 1;
            in_block = true;
        }
    }
    count
}

/// Blank-line paragraph blocks as slices (same splitting as
/// `paragraph_block_count`, trimmed and non-empty).
pub(super) fn paragraph_blocks(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if let Some(s) = start.take() {
                let block = text[s..offset].trim();
                if !block.is_empty() {
                    blocks.push(block);
                }
            }
        } else if start.is_none() {
            start = Some(offset);
        }
        offset += line.len() + 1;
    }
    if let Some(s) = start {
        let block = text[s..].trim();
        if !block.is_empty() {
            blocks.push(block);
        }
    }
    blocks.retain(|b| !b.is_empty());
    blocks
}

/// Every `` `literal` `` span in a guard error string, without the backticks.
fn backtick_literals(s: &str) -> Vec<&str> {
    let mut lits = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        match after.find('`') {
            Some(close) => {
                lits.push(&after[..close]);
                rest = &after[close + 1..];
            }
            None => break,
        }
    }
    lits
}

/// Delimiter literals behind the backtick-less "remove prompt delimiter
/// text" audit error (see `audit_translation_mechanical`).
const PROMPT_DELIMITERS: &[&str] = &[
    "<<SOURCE_JP>>",
    "<<END_SOURCE_JP>>",
    "<<TRANSLATION_TARGET>>",
    "<<TRANSLATION_TH>>",
    "<<TRANSLATION_EN>>",
    "<<TRANSLATION_DE>>",
    "<<REFERENCE",
    "<<CONTINUITY",
    "<<REVIEWER_FEEDBACK",
];

/// Errors that name a SOURCE surface whose required rendering is absent
/// from the draft: hard-locked glossary terms and canonical character
/// surfaces. Their first backtick literal is source-side; the rendering
/// literal is missing from the draft by construction.
fn is_source_surface_error(e: &str) -> bool {
    e.starts_with("hard-locked glossary term") || e.contains("appears in SOURCE_JP")
}

/// The single source paragraph holding every needle (each in exactly one
/// source paragraph, all in the same one), mapped same-index into the
/// draft. Block counts must match, else `None`.
fn source_span_for_needles(src: &[&str], dst_len: usize, needles: &[&str]) -> Option<usize> {
    if src.len() != dst_len || needles.is_empty() {
        return None;
    }
    let mut idx: Option<usize> = None;
    for needle in needles {
        let mut hits = src
            .iter()
            .enumerate()
            .filter(|(_, b)| b.contains(needle))
            .map(|(i, _)| i);
        match (hits.next(), hits.next()) {
            (Some(i), None) => {
                idx = Some(match idx {
                    Some(p) if p == i => p,
                    Some(_) => return None,
                    None => i,
                });
            }
            _ => return None,
        }
    }
    idx
}

/// The single draft paragraph containing any needle, else `None`.
fn draft_span_for_needles(dst: &[&str], needles: &[&str]) -> Option<usize> {
    let mut idx: Option<usize> = None;
    for (i, b) in dst.iter().enumerate() {
        if needles.iter().any(|n| b.contains(n)) {
            idx = Some(match idx {
                Some(_) => return None,
                None => i,
            });
        }
    }
    idx
}

/// Localize guard errors to a single draft paragraph for span repair.
/// Leftover-marker/tag errors name literal text: the single draft paragraph
/// containing it wins. Missing-stem and source-surface errors name source
/// terms instead: all named JP terms must sit in one source paragraph whose
/// same-index draft paragraph is the span (block counts must match).
/// Anything chunk-wide (ratio, address mix, counts) or spanning paragraphs
/// yields `None` and the caller keeps the full-draft repair.
fn localize_span_target(source: &str, draft: &str, errors: &[String]) -> Option<usize> {
    let dst = paragraph_blocks(draft);
    if dst.len() < 2 || errors.is_empty() {
        return None;
    }
    let src = paragraph_blocks(source);
    let mut target: Option<usize> = None;
    for e in errors {
        let idx = if e.starts_with("missing glossary stem(s)") {
            let lits = backtick_literals(e);
            if lits.is_empty() {
                return None;
            }
            // Missing entries render as "`jp` → `expected`": even positions
            // are the source-side terms.
            let needles: Vec<&str> = lits.iter().step_by(2).copied().collect();
            source_span_for_needles(&src, dst.len(), &needles)?
        } else if is_source_surface_error(e) {
            let lits = backtick_literals(e);
            let needle = lits.first()?;
            source_span_for_needles(&src, dst.len(), &[needle])?
        } else {
            let needles: Vec<&str> = match e.as_str() {
                "remove prompt delimiter text from translated_text" => PROMPT_DELIMITERS.to_vec(),
                "remove leftover review banner from translated_text" => vec!["⚠"],
                _ => backtick_literals(e),
            };
            if needles.is_empty() {
                return None;
            }
            draft_span_for_needles(&dst, &needles)?
        };
        match target {
            Some(p) if p == idx => {}
            Some(_) => return None,
            None => target = Some(idx),
        }
    }
    target
}

/// Narrowed span-repair window (fixed block is the last one, see
/// [`splice_span_repair`]): ONLY the failing draft paragraph plus minimal
/// context ships to the repair prompt instead of the full draft, so a
/// single-paragraph defect costs one window instead of a second full
/// chunk. The dialogue-register repair takes the source predecessor as
/// context (register is established there); the generic guard repair
/// takes the draft predecessor (target-language continuity) plus the
/// failing source paragraph. `finding` carries the localized errors.
/// When no single paragraph localizes (`None`), the caller keeps the
/// full-draft repair.
pub(super) type SpanRepairPlan = DialogueSpanPlan;

pub(super) fn span_repair_plan(
    source: &str,
    draft: &str,
    errors: &[String],
) -> Option<SpanRepairPlan> {
    let p_idx = localize_span_target(source, draft, errors)?;
    let finding = errors.join("\n");
    span_window(source, draft, p_idx, finding, false)
}

/// Failing-paragraph index for [`span_repair_plan`]: the pool's marked-span
/// prompt keeps working on the same localization, while the narrowed
/// window itself is available via `span_repair_plan`.
pub(super) fn span_repair_target(source: &str, draft: &str, errors: &[String]) -> Option<usize> {
    span_repair_plan(source, draft, errors).map(|plan| plan.p_idx)
}

/// Build the narrowed window for one implicated draft paragraph:
/// [context predecessor?, source failing, draft failing]. With
/// `prev_from_source` the predecessor is the previous SOURCE paragraph
/// (dialogue register), otherwise the previous DRAFT paragraph (generic
/// guard repair). `failing` indexes the draft paragraph inside the window
/// (always the last block); `None` when the paragraph is out of range.
fn span_window(
    source: &str,
    draft: &str,
    p_idx: usize,
    finding: String,
    prev_from_source: bool,
) -> Option<DialogueSpanPlan> {
    let dst = paragraph_blocks(draft);
    let draft_para = dst.get(p_idx)?.to_string();
    let src = paragraph_blocks(source);
    let mut paras = Vec::with_capacity(3);
    if p_idx > 0 {
        let prev = if prev_from_source {
            src.get(p_idx - 1)
        } else {
            dst.get(p_idx - 1)
        };
        if let Some(prev) = prev {
            paras.push(prev.to_string());
        }
    }
    if let Some(cur) = src.get(p_idx) {
        paras.push(cur.to_string());
    }
    let failing = paras.len();
    paras.push(draft_para);
    Some(DialogueSpanPlan {
        paras,
        failing,
        p_idx,
        finding,
    })
}

/// TEIL 3: narrowed span-repair plan for dialogue-register violations.
/// `paras` carries ONLY [source p_idx-1 (when it exists), source p_idx,
/// draft p_idx]; `failing` indexes the draft paragraph inside that window
/// and `p_idx` its index inside the real draft.
pub struct DialogueSpanPlan {
    pub(super) paras: Vec<String>,
    pub(super) failing: usize,
    pub(super) p_idx: usize,
    pub(super) finding: String,
}

/// Build the narrowed repair window for dialogue-register violations. All
/// violations must implicate ONE draft paragraph (`p_idx`); violations
/// spread over several paragraphs fall back to the full-draft repair
/// (`None`).
pub(super) fn dialogue_span_plan(
    source: &str,
    draft: &str,
    violations: &[audit::SpanViolation],
) -> Option<DialogueSpanPlan> {
    let first = violations.first()?.p_idx;
    if violations.iter().any(|v| v.p_idx != first) {
        return None;
    }
    let finding = violations
        .iter()
        .map(|v| v.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    span_window(source, draft, first, finding, true)
}

/// Splice a narrowed window repair back into the draft: the model returns the
/// whole window in order, so the fixed draft paragraph is the last block
/// (a single-block reply is the fixed paragraph itself). Anything else is
/// `None` — the caller keeps the original draft with its errors.
pub(super) fn splice_span_repair(
    draft: &str,
    window_response: &str,
    p_idx: usize,
    expected_blocks: usize,
) -> Option<String> {
    let blocks = paragraph_blocks(window_response);
    let fixed = match blocks.as_slice() {
        [single] => single,
        many if many.len() == expected_blocks => many.last()?,
        _ => return None,
    };
    splice_paragraph(draft, p_idx, fixed)
}

/// Replace ONLY block `p_idx` (same indexing as [`paragraph_blocks`]) and
/// keep every other byte untouched, so neighbours are byte-identical.
pub fn splice_paragraph(text: &str, p_idx: usize, replacement: &str) -> Option<String> {
    let ranges = paragraph_block_ranges(text);
    let (s, e) = *ranges.get(p_idx)?;
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..s]);
    out.push_str(replacement.trim());
    out.push_str(&text[e..]);
    Some(out)
}

/// Trimmed byte ranges of the blocks [`paragraph_blocks`] returns, so a
/// splice can replace one paragraph without touching its neighbours.
pub fn paragraph_block_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if let Some(s) = start.take() {
                push_trimmed_range(text, &mut ranges, s, offset);
            }
        } else if start.is_none() {
            start = Some(offset);
        }
        offset += line.len() + 1;
    }
    if let Some(s) = start {
        push_trimmed_range(text, &mut ranges, s, text.len());
    }
    ranges
}

fn push_trimmed_range(text: &str, ranges: &mut Vec<(usize, usize)>, s: usize, e: usize) {
    let block = text[s..e].trim();
    if block.is_empty() {
        return;
    }
    let raw = &text[s..e];
    let leading = raw.len() - raw.trim_start().len();
    let trailing = raw.len() - raw.trim_end().len();
    ranges.push((s + leading, e - trailing));
}

/// Stem guard for the translator pass: every in-scope glossary term with a
/// target rendering must surface its stem in the translation. Matching reuses
/// `term_in_chunk` (case/genitive/plural tolerant) plus German case/plural
/// endings, so an inflected form passes. A miss fails with the term list so
/// the repair turn knows exactly what to fix.
pub fn missing_glossary_stems(translated: &str, terms: &[GlossaryTerm]) -> Vec<String> {
    let hay = translated.to_lowercase();
    let hay_ss = hay.replace('ß', "ss");
    let mut missing = Vec::new();
    for term in terms {
        if matches!(
            glossary::effective_policy(term),
            crate::model::TermPolicy::Forbidden
        ) {
            continue;
        }
        let jp = term.jp_term.trim();
        let expected = term.translated_term.trim();
        let expected = if expected.is_empty() {
            if matches!(term.do_not_translate, Some(true)) {
                jp
            } else {
                continue;
            }
        } else {
            expected
        };
        if !german_stem_hit(&hay, &hay_ss, expected) {
            missing.push(format!("`{jp}` → `{expected}`"));
        }
    }
    missing
}

const GERMAN_ENDINGS: &[&str] = &["e", "en", "em", "er", "es", "n", "s"];

/// `term_in_chunk` plus German noun/adjective endings (`-e/-en/-em/-er/-es/-n`)
/// and the ß/ss spelling swap, so "Nachtschwingen" or "Strasse" still satisfy
/// a "Nachtschwinge"/"Straße" stem. Multi-word stems stay exact-substring.
/// `hay_ss` is `hay_lower` with ß→ss, normalized once per chunk by the caller.
fn german_stem_hit(hay_lower: &str, hay_ss: &str, needle: &str) -> bool {
    if term_in_chunk(hay_lower, needle) {
        return true;
    }
    let stem = needle.trim().to_lowercase();
    if stem.is_empty()
        || stem.chars().any(|c| c.is_whitespace())
        || !stem.chars().all(|c| c.is_alphabetic())
    {
        return false;
    }
    let stem_ss = stem.replace('ß', "ss");
    if hay_ss.contains(&stem_ss) {
        return true;
    }
    for ending in GERMAN_ENDINGS {
        let cand_ss = format!("{stem_ss}{ending}");
        if hay_ss.contains(&cand_ss) {
            return true;
        }
    }
    // Valid compounds extend the full stem — "Nachtfalkenmitglied",
    // "hilfsbereit". A bare head ("Falke" for "Nachtfalke") or a mere prefix
    // word ("Nachthemd", "Lager" for "Lage") still fails.
    german_compound_hit(hay_ss, &stem_ss)
}

/// Compound/hyphenated acceptance for one single-word stem (both sides
/// ß-normalized): a token must hold the FULL stem — optionally inflected or
/// e-dropped before a Fugen-s ("hilfsbereit", "Liebesbrief" for "Hilfe",
/// "Liebe") — followed by more word material. Hyphenation falls out of the
/// token split ("Nachtfalken-Hauptmann"). Short stems (<4 chars) are skipped:
/// they collide with common words ("auch" for "Au"). Umlaut plurals
/// ("Häuser") are out of scope.
fn german_compound_hit(hay: &str, stem: &str) -> bool {
    if stem.chars().count() < 4 {
        return false;
    }
    // Fugen-s forms never stand alone, so an exact token hit implies a
    // hyphenated compound fragment ("Hilfs-bereitschaft").
    let dropped = stem.strip_suffix('e').filter(|d| !d.is_empty());
    // True when `w` starts with `base`+`ending` and keeps word material after it.
    let extends = |w: &str, base: &str, ending: &str| {
        w.len() > base.len() + ending.len()
            && w.starts_with(base)
            && w[base.len()..].starts_with(ending)
    };
    hay.split(|c: char| !c.is_alphabetic()).any(|w| {
        !w.is_empty()
            && (dropped.is_some_and(|d| w.strip_prefix(d).is_some_and(|r| r == "s" || r == "es"))
                || extends(w, stem, "")
                || GERMAN_ENDINGS.iter().any(|e| extends(w, stem, e))
                || dropped.is_some_and(|d| extends(w, d, "s") || extends(w, d, "es")))
    })
}

/// True when German text mixes formal Sie-forms with informal du-forms.
pub(super) fn german_address_mix(translated: &str) -> bool {
    let mut formal = false;
    let mut informal = false;
    for word in translated.split(|c: char| !c.is_alphabetic()) {
        match word {
            "Sie" | "Ihnen" | "Ihrem" | "Ihren" | "Ihres" | "Ihrer" => formal = true,
            "du" | "dich" | "dir" | "dein" | "deine" | "deinem" | "deinen" | "deiner"
            | "deines" | "euch" | "euer" | "eure" => informal = true,
            _ => {}
        }
        if formal && informal {
            return true;
        }
    }
    false
}
