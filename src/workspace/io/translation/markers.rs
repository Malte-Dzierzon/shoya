//! translation/markers — split from translation.rs.
use super::body::{REVIEW_NEEDED_MARKER, chunk_block_ranges, export_prose, extract_review_reason};
use crate::model::TargetLanguage;
use std::collections::{BTreeMap, BTreeSet};

/// Inner payload of a marker line `prefix N suffix` (trimmed at both ends).
fn marker_inner<'a>(line: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    line.trim()
        .strip_prefix(prefix)?
        .strip_suffix(suffix)
        .map(str::trim)
}
const CHUNK_MARKER_PREFIX: &str = "<!-- honya:chunk ";

const CHUNK_MARKER_SUFFIX: &str = " -->";

const TOTAL_MARKER_PREFIX: &str = "<!-- honya:chunks-total ";

const TOTAL_MARKER_SUFFIX: &str = " -->";

/// Per-chunk source binding, written on the line right after the chunk marker:
/// `<!-- honya:source-hash N <sha256-hex> -->`. Old marker-only files simply
/// lack this line and read back as hash-absent (never silently trusted).
const SOURCE_HASH_MARKER_PREFIX: &str = "<!-- honya:source-hash ";

const SOURCE_HASH_MARKER_SUFFIX: &str = " -->";

pub(crate) fn chunk_marker(n: u32) -> String {
    format!("{CHUNK_MARKER_PREFIX}{n}{CHUNK_MARKER_SUFFIX}")
}

pub(crate) fn total_marker(n: u32) -> String {
    format!("{TOTAL_MARKER_PREFIX}{n}{TOTAL_MARKER_SUFFIX}")
}

/// Build a `<!-- honya:source-hash N <hex> -->` line binding chunk `N` to the
/// `source_chunk_hash` of the source text it was translated from.
pub fn source_hash_marker(n: u32, hex: &str) -> String {
    format!("{SOURCE_HASH_MARKER_PREFIX}{n} {hex}{SOURCE_HASH_MARKER_SUFFIX}")
}

/// Parse a `<!-- honya:source-hash N <hex> -->` line. Returns the chunk index
/// and the stored hex. `None` for any other line (including legacy
/// marker-only files, which simply have no such line).
pub fn parse_source_hash_marker(line: &str) -> Option<(u32, String)> {
    let inner = marker_inner(line, SOURCE_HASH_MARKER_PREFIX, SOURCE_HASH_MARKER_SUFFIX)?;
    let mut parts = inner.split_whitespace();
    let idx: u32 = parts.next()?.parse().ok()?;
    let hex = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((idx, hex.to_string()))
}

/// Every stored per-chunk source hash in chapter text (last wins per chunk).
/// Legacy marker-only files yield an empty map — hash-absent, never trusted.
pub fn chunk_source_hashes_in(text: &str) -> BTreeMap<u32, String> {
    text.lines().filter_map(parse_source_hash_marker).collect()
}

/// Resume identity of one committed chunk: the conditions it was
/// translated under, bound into its stored source hash.
///
/// The chunk's actual slice — its index plus its exact text — encodes the
/// boundaries the chunking really produced (including whatever target the
/// token-budget manager learned for the run). The configured soft target
/// is deliberately NOT part of the key: it only steers chunking, and
/// binding it would invalidate every chunk when the learned target moves
/// even where the realized slices are unchanged. A translator-model or
/// style switch, by contrast, must invalidate: silently resuming chunks
/// written by another model or under another style stand is data loss.
///
/// Bound (U6): source language (effective code), translator effort and
/// the prompt/schema version — the same discriminator values the TM
/// exact key uses, so a language, effort or prompt-pack switch cannot
/// hide behind resume. Deliberately NOT bound (OQ5): the volume bible,
/// glossary/characters, continuity and POV. Those change constantly
/// while a volume is being learned; binding them would invalidate every
/// committed chunk on the next run (invalidation flood) for context a
/// clean chunk already absorbed. The TM exact key remains the stricter
/// path for chunks that are actually re-dispatched.
///
/// Adding the U6 fields changes every hash: pre-U6 stored hashes (which
/// covered fewer fields) never match a recomputed key, so legacy marker
/// files retranslate their chunks instead of silently skipping them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkResumeKey<'a> {
    pub chunk_index: u32,
    pub translator_model: &'a str,
    pub style_fingerprint: &'a str,
    pub target_language: TargetLanguage,
    /// Effective source-language code (`source_language.effective()`).
    pub source_code: &'a str,
    /// Translator effort discriminator (`""` when unset).
    pub effort: &'a str,
    /// `llm::translation_memory::prompt_version(system, schema)` value.
    pub prompt_version: &'a str,
}

/// SHA-256 fingerprint of a STYLE.md stand (empty input = no style file).
pub fn style_fingerprint(style_text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(style_text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Hash binding one chunk slice to its [`ChunkResumeKey`]: exact source
/// text (the realized boundaries), index, translator model, style
/// fingerprint, target language, effective source language, translator
/// effort and prompt version. Any of those changing must invalidate
/// the stored chunk on resume.
pub fn source_chunk_hash(source_text: &str, key: &ChunkResumeKey<'_>) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(key.chunk_index.to_le_bytes());
    hasher.update([0x00]);
    hasher.update(source_text.as_bytes());
    hasher.update([0x00]);
    hasher.update(key.translator_model.as_bytes());
    hasher.update([0x00]);
    hasher.update(key.style_fingerprint.as_bytes());
    hasher.update([0x00]);
    hasher.update(key.target_language.code().as_bytes());
    hasher.update([0x00]);
    hasher.update(key.source_code.as_bytes());
    hasher.update([0x00]);
    hasher.update(key.effort.as_bytes());
    hasher.update([0x00]);
    hasher.update(key.prompt_version.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Committed, review-clean chunks whose stored source hash still matches
/// the current sources under the current translator model, style stand,
/// languages, effort and prompt version. Hash-absent entries (legacy
/// files), mismatches (edited source, shifted boundaries, model/style/
/// language/effort/prompt change) and indices with no current source
/// all drop out, so the next run retranslates exactly those.
#[allow(clippy::too_many_arguments)]
pub fn hash_verified_clean_indices(
    text: &str,
    sources: &[(u32, &str)],
    translator_model: &str,
    style_fp: &str,
    target_language: TargetLanguage,
    source_code: &str,
    effort: &str,
    prompt_version: &str,
) -> BTreeSet<u32> {
    let committed = committed_chunk_indices_in(text);
    let needs_review = review_needed_chunk_indices_in(text);
    let stored = chunk_source_hashes_in(text);
    let current: BTreeMap<u32, &str> = sources.iter().copied().collect();
    committed
        .difference(&needs_review)
        .copied()
        .filter(|idx| {
            let (Some(source), Some(hex)) = (current.get(idx), stored.get(idx)) else {
                return false;
            };
            let key = ChunkResumeKey {
                chunk_index: *idx,
                translator_model,
                style_fingerprint: style_fp,
                target_language,
                source_code,
                effort,
                prompt_version,
            };
            hex == &source_chunk_hash(source, &key)
        })
        .collect()
}

/// Parse a `<!-- honya:chunks-total N -->` line.
pub fn parse_total_marker(line: &str) -> Option<u32> {
    marker_inner(line, TOTAL_MARKER_PREFIX, TOTAL_MARKER_SUFFIX)?
        .parse()
        .ok()
}

/// The expected chunk count recorded by the pipeline at chunking time, if any.
/// Lets `scan::derive_status` tell a finished chapter from one whose run stopped
/// or failed partway (the last marker wins if the file somehow has several).
pub fn total_chunks_in(text: &str) -> Option<u32> {
    text.lines().filter_map(parse_total_marker).next_back()
}

/// Parse a `<!-- honya:chunk N -->` line, returning its 0-based chunk index. Public
/// so the Reader can map a TH line back to the chunk it belongs to (source align).
pub fn parse_chunk_marker(line: &str) -> Option<u32> {
    marker_inner(line, CHUNK_MARKER_PREFIX, CHUNK_MARKER_SUFFIX)?
        .parse()
        .ok()
}

/// Return every committed chunk index found in translated chapter text.
///
/// The pipeline uses this to resume a failed run without spending tokens on
/// chunks that already landed on disk. A set (rather than a count) matters: old
/// or hand-edited files can have gaps, and resume must skip only the chunks whose
/// exact marker is present.
pub fn committed_chunk_indices_in(text: &str) -> BTreeSet<u32> {
    text.lines().filter_map(parse_chunk_marker).collect()
}

/// Everything the shelf scan derives from one translated chapter, computed in
/// a single pass over its chunk blocks (see [`scan_chapter_markers`]).
#[derive(Debug, Default)]
pub struct ChapterScan {
    pub total: Option<u32>,
    pub committed: BTreeSet<u32>,
    pub review_needed: BTreeSet<u32>,
    pub skipped: BTreeSet<u32>,
    /// The review-needed marker occurs anywhere in the text (status derivation
    /// checks the whole file, not only committed blocks).
    pub has_review_needed: bool,
}

/// Single-pass scan for status/count derivation: committed indices come from
/// the chunk blocks themselves; review-needed and skipped are settled per
/// block in the same walk.
pub fn scan_chapter_markers(text: &str) -> ChapterScan {
    let mut scan = ChapterScan {
        total: total_chunks_in(text),
        has_review_needed: text.contains(REVIEW_NEEDED_MARKER),
        ..Default::default()
    };
    for (idx, start, end) in chunk_block_ranges(text) {
        scan.committed.insert(idx);
        let block = &text[start..end];
        if !block.contains(REVIEW_NEEDED_MARKER) {
            continue;
        }
        scan.review_needed.insert(idx);
        // The visible banner is blockquote + markers, not prose: strip it before
        // deciding whether the flagged commit salvaged any translation.
        let prose = block
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with('>')
                    || t.contains("honya:chunk")
                    || t.contains("honya:review-needed")
                    || t.contains("honya:chunks-total")
                    || t.contains("honya:source-hash"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        if prose.trim().is_empty() {
            scan.skipped.insert(idx);
        }
    }
    scan
}

/// Return chunk indices whose committed block still carries the review-needed
/// marker. These chunks are *not* clean for resume purposes: a later run should
/// retranslate them and replace the flagged block.
pub fn review_needed_chunk_indices_in(text: &str) -> BTreeSet<u32> {
    scan_chapter_markers(text).review_needed
}

/// For each chunk still flagged review-needed, return `(chunk_index, reason)` where
/// `reason` is the reviewer's final objection lifted from the in-file banner (empty
/// when the banner carries no reason line). Drives the QA panel; the chunk order is
/// document order, matching `review_needed_chunk_indices_in`.
pub fn review_needed_details_in(text: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for (idx, start, end) in chunk_block_ranges(text) {
        let block = &text[start..end];
        if block.contains(REVIEW_NEEDED_MARKER) {
            out.push((idx, extract_review_reason(block)));
        }
    }
    out
}

/// 0-based line index of a chunk marker, in the Reader's Thai line space.
pub fn chunk_marker_line_in(text: &str, chunk: u32) -> Option<u32> {
    text.lines()
        .position(|l| parse_chunk_marker(l) == Some(chunk))
        .map(|i| i as u32)
}

/// Readable translated prose for `chunk`, with shoya markers and review banner stripped.
/// Returns `None` when the chunk marker is absent.
pub fn chunk_prose_in(text: &str, chunk: u32) -> Option<String> {
    chunk_block_ranges(text)
        .into_iter()
        .find(|(idx, _, _)| *idx == chunk)
        .map(|(_, start, end)| export_prose(&text[start..end]))
}

/// Active review reason for `chunk`; `Some("")` means flagged with no reason line.
pub fn chunk_review_reason_in(text: &str, chunk: u32) -> Option<String> {
    chunk_block_ranges(text)
        .into_iter()
        .find(|(idx, _, _)| *idx == chunk)
        .filter(|(_, start, end)| text[*start..*end].contains(REVIEW_NEEDED_MARKER))
        .map(|(_, start, end)| extract_review_reason(&text[start..end]))
}

/// Return the indices of review-needed chunks that were *skipped*: committed with
/// the flag but no usable Thai (only the marker + `[REVIEW NEEDED]` banner). A
/// chapter with any of these is partially translated, not merely unreviewed. We
/// reuse [`export_prose`], which strips the markers and the banner, and treat an
/// empty remainder as "no translation landed".
pub fn skipped_chunk_indices_in(text: &str) -> BTreeSet<u32> {
    scan_chapter_markers(text).skipped
}

/// Count of skipped (empty) review-needed chunks — see [`skipped_chunk_indices_in`].
pub fn skipped_chunk_count_in(text: &str) -> u32 {
    skipped_chunk_indices_in(text).len() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_marker_round_trip() {
        assert_eq!(parse_total_marker(&total_marker(7)), Some(7));
        assert_eq!(parse_total_marker("plain"), None);
        assert_eq!(
            total_chunks_in(&format!("{}\nbody", total_marker(3))),
            Some(3)
        );
    }

    #[test]
    fn chunk_marker_parses_and_indexes() {
        let text = format!("{}\na\n{}\nb", chunk_marker(0), chunk_marker(2));
        assert_eq!(parse_chunk_marker(&chunk_marker(2)), Some(2));
        assert_eq!(committed_chunk_indices_in(&text), BTreeSet::from([0, 2]));
    }

    #[test]
    fn source_hash_marker_round_trip() {
        let hex = "a".repeat(64);
        let line = source_hash_marker(3, &hex);
        assert_eq!(parse_source_hash_marker(&line), Some((3, hex.clone())));
        assert_eq!(parse_source_hash_marker("plain"), None);
        assert_eq!(parse_source_hash_marker(&chunk_marker(3)), None);
        // Malformed variants never parse as a hash.
        assert_eq!(
            parse_source_hash_marker("<!-- honya:source-hash 3 short -->"),
            None
        );
        assert_eq!(
            parse_source_hash_marker("<!-- honya:source-hash x z -->"),
            None
        );
        // Legacy marker-only files read back as hash-absent.
        let legacy = format!("{}\ntext", chunk_marker(0));
        assert!(chunk_source_hashes_in(&legacy).is_empty());
    }

    fn key<'a>(
        idx: u32,
        model: &'a str,
        style: &'a str,
        lang: TargetLanguage,
    ) -> ChunkResumeKey<'a> {
        ChunkResumeKey {
            chunk_index: idx,
            translator_model: model,
            style_fingerprint: style,
            target_language: lang,
            source_code: "ja",
            effort: "",
            prompt_version: "prompt-a",
        }
    }

    fn clean(
        text: &str,
        sources: &[(u32, &str)],
        model: &str,
        style: &str,
        lang: TargetLanguage,
    ) -> BTreeSet<u32> {
        hash_verified_clean_indices(text, sources, model, style, lang, "ja", "", "prompt-a")
    }

    #[test]
    fn source_chunk_hash_binds_slice_index_model_style_and_language() {
        use crate::model::TargetLanguage;
        let de = TargetLanguage::German;
        let base = source_chunk_hash("source", &key(0, "model-a", "style-a", de));
        assert_eq!(base.len(), 64);
        assert_eq!(
            source_chunk_hash("source", &key(0, "model-a", "style-a", de)),
            base,
            "deterministic"
        );
        assert_ne!(
            source_chunk_hash("edited", &key(0, "model-a", "style-a", de)),
            base,
            "source edit invalidates"
        );
        assert_ne!(
            source_chunk_hash("source", &key(1, "model-a", "style-a", de)),
            base,
            "shifted boundary (same text, next index) invalidates"
        );
        assert_ne!(
            source_chunk_hash("source", &key(0, "model-b", "style-a", de)),
            base,
            "translator model switch invalidates"
        );
        assert_ne!(
            source_chunk_hash("source", &key(0, "model-a", "style-b", de)),
            base,
            "style stand change invalidates"
        );
        assert_ne!(
            source_chunk_hash(
                "source",
                &key(0, "model-a", "style-a", TargetLanguage::English)
            ),
            base,
            "target language change invalidates"
        );
    }

    #[test]
    fn source_chunk_hash_binds_source_effort_and_prompt_version() {
        use crate::model::TargetLanguage;
        let de = TargetLanguage::German;
        let base_key = key(0, "model-a", "style-a", de);
        let base = source_chunk_hash("source", &base_key);
        for changed in [
            ChunkResumeKey {
                source_code: "en",
                ..base_key
            },
            ChunkResumeKey {
                source_code: "ko",
                ..base_key
            },
            ChunkResumeKey {
                effort: "high",
                ..base_key
            },
            ChunkResumeKey {
                prompt_version: "prompt-b",
                ..base_key
            },
        ] {
            assert_ne!(
                source_chunk_hash("source", &changed),
                base,
                "changed key field must invalidate: {changed:?}"
            );
        }
        assert_eq!(
            source_chunk_hash("source", &base_key),
            base,
            "identical key stays clean"
        );
    }

    #[test]
    fn pre_u6_hash_without_new_fields_never_verifies() {
        // Pre-U6 stored hashes covered only index/text/model/style/
        // target. Recomputed U6 keys append source/effort/prompt, so a
        // legacy hash can never match — the chunk retranslates once
        // instead of being silently skipped.
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(0u32.to_le_bytes());
        hasher.update([0x00]);
        hasher.update(b"source");
        hasher.update([0x00]);
        hasher.update(b"model-a");
        hasher.update([0x00]);
        hasher.update(b"style-a");
        hasher.update([0x00]);
        hasher.update(TargetLanguage::German.code().as_bytes());
        let legacy: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let text = format!(
            "{}\n{}\n{}",
            chunk_marker(0),
            source_hash_marker(0, &legacy),
            "t0"
        );
        assert!(
            clean(
                &text,
                &[(0, "source")],
                "model-a",
                "style-a",
                TargetLanguage::German
            )
            .is_empty(),
            "pre-U6 hash must not verify under the U6 key"
        );
    }

    #[test]
    fn b10_resume_identity_ignores_chunking_soft_target() {
        // B10: the key carries no configured/learned soft target at all —
        // the realized slice (index + exact text) is the identity, so a
        // target change that leaves a slice unchanged keeps it clean.
        use crate::model::TargetLanguage;
        let lang = TargetLanguage::German;
        let stored = source_chunk_hash("source", &key(0, "model-a", "style-a", lang));
        let text = format!(
            "{total}\n{m0}\n{h}\nt0",
            total = total_marker(1),
            m0 = chunk_marker(0),
            h = source_hash_marker(0, &stored),
        );
        let clean_set = clean(&text, &[(0, "source")], "model-a", "style-a", lang);
        assert_eq!(
            clean_set,
            BTreeSet::from([0]),
            "identical slice stays clean"
        );
        let clean_set = clean(&text, &[(0, "source")], "model-b", "style-a", lang);
        assert!(clean_set.is_empty(), "model switch drops the chunk");
        let clean_set = clean(&text, &[(0, "source")], "model-a", "style-b", lang);
        assert!(clean_set.is_empty(), "style switch drops the chunk");
        // U6: source-language, effort and prompt-version switches drop it too.
        for (src_code, effort, prompt) in [
            ("en", "", "prompt-a"),
            ("ja", "high", "prompt-a"),
            ("ja", "", "prompt-b"),
        ] {
            assert!(
                hash_verified_clean_indices(
                    &text,
                    &[(0, "source")],
                    "model-a",
                    "style-a",
                    lang,
                    src_code,
                    effort,
                    prompt
                )
                .is_empty(),
                "switch {src_code}/{effort}/{prompt} drops the chunk"
            );
        }
    }

    #[test]
    fn hash_verified_clean_keeps_only_matching_chunks() {
        use crate::model::TargetLanguage;
        let lang = TargetLanguage::German;
        let h0 = source_chunk_hash("s0", &key(0, "model-a", "style-a", lang));
        let h1 = source_chunk_hash("s1", &key(1, "model-a", "style-a", lang));
        let text = format!(
            "{total}\n{m0}\n{h0}\nt0\n{m1}\n{h1}\nt1\n{m2}\nt2",
            total = total_marker(3),
            m0 = chunk_marker(0),
            h0 = source_hash_marker(0, &h0),
            m1 = chunk_marker(1),
            h1 = source_hash_marker(1, &h1),
            m2 = chunk_marker(2),
        );
        // Chunk 0 matches, chunk 1 source edited, chunk 2 hash-absent.
        let clean_set = clean(
            &text,
            &[(0, "s0"), (1, "s1 edited"), (2, "s2")],
            "model-a",
            "style-a",
            lang,
        );
        assert_eq!(clean_set, BTreeSet::from([0]));
    }
}
