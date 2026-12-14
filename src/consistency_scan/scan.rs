//! Deterministic drift detection over translated chapters.
//!
//! Anchoring uses the existing roster matchers
//! (`characters::{contains_either, norm_romaji}`) and glossary policy helpers
//! (`glossary::{effective_policy, forbidden_renderings}`); rendering
//! extraction is a literal occurrence search with an ASCII word-boundary
//! guard (non-ASCII targets such as Thai/CJK names match as substrings,
//! since those scripts do not delimit words by spaces).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::model::{Character, GlossaryTerm, TermPolicy};
use crate::workspace::characters::{contains_either, norm_romaji};
use crate::workspace::glossary::{effective_policy, forbidden_renderings};
use crate::workspace::translation::parse_chunk_marker;
use crate::workspace::{Workspace, characters, glossary, volume_bible};

use super::{Finding, FindingKind, ScanReport};

/// Scan every volume (or only `only_vol`) of the project at `root`.
pub fn scan_project(root: &Path, only_vol: Option<u32>) -> ScanReport {
    let probe = Workspace::new(root.to_path_buf(), only_vol.unwrap_or(1));
    let chars = characters::load(&probe);
    let terms = glossary::load(&probe);
    let volumes = discover_volumes(root, only_vol);
    let bible = volumes
        .iter()
        .map(|v| volume_bible::volume_bible_text(&probe, *v))
        .collect::<Vec<_>>()
        .join("\n");
    let model = CanonModel::build(&chars, &terms, &bible);

    let mut findings = Vec::new();
    let mut chapters_scanned = 0usize;
    for vol in &volumes {
        let ws = Workspace::new(root.to_path_buf(), *vol);
        for chapter in translated_chapters(&ws) {
            let Ok(translated) = std::fs::read_to_string(ws.translated(chapter)) else {
                continue;
            };
            if translated.trim().is_empty() {
                continue;
            }
            chapters_scanned += 1;
            let raw = std::fs::read_to_string(ws.raw(chapter)).ok();
            findings.extend(scan_chapter_texts(
                &model,
                *vol,
                chapter,
                raw.as_deref(),
                &translated,
            ));
        }
    }
    findings.sort_by_key(|f| (f.vol, f.chapter, f.byte_start));
    ScanReport {
        project: root.to_string_lossy().into_owned(),
        volumes_scanned: volumes,
        chapters_scanned,
        findings,
    }
}

fn discover_volumes(root: &Path, only_vol: Option<u32>) -> Vec<u32> {
    let mut vols = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(rest) = name.strip_prefix("Vol_") else {
                continue;
            };
            if let Ok(n) = rest.parse::<u32>()
                && only_vol.is_none_or(|o| o == n)
            {
                vols.push(n);
            }
        }
    }
    vols.sort_unstable();
    vols
}

fn translated_chapters(ws: &Workspace) -> Vec<u32> {
    let dir = ws.vol_dir.join("translated");
    let mut chapters = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(rest) = name.strip_prefix("ch_").and_then(|r| r.strip_suffix(".md"))
                && let Ok(n) = rest.parse::<u32>()
            {
                chapters.push(n);
            }
        }
    }
    chapters.sort_unstable();
    chapters.dedup();
    chapters
}

/// Canonical mapping model derived once per scan.
pub(crate) struct CanonModel {
    chars: Vec<CharCanon>,
    terms: Vec<TermCanon>,
    /// Every rendering some entity legitimately owns; a forbidden string
    /// owned by another entity is not drift for this one.
    allowed: BTreeSet<String>,
    /// Superseded character renderings → winner's canonical rendering,
    /// keyed by the losing entry id.
    stale_chars: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(crate) struct CharCanon {
    pub id: String,
    pub jp_name: String,
    /// JP forms that render to the canonical name (jp_name + aliases).
    pub jp_forms: Vec<String>,
    pub canonical: String,
    /// (JP address form, its fixed rendering).
    pub alts: Vec<(String, String)>,
    pub first_seen: Option<u32>,
}

#[derive(Clone)]
pub(crate) struct TermCanon {
    pub jp_term: String,
    pub canonical: String,
    pub policy: TermPolicy,
    pub forbidden: Vec<String>,
}

impl CanonModel {
    pub(crate) fn build(chars: &[Character], terms: &[GlossaryTerm], bible: &str) -> Self {
        let mut canons: Vec<CharCanon> = chars
            .iter()
            .filter(|c| !c.jp_name.trim().is_empty())
            .map(|c| {
                let mut jp_forms = vec![c.jp_name.trim().to_string()];
                for a in &c.aliases {
                    let a = a.trim();
                    if !a.is_empty() && !jp_forms.iter().any(|j| j == a) {
                        jp_forms.push(a.to_string());
                    }
                }
                CharCanon {
                    id: c.id.clone(),
                    jp_name: c.jp_name.trim().to_string(),
                    jp_forms,
                    canonical: c.translated_name.trim().to_string(),
                    alts: c
                        .also_called
                        .iter()
                        .filter(|a| !a.jp.trim().is_empty() && !a.translated_name.trim().is_empty())
                        .map(|a| {
                            (
                                a.jp.trim().to_string(),
                                a.translated_name.trim().to_string(),
                            )
                        })
                        .collect(),
                    first_seen: c.first_seen_chapter,
                }
            })
            .collect();

        // Duplicate groups (same person under two roster entries): the
        // earliest first-seen entry wins; the volume bible breaks ties by
        // naming the winner's rendering. Losers' renderings are stale.
        let mut stale_chars: BTreeMap<String, String> = BTreeMap::new();
        for group in duplicate_groups(&canons) {
            if group.len() < 2 {
                continue;
            }
            let winner = *group
                .iter()
                .max_by_key(|&&i| {
                    (
                        std::cmp::Reverse(canons[i].first_seen.unwrap_or(u32::MAX)),
                        usize::from(
                            !canons[i].canonical.is_empty() && bible.contains(&canons[i].canonical),
                        ),
                        std::cmp::Reverse(i),
                    )
                })
                .unwrap_or(&group[0]);
            let winner_name = canons[winner].canonical.clone();
            if winner_name.is_empty() {
                continue;
            }
            for &i in &group {
                if i != winner && !canons[i].canonical.is_empty() {
                    stale_chars.insert(canons[i].id.clone(), winner_name.clone());
                }
            }
        }
        // Roster order is canonical for duplicates only via the sort above;
        // keep `canons` as loaded (first-seen already encoded in stale map).
        let _ = &mut canons;

        let term_canons: Vec<TermCanon> = terms
            .iter()
            .filter(|t| !t.jp_term.trim().is_empty())
            .map(|t| TermCanon {
                jp_term: t.jp_term.trim().to_string(),
                canonical: t.translated_term.trim().to_string(),
                policy: effective_policy(t),
                forbidden: forbidden_renderings(t)
                    .iter()
                    .map(|f| f.trim().to_string())
                    .filter(|f| !f.is_empty())
                    .collect(),
            })
            .collect();

        let mut allowed: BTreeSet<String> = BTreeSet::new();
        for c in &canons {
            if !c.canonical.is_empty() {
                allowed.insert(c.canonical.clone());
            }
            for (_, rendered) in &c.alts {
                allowed.insert(rendered.clone());
            }
        }
        for t in &term_canons {
            if !t.canonical.is_empty() {
                allowed.insert(t.canonical.clone());
            }
        }

        Self {
            chars: canons,
            terms: term_canons,
            allowed,
            stale_chars,
        }
    }
}

/// Groups of character indices whose JP forms match under the roster
/// matchers (`contains_either`, or equal normalized romaji).
fn duplicate_groups(chars: &[CharCanon]) -> Vec<Vec<usize>> {
    let n = chars.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            let next = parent[x];
            parent[x] = parent[next];
            x = next;
        }
        x
    }
    for i in 0..n {
        for j in (i + 1)..n {
            let same_form = chars[i]
                .jp_forms
                .iter()
                .any(|a| chars[j].jp_forms.iter().any(|b| contains_either(a, b)));
            let same_reading = {
                let (ra, rb) = (
                    norm_romaji(&chars[i].jp_name),
                    norm_romaji(&chars[j].jp_name),
                );
                !ra.is_empty() && ra == rb
            };
            if same_form || same_reading {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().collect()
}

/// Scan one translated chapter's text against the model. `raw` is the
/// chapter's source text when available (anchors JP-form presence).
pub(crate) fn scan_chapter_texts(
    model: &CanonModel,
    vol: u32,
    chapter: u32,
    raw: Option<&str>,
    translated: &str,
) -> Vec<Finding> {
    let raw_nospace: Option<String> =
        raw.map(|r| r.chars().filter(|c| !c.is_whitespace()).collect());
    let mut findings = Vec::new();

    // Per-entity name closures keep the checks readable over shared state.
    let occ = |needle: &str| find_occurrences(translated, needle);

    for c in &model.chars {
        // Stale renderings from duplicate roster entries.
        if let Some(winner) = model.stale_chars.get(&c.id) {
            let anchored = raw.is_some_and(|r| {
                c.jp_forms
                    .iter()
                    .any(|j| jp_present(r, raw_nospace.as_deref(), j))
            });
            if anchored || raw.is_none() {
                for start in occ(&c.canonical) {
                    findings.push(mk(
                        FindingKind::StaleRendering,
                        "character",
                        &c.id,
                        &c.jp_name,
                        &c.canonical,
                        Some(winner.clone()),
                        vol,
                        chapter,
                        translated,
                        start,
                        true,
                    ));
                }
            }
        }

        // Alias misuse, judged per chunk: the wrong form's rendering stands
        // in a chunk while the right form's rendering is absent from it.
        if raw.is_some() {
            let raw = raw.unwrap_or_default();
            let raw_ns = raw_nospace.as_deref();
            let canon_jp_present = c.jp_forms.iter().any(|j| jp_present(raw, raw_ns, j));
            let canon_occ = occ(&c.canonical);
            for (alt_jp, alt_rendered) in &c.alts {
                if alt_rendered == &c.canonical {
                    continue;
                }
                let alt_jp_present = jp_present(raw, raw_ns, alt_jp);
                let alt_occ = occ(alt_rendered);
                let chunk_of = |pos: usize| chunk_at(translated, pos);
                if canon_jp_present && !alt_jp_present {
                    let canon_chunks: BTreeSet<Option<u32>> =
                        canon_occ.iter().map(|&p| chunk_of(p)).collect();
                    for start in &alt_occ {
                        if !canon_chunks.contains(&chunk_of(*start)) {
                            findings.push(mk(
                                FindingKind::AliasInconsistency,
                                "character",
                                &c.id,
                                alt_jp,
                                alt_rendered,
                                Some(c.canonical.clone()),
                                vol,
                                chapter,
                                translated,
                                *start,
                                !c.canonical.is_empty(),
                            ));
                        }
                    }
                } else if alt_jp_present {
                    let alt_chunks: BTreeSet<Option<u32>> =
                        alt_occ.iter().map(|&p| chunk_of(p)).collect();
                    for start in &canon_occ {
                        if !alt_chunks.contains(&chunk_of(*start)) {
                            findings.push(mk(
                                FindingKind::AliasInconsistency,
                                "character",
                                &c.id,
                                alt_jp,
                                &c.canonical,
                                Some(alt_rendered.clone()),
                                vol,
                                chapter,
                                translated,
                                *start,
                                true,
                            ));
                        }
                    }
                }
                let _ = alt_jp_present;
            }
        }
    }

    for t in &model.terms {
        for bad in &t.forbidden {
            // A rendering another entity legitimately owns is not drift here.
            if model.allowed.contains(bad) && bad != &t.canonical {
                continue;
            }
            if bad == &t.canonical {
                continue;
            }
            let expected = match t.policy {
                TermPolicy::ContextDependent => None,
                _ if !t.canonical.is_empty() && !t.forbidden.contains(&t.canonical) => {
                    Some(t.canonical.clone())
                }
                _ => None,
            };
            let fixable = expected.is_some();
            for start in occ(bad) {
                findings.push(mk(
                    FindingKind::ForbiddenRendering,
                    "term",
                    &t.jp_term,
                    &t.jp_term,
                    bad,
                    expected.clone(),
                    vol,
                    chapter,
                    translated,
                    start,
                    fixable,
                ));
            }
        }
    }

    findings.sort_by_key(|f| f.byte_start);
    findings.dedup_by(|a, b| {
        a.kind == b.kind
            && a.entity_id == b.entity_id
            && a.found == b.found
            && a.byte_start == b.byte_start
    });
    findings
}

#[allow(clippy::too_many_arguments)] // private finding constructor; call sites stay positional/readable
fn mk(
    kind: FindingKind,
    entity_kind: &'static str,
    entity_id: &str,
    jp_form: &str,
    found: &str,
    expected: Option<String>,
    vol: u32,
    chapter: u32,
    text: &str,
    byte_start: usize,
    fixable: bool,
) -> Finding {
    let (line_no, excerpt) = line_at(text, byte_start);
    Finding {
        kind,
        entity_kind,
        entity_id: entity_id.to_string(),
        jp_form: jp_form.to_string(),
        found: found.to_string(),
        expected,
        vol,
        chapter,
        chunk: chunk_at(text, byte_start),
        line: line_no,
        byte_start,
        byte_end: byte_start + found.len(),
        excerpt,
        fixable,
    }
}

/// 1-based line number and trimmed, truncated line text for a byte offset.
fn line_at(text: &str, pos: usize) -> (u32, String) {
    let before = &text[..pos.min(text.len())];
    let line_no = before.matches('\n').count() as u32 + 1;
    let start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[pos.min(text.len())..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(text.len());
    let excerpt: String = text[start..end].trim().chars().take(160).collect();
    (line_no, excerpt)
}

/// Chunk index governing a byte offset (last `honya:chunk` marker at or
/// before it), `None` before the first marker.
fn chunk_at(text: &str, pos: usize) -> Option<u32> {
    let mut chunk = None;
    let mut offset = 0usize;
    for line in text.lines() {
        if offset > pos {
            break;
        }
        if let Some(n) = parse_chunk_marker(line) {
            chunk = Some(n);
        }
        offset += line.len() + 1;
    }
    chunk
}

/// True when JP `form` occurs in `raw` (exact, or spacing-collapsed).
fn jp_present(raw: &str, raw_nospace: Option<&str>, form: &str) -> bool {
    let form = form.trim();
    if form.is_empty() {
        return false;
    }
    if raw.contains(form) {
        return true;
    }
    match raw_nospace {
        Some(ns) => {
            let needle: String = form.chars().filter(|c| !c.is_whitespace()).collect();
            !needle.is_empty() && ns.contains(&needle)
        }
        None => false,
    }
}

/// Literal occurrences of `needle` in `text`. ASCII needles get an ASCII
/// word-boundary guard so `Ann` does not match inside `Anna`; non-ASCII
/// needles match as substrings (Thai/CJK text has no word spaces).
pub(crate) fn find_occurrences(text: &str, needle: &str) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = text[from..].find(needle) {
        let start = from + rel;
        if ascii_boundary_ok(text, start, start + needle.len()) {
            out.push(start);
        }
        from = start + needle.len();
    }
    out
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
