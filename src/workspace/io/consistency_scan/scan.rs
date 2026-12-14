//! Post-hoc whole-work consistency scan (pure core).
//!
//! The in-pipeline review does not enforce every terminology rule (Preferred /
//! ContextDependent renderings, and character names only advisorially), so a
//! rename or a glossary correction can leave stale renderings behind in
//! chapters that were translated before it. This scan runs after the fact over
//! every translated chapter: for each chapter it pairs the source surfaces
//! present in `raw/` with the renderings found in `translated/`, and reports
//! drift against the canonical roster/glossary mappings.
//!
//! Canonical mapping selection reuses the stored roster: within a group of
//! entries that share one normalized source (same glossary `jp_term`, or same
//! normalized character reading), the canonical target is the one with the
//! earliest `first_seen_chapter` (Erstbeleg); the volume bible text breaks
//! remaining ties by mentioning the source surface. Repairs are only offered
//! where a single expected rendering is unambiguous (explicit forbidden
//! forms, the glossary-conflict sidecar's refused attempts, a same-reading
//! character whose surface is the only one present in the chapter, and a
//! chapter whose only surface for a character is one `also_called` address
//! form). Everything else is reported without a repair.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::{Character, GlossaryTerm, TermPolicy};
use crate::workspace::domain::characters;
use crate::workspace::glossary;
use crate::workspace::translation;

/// One translated chapter paired with its raw source (either may be empty for
/// legacy projects; rules only fire on surfaces actually present).
#[derive(Debug, Clone)]
pub struct ScanChapter {
    pub vol: u32,
    pub chapter: u32,
    pub source: String,
    pub translated: String,
}

/// Why a rendering drifts from the canonical mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A rendering the glossary entry explicitly forbids for this source term
    /// (or, for `Forbidden` policy, the refused form itself) appears although
    /// the source term is present in the chapter.
    ForbiddenRendering,
    /// A superseded rendering: a refused glossary attempt recorded in
    /// `glossary-conflicts.json`, or a same-reading character's target used
    /// in a chapter whose source only carries the other character's surface.
    StaleRendering,
    /// The chapter's only source surface for a character is an `also_called`
    /// address form, but the text uses the canonical name instead of that
    /// form's fixed rendering.
    AliasInconsistent,
    /// One source term maps to several distinct targets in the glossary;
    /// the non-canonical target appears in the chapter. Report-only: the
    /// persona/category split decides, which a text search cannot.
    AmbiguousRendering,
}

impl FindingKind {
    /// Stable machine-readable label (also the JSON representation).
    pub fn as_str(self) -> &'static str {
        match self {
            FindingKind::ForbiddenRendering => "forbidden_rendering",
            FindingKind::StaleRendering => "stale_rendering",
            FindingKind::AliasInconsistent => "alias_inconsistent",
            FindingKind::AmbiguousRendering => "ambiguous_rendering",
        }
    }

    /// Dedupe priority: explicit rules beat inferred ones at the same span.
    fn priority(self) -> u8 {
        match self {
            FindingKind::ForbiddenRendering => 0,
            FindingKind::StaleRendering => 1,
            FindingKind::AliasInconsistent => 2,
            FindingKind::AmbiguousRendering => 3,
        }
    }
}

/// A bounded, chapter-scoped literal repair (the `replace_across_project`
/// shape, restricted to the one chapter the finding was detected in).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    pub find: String,
    pub replace: String,
}

/// One drift occurrence in one translated chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    /// `character` or `glossary`.
    pub entity_kind: String,
    /// Character `id`, or the glossary `jp_term`.
    pub entity_id: String,
    /// Source surface that tied this occurrence to the entity.
    pub source_surface: String,
    /// The drifted rendering found in the translated text.
    pub found: String,
    /// The canonical rendering the roster/glossary prescribes.
    pub expected: String,
    pub vol: u32,
    pub chapter: u32,
    /// `honya:chunk` index containing the occurrence, when the file carries
    /// chunk markers.
    pub chunk: Option<u32>,
    /// 1-based line of the occurrence in the translated file.
    pub line: u32,
    /// Byte range of the occurrence in the translated file.
    pub byte_start: usize,
    pub byte_end: usize,
    /// Bounded repair, when one is unambiguous.
    pub repair: Option<Repair>,
}

/// Scan outcome over a whole project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub project: String,
    pub chapters_scanned: usize,
    pub findings: Vec<Finding>,
}

impl Report {
    /// Findings that carry an automated repair.
    pub fn repairable(&self) -> usize {
        self.findings.iter().filter(|f| f.repair.is_some()).count()
    }

    /// Markdown rendering of the report (human twin of the JSON report).
    pub fn render_markdown(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "# Consistency scan — `{}`\n\n",
            md_cell(&self.project)
        ));
        out.push_str(&format!(
            "{} chapter(s) scanned, {} finding(s), {} repairable (apply with `shoya consistency-scan <project> --apply`).\n\n",
            self.chapters_scanned,
            self.findings.len(),
            self.repairable()
        ));
        if self.findings.is_empty() {
            out.push_str("No drift found.\n");
            return out;
        }
        out.push_str("| Kind | Entity | Found | Expected | Location | Repair |\n");
        out.push_str("|---|---|---|---|---|---|\n");
        for f in &self.findings {
            let loc = match f.chunk {
                Some(chunk) => format!(
                    "Vol_{:02} ch {:03} chunk {} line {}",
                    f.vol, f.chapter, chunk, f.line
                ),
                None => format!("Vol_{:02} ch {:03} line {}", f.vol, f.chapter, f.line),
            };
            let repair = match &f.repair {
                Some(r) => format!("`{}` → `{}`", md_cell(&r.find), md_cell(&r.replace)),
                None => "—".to_string(),
            };
            out.push_str(&format!(
                "| {} | {} (`{}`) | `{}` | `{}` | {} | {} |\n",
                f.kind.as_str(),
                f.entity_kind,
                md_cell(&f.entity_id),
                md_cell(&f.found),
                md_cell(&f.expected),
                loc,
                repair
            ));
        }
        out
    }
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn norm_key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Normalized reading key for a character: normalized romaji when present,
/// else the spacing-collapsed JP name (same normalization spirit as the
/// roster matcher in `characters/match.rs`).
fn reading_key(c: &Character) -> String {
    if let Some(r) = &c.romaji {
        let key = characters::norm_romaji(r);
        if !key.is_empty() {
            return key;
        }
    }
    c.jp_name
        .split_whitespace()
        .collect::<String>()
        .to_lowercase()
}

/// Source surfaces that identify a character in raw text: canonical JP name,
/// plain aliases, and every `also_called` JP form.
fn char_surfaces(c: &Character) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for s in std::iter::once(&c.jp_name)
        .chain(c.aliases.iter())
        .chain(c.also_called.iter().map(|a| &a.jp))
    {
        let s = s.trim();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn present<'a>(source: &str, surfaces: &[&'a str]) -> Option<&'a str> {
    surfaces.iter().find(|s| source.contains(**s)).copied()
}

/// All non-overlapping byte ranges of `needle` in `hay`. ASCII needles get
/// an ASCII word-boundary guard so `Ann` does not match inside `Anna`;
/// non-ASCII needles match as substrings (Thai/CJK text has no word spaces).
fn occurrences(hay: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    hay.match_indices(needle)
        .map(|(start, _)| (start, start + needle.len()))
        .filter(|&(start, end)| ascii_boundary_ok(hay, start, end))
        .collect()
}

fn ascii_boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let bytes = text.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let leading_bad = start > 0
        && is_word(bytes[start - 1])
        && text[..start].ends_with(|c: char| c.is_ascii())
        && text[start..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    let trailing_bad = end < bytes.len()
        && is_word(bytes[end])
        && text[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && text[..end].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    !leading_bad && !trailing_bad
}

/// (marker byte offset, chunk index) per `honya:chunk` marker line, in order.
fn chunk_starts(text: &str) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if let Some(idx) = translation::parse_chunk_marker(line.trim_end_matches('\n')) {
            out.push((offset, idx));
        }
        offset += line.len();
    }
    out
}

fn chunk_at(starts: &[(usize, u32)], byte: usize) -> Option<u32> {
    starts
        .iter()
        .rev()
        .find(|(off, _)| *off <= byte)
        .map(|(_, idx)| *idx)
}

fn line_at(text: &str, byte: usize) -> u32 {
    text[..byte.min(text.len())].matches('\n').count() as u32 + 1
}

/// Canonical target of a same-source group: earliest `first_seen_chapter`
/// wins (Erstbeleg), the volume bible breaks ties by mentioning the source,
/// then the target string keeps the choice deterministic.
fn canonical_first_seen<'a>(
    entries: impl Iterator<Item = (Option<u32>, &'a str)>,
    surface_in_bible: bool,
    surface: &str,
    bible: &str,
) -> Option<String> {
    let mut scored: Vec<(u32, bool, &str)> = entries
        .map(|(seen, target)| {
            let bible_hit = surface_in_bible && bible.contains(surface);
            (seen.unwrap_or(u32::MAX), !bible_hit, target)
        })
        .collect();
    scored.sort();
    scored.dedup();
    scored.first().map(|(_, _, t)| t.to_string())
}

/// Scan every chapter against the canonical roster/glossary mappings.
///
/// `conflicts` is the glossary-conflict sidecar (refused automatic writes);
/// `bible_by_vol` carries each volume's `VOLUME_BIBLE.md` text for canonical
/// tie-breaking. Pure: no I/O, deterministic output order.
pub fn scan_chapters(
    project: &str,
    chars: &[Character],
    terms: &[GlossaryTerm],
    conflicts: &[glossary::GlossaryConflict],
    bible_by_vol: &BTreeMap<u32, String>,
    chapters: &[ScanChapter],
) -> Report {
    let mut findings = Vec::new();
    for ch in chapters {
        scan_glossary(ch, terms, conflicts, bible_by_vol, &mut findings);
        scan_characters(ch, chars, &mut findings);
    }
    dedupe(&mut findings);
    findings.sort_by(|a, b| {
        (a.vol, a.chapter, a.byte_start, &a.found, a.kind.as_str()).cmp(&(
            b.vol,
            b.chapter,
            b.byte_start,
            &b.found,
            b.kind.as_str(),
        ))
    });
    Report {
        project: project.to_string(),
        chapters_scanned: chapters.len(),
        findings,
    }
}

/// Keep only the strongest finding per (chapter, span, found) triple.
fn dedupe(findings: &mut Vec<Finding>) {
    let mut best: BTreeMap<(u32, u32, usize, usize, String), Finding> = BTreeMap::new();
    for f in findings.drain(..) {
        let key = (f.vol, f.chapter, f.byte_start, f.byte_end, f.found.clone());
        match best.get(&key) {
            Some(old) if old.kind.priority() <= f.kind.priority() => {}
            _ => {
                best.insert(key, f);
            }
        }
    }
    findings.extend(best.into_values());
}

struct OccSink<'a> {
    ch: &'a ScanChapter,
    starts: Vec<(usize, u32)>,
}

impl<'a> OccSink<'a> {
    fn new(ch: &'a ScanChapter) -> Self {
        Self {
            ch,
            starts: chunk_starts(&ch.translated),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        out: &mut Vec<Finding>,
        kind: FindingKind,
        entity_kind: &str,
        entity_id: &str,
        surface: &str,
        found: &str,
        expected: &str,
        repair: Option<Repair>,
    ) {
        for (start, end) in occurrences(&self.ch.translated, found) {
            out.push(Finding {
                kind,
                entity_kind: entity_kind.to_string(),
                entity_id: entity_id.to_string(),
                source_surface: surface.to_string(),
                found: found.to_string(),
                expected: expected.to_string(),
                vol: self.ch.vol,
                chapter: self.ch.chapter,
                chunk: chunk_at(&self.starts, start),
                line: line_at(&self.ch.translated, start),
                byte_start: start,
                byte_end: end,
                repair: repair.clone(),
            });
        }
    }
}

fn repair_if(find: &str, replace: &str, allowed: bool) -> Option<Repair> {
    let (find, replace) = (find.trim(), replace.trim());
    if allowed && !find.is_empty() && !replace.is_empty() && find != replace {
        Some(Repair {
            find: find.to_string(),
            replace: replace.to_string(),
        })
    } else {
        None
    }
}

fn scan_glossary(
    ch: &ScanChapter,
    terms: &[GlossaryTerm],
    conflicts: &[glossary::GlossaryConflict],
    bible_by_vol: &BTreeMap<u32, String>,
    out: &mut Vec<Finding>,
) {
    let sink = OccSink::new(ch);
    let bible = bible_by_vol.get(&ch.vol).map(String::as_str).unwrap_or("");

    // Same-source groups with divergent targets (report-only ambiguity).
    let mut groups: BTreeMap<String, Vec<&GlossaryTerm>> = BTreeMap::new();
    for t in terms {
        groups.entry(norm_key(&t.jp_term)).or_default().push(t);
    }

    for t in terms {
        let surface = t.jp_term.trim();
        let canonical = t.translated_term.trim();
        if surface.is_empty() || !ch.source.contains(surface) {
            continue;
        }
        let policy = glossary::effective_policy(t);
        // Explicit forbidden forms. For `Forbidden` policy the glossary
        // itself stays report-only: there is no safe literal replacement.
        for f in glossary::forbidden_renderings(t) {
            if f == canonical {
                continue;
            }
            sink.emit(
                out,
                FindingKind::ForbiddenRendering,
                "glossary",
                surface,
                surface,
                &f,
                canonical,
                repair_if(&f, canonical, policy != TermPolicy::Forbidden),
            );
        }
        // Refused attempts recorded by the conflict guard are stale forms.
        for c in conflicts {
            let attempted = c.attempted.trim();
            let established = c.established.trim();
            if norm_key(&c.jp_term) != norm_key(surface)
                || attempted.is_empty()
                || established.is_empty()
                || attempted == established
            {
                continue;
            }
            sink.emit(
                out,
                FindingKind::StaleRendering,
                "glossary",
                surface,
                surface,
                attempted,
                established,
                repair_if(attempted, established, true),
            );
        }
    }

    for (key, group) in &groups {
        let targets: BTreeSet<&str> = group
            .iter()
            .map(|t| t.translated_term.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if targets.len() < 2 {
            continue;
        }
        let Some(first) = group.first() else { continue };
        let surface = first.jp_term.trim();
        if surface.is_empty() || !ch.source.contains(surface) {
            continue;
        }
        let Some(canonical) = canonical_first_seen(
            group
                .iter()
                .map(|t| (t.first_seen_chapter, t.translated_term.trim())),
            true,
            surface,
            bible,
        ) else {
            continue;
        };
        let _ = key;
        for target in &targets {
            if *target == canonical {
                continue;
            }
            sink.emit(
                out,
                FindingKind::AmbiguousRendering,
                "glossary",
                surface,
                surface,
                target,
                &canonical,
                None,
            );
        }
    }
}

fn scan_characters(ch: &ScanChapter, chars: &[Character], out: &mut Vec<Finding>) {
    let sink = OccSink::new(ch);

    // Same-reading groups: another character's target in a chapter whose
    // source only carries this character's surface is a stale rendering.
    let mut by_reading: BTreeMap<String, Vec<&Character>> = BTreeMap::new();
    for c in chars {
        by_reading.entry(reading_key(c)).or_default().push(c);
    }
    let mut stale_pairs: Vec<(&Character, &Character)> = Vec::new();
    for group in by_reading.values() {
        if group.len() < 2 {
            continue;
        }
        for a in group {
            for b in group {
                if !std::ptr::eq(*a, *b)
                    && a.translated_name.trim() != b.translated_name.trim()
                    && !b.translated_name.trim().is_empty()
                {
                    stale_pairs.push((a, b));
                }
            }
        }
    }
    for (a, b) in &stale_pairs {
        let a_surfaces = char_surfaces(a);
        let b_surfaces = char_surfaces(b);
        let Some(surface) = present(&ch.source, &a_surfaces) else {
            continue;
        };
        if present(&ch.source, &b_surfaces).is_some() {
            continue;
        }
        sink.emit(
            out,
            FindingKind::StaleRendering,
            "character",
            &a.id,
            surface,
            b.translated_name.trim(),
            a.translated_name.trim(),
            repair_if(b.translated_name.trim(), a.translated_name.trim(), true),
        );
    }

    // also_called consistency: only surface present is one address form, but
    // the canonical name was rendered and the address form's own rendering
    // never appears.
    for c in chars {
        let canonical = c.translated_name.trim();
        if canonical.is_empty() {
            continue;
        }
        let mut canonical_surfaces: Vec<&str> = vec![c.jp_name.trim()];
        canonical_surfaces.extend(c.aliases.iter().map(String::as_str));
        for alt in &c.also_called {
            let alt_jp = alt.jp.trim();
            let alt_target = alt.translated_name.trim();
            if alt_jp.is_empty()
                || alt_target.is_empty()
                || alt_target == canonical
                || !ch.source.contains(alt_jp)
                || ch.translated.contains(alt_target)
            {
                continue;
            }
            // Drop this address form from the source first: a suffixed alt
            // (鈴ちゃん) contains the canonical surface (鈴) as a substring,
            // and only a canonical mention outside the alt form counts.
            let stripped = ch.source.replace(alt_jp, "");
            let canonical_present = canonical_surfaces
                .iter()
                .any(|s| !s.trim().is_empty() && stripped.contains(s.trim()));
            if canonical_present {
                continue;
            }
            sink.emit(
                out,
                FindingKind::AliasInconsistent,
                "character",
                &c.id,
                alt_jp,
                canonical,
                alt_target,
                repair_if(canonical, alt_target, true),
            );
        }
    }
}
