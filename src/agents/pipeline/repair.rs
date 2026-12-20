//! Parallel-chunk guard, span repair and German stem checks (from `pipeline.rs`; unchanged).

use crate::agents::audit;
use crate::model::{Character, GlossaryTerm, MorphologyKind, TargetLanguage, profile_for};
use crate::workspace::glossary;
use crate::workspace::translation::contains_review_banner;

/// Guard bounds for the parallel single-pass path.
const PARALLEL_GUARD_MIN_RATIO: f64 = 0.85;
const PARALLEL_GUARD_MAX_RATIO: f64 = 1.45;
/// The length-ratio guard only applies to chunks with enough source text to
/// judge; one-liners vary too much for a ratio to mean anything.
const PARALLEL_GUARD_RATIO_MIN_CHARS: usize = 50;

// PARALLEL-2
/// Verdict of the parallel guard: `errors` block (repair / needs-review),
/// `advisory` findings never block — the pool has no LLM Reviewer, so they
/// ride along in the repair prompt when a repair happens anyway and are
/// logged otherwise (same tier rationale as the serial `assess_draft`).
/// `dialogue_violations` carries the structured dialogue-register findings
/// (paragraph indices) behind the formatted dialogue errors in `errors`,
/// so the pool can route a single implicated paragraph to span repair.
pub(super) struct ParallelGuardVerdict {
    pub(super) errors: Vec<String>,
    pub(super) advisory: Vec<String>,
    pub(super) dialogue_violations: Vec<audit::SpanViolation>,
}

/// Which judgement-shaped checks a draft assessment runs. The two pipeline
/// paths differ exactly here: the serial path adds the character pronoun
/// rules and the semantic candidates (heuristic- or judge-decided), the
/// pool path adds the paragraph-scoped dialogue-register audit instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AssessOptions {
    /// Semantic candidates: their blocking findings join `blocking`, their
    /// advisory findings (and the mechanical-advisory tier) join `advisory`.
    pub semantic: bool,
    /// `audit_character_pronoun_rules` (roster register rules) blocks.
    pub pronoun_rules: bool,
    /// `audit_dialogue_register` violations are reported per paragraph.
    pub dialogue_register: bool,
}

impl AssessOptions {
    /// Serial path (`assess_draft`): pronoun rules + semantic, no dialogue.
    pub(super) const SERIAL: Self = Self {
        semantic: true,
        pronoun_rules: true,
        dialogue_register: false,
    };
    /// Parallel pool path: dialogue register, no pronoun/semantic checks.
    pub(super) const POOL: Self = Self {
        semantic: false,
        pronoun_rules: false,
        dialogue_register: true,
    };
}

/// Shared deterministic draft assessment behind both pipeline paths: the
/// serial `assess_draft` (review.rs, which supplies the semantic findings
/// its judge/heuristic decided) and the parallel guard below. Tier
/// membership per check is path-identical to the two implementations this
/// replaces; the stage order is the pool guard's historical sequence
/// (mechanical → DE stems → pronoun rules → canonical names → semantic),
/// so pool output is byte-identical and serial output carries the same
/// findings in that sequence.
pub(super) struct Assessment {
    pub(super) blocking: Vec<String>,
    pub(super) advisory: Vec<String>,
    pub(super) dialogue_violations: Vec<audit::SpanViolation>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn assess(
    target: TargetLanguage,
    source: &str,
    translated: &str,
    terms: &[GlossaryTerm],
    characters: &[Character],
    pov: Option<&str>,
    speaker: Option<&Character>,
    options: AssessOptions,
    semantic_findings: &[audit::SemanticFinding],
) -> Assessment {
    let morphology = profile_for(target.code()).morphology;
    let mut blocking = audit::audit_translation_mechanical(target, source, translated, terms);
    if morphology == MorphologyKind::German {
        // The stem verdict supersedes the audit's exact-substring complaints
        // for the same terms: an inflected form must not read as a violation,
        // while a genuinely absent stem fails with the term list for repair.
        // The CD branch complaint is superseded the same way (the stem
        // check judges triggered branches on their branch rendering). The
        // retain prefixes match only mechanical-audit terminology findings,
        // so filtering before the later stages append theirs is exact.
        blocking.retain(|e| {
            !e.starts_with("hard-locked glossary term")
                && !e.starts_with("context-dependent glossary term")
        });
        blocking.extend(german_missing_stem_errors(source, translated, terms));
    }
    if options.pronoun_rules {
        blocking.extend(audit::audit_character_pronoun_rules(
            target, source, translated, pov, characters,
        ));
    }
    // Canonical character names are hard in both paths: the roster pins
    // `jp_name` to `translated_name` like a HardLocked term, so a missing
    // canonical rendering blocks (serial retry / pool Guard→Repair).
    blocking.extend(audit::hard_character_name_findings(
        source, translated, characters,
    ));
    if options.semantic {
        blocking.extend(
            semantic_findings
                .iter()
                .filter(|f| !f.advisory)
                .map(|f| f.message.clone()),
        );
    }
    let dialogue_violations = if options.dialogue_register {
        audit::audit_dialogue_register(target, translated, speaker, None)
    } else {
        Vec::new()
    };
    // Advisory tier: the mechanical-advisory findings and the decided
    // semantic findings are serial-only (the Reviewer adjudicates them);
    // character alias/address forms and Preferred/ContextDependent term
    // deviations are advisory in both paths. For German-morphology
    // profiles the stem guard above is already the hard superset for
    // Preferred terms, so the advisory copy would only duplicate it.
    let mut advisory = Vec::new();
    if options.semantic {
        advisory.extend(audit::advisory_findings_mechanical(
            target, source, translated,
        ));
    }
    advisory = audit::advisory_findings_with_references_mechanical(
        target, source, translated, characters, advisory,
    );
    if morphology != MorphologyKind::German {
        advisory.extend(audit::preferred_term_findings(
            target, source, translated, terms,
        ));
    }
    if options.semantic {
        advisory.extend(
            semantic_findings
                .iter()
                .filter(|f| f.advisory)
                .map(|f| f.message.clone()),
        );
    }
    Assessment {
        blocking,
        advisory,
        dialogue_violations,
    }
}

/// Deterministic post-pass over one translated chunk: the shared
/// [`assess`] core plus the pool-only structural checks (paragraph shape,
/// leftover blocks, address mix, length ratio). Returns the failure list
/// (empty means PASS) with dialogue-register errors formatted last, as
/// the pool appended them historically. Never calls a model. Terms arrive
/// pre-filtered for the chunk (see the chapter snapshot): the guard itself
/// performs no file reads.
pub(super) fn guard_parallel_translation(
    terms: &[GlossaryTerm],
    characters: &[Character],
    target: TargetLanguage,
    source: &str,
    translated: &str,
) -> ParallelGuardVerdict {
    guard_parallel_translation_with_speaker(terms, characters, target, source, translated, None)
}

/// [`guard_parallel_translation`] with the resolved dialogue speaker (the
/// pool resolves it from the draft's POV tag against the snapshot roster;
/// the addressee stays untracked). Only the dialogue-register audit and
/// the structured violations it feeds differ.
pub(super) fn guard_parallel_translation_with_speaker(
    terms: &[GlossaryTerm],
    characters: &[Character],
    target: TargetLanguage,
    source: &str,
    translated: &str,
    speaker: Option<&Character>,
) -> ParallelGuardVerdict {
    let assessed = assess(
        target,
        source,
        translated,
        terms,
        characters,
        None,
        speaker,
        AssessOptions::POOL,
        &[],
    );
    let mut errors = assessed.blocking;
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
    // Fuzzy length ratio runs last among the structural checks: a chunk
    // with an exact shape match is never failed by approximate bounds alone.
    if source.chars().count() >= PARALLEL_GUARD_RATIO_MIN_CHARS {
        let ratio = translated.chars().count().max(1) as f64 / source.chars().count().max(1) as f64;
        if !(PARALLEL_GUARD_MIN_RATIO..=PARALLEL_GUARD_MAX_RATIO).contains(&ratio) {
            errors.push(format!(
                "length ratio {ratio:.2} outside 0.85-1.45: translate fully, no summary, no padding"
            ));
        }
    }
    // Dialogue-register errors come after the structural checks, exactly
    // where the pool appended them before this unification.
    for v in &assessed.dialogue_violations {
        errors.push(format!(
            "dialogue register (para {}): {}",
            v.p_idx + 1,
            v.message
        ));
    }
    ParallelGuardVerdict {
        errors,
        advisory: assessed.advisory,
        dialogue_violations: assessed.dialogue_violations,
    }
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
/// target rendering must surface its stem in the translation. Matching is
/// the shared morphology matcher (`glossary::german_rendering_present`):
/// case/`ß` folding, German endings, umlaut singular↔plural, `ä`↔`ae`
/// transliteration, Fugen-s and compound forms (also multi-word) pass, so
/// an inflected form satisfies its stem. A miss fails with the term list
/// so the repair turn knows exactly what to fix.
///
/// The source side is gated by the same token test the snapshot filter
/// uses (`glossary::term_in_chunk`): a term whose source form occurs only
/// as a substring inside other words never demands a stem. Defense in
/// depth for callers that pass unfiltered term lists; an empty `source`
/// keeps the historical source-free contract (direct stem tests pass `""`
/// with terms already scoped by the caller).
///
/// ContextDependent terms with a machine-checkable branch triggered by
/// `source` are judged on the branch rendering instead of the default;
/// untriggered/prose rules fall back to the default stem.
pub fn missing_glossary_stems_for_source(
    source: &str,
    translated: &str,
    terms: &[GlossaryTerm],
) -> Vec<String> {
    let check_source = !source.trim().is_empty();
    let source_lower = check_source.then(|| source.to_lowercase());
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
        if let Some(source_lower) = &source_lower
            && !glossary::term_in_chunk(source_lower, jp)
        {
            continue;
        }
        if matches!(
            glossary::effective_policy(term),
            crate::model::TermPolicy::ContextDependent
        ) {
            let triggered =
                glossary::triggered_context_renderings(source, term.context_rule.as_deref());
            if !triggered.is_empty() {
                if !triggered
                    .iter()
                    .any(|r| glossary::german_rendering_present(translated, r))
                {
                    missing.push(format!("`{jp}` → `{}`", triggered.join(" or ")));
                }
                continue;
            }
        }
        if !glossary::german_rendering_present(translated, expected) {
            missing.push(format!("`{jp}` → `{expected}`"));
        }
    }
    missing
}

/// The one-line hard stem error both DE guards emit (parallel pool guard
/// and serial `assess_draft`), so a stem miss rejects identically on
/// either path. Empty when every stem surfaces.
pub(super) fn german_missing_stem_errors(
    source: &str,
    translated: &str,
    terms: &[GlossaryTerm],
) -> Vec<String> {
    let missing = missing_glossary_stems_for_source(source, translated, terms);
    if missing.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "missing glossary stem(s) in translated_text (inflected forms are fine): {}; use the listed rendering(s)",
            missing.join(", ")
        )]
    }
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
