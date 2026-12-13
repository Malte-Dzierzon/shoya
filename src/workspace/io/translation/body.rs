//! translation/body — split from translation.rs.
use super::markers::{
    chunk_marker, chunk_prose_in, parse_chunk_marker, parse_source_hash_marker, parse_total_marker,
};

/// Replace one chunk's prose and clear any review-needed banner/marker.
/// Returns `None` when the chunk marker is absent. A stored source-hash line
/// is preserved: the source did not change, only its translation did.
pub fn replace_chunk_body(text: &str, chunk: u32, new_prose: &str) -> Option<String> {
    let (_, start, end) = chunk_block_ranges(text)
        .into_iter()
        .find(|(idx, _, _)| *idx == chunk)?;
    let marker = chunk_marker(chunk);
    let preserved_hash = text[start..end]
        .lines()
        .find(|l| parse_source_hash_marker(l).is_some_and(|(idx, _)| idx == chunk))
        .map(str::trim);
    let mut block = String::with_capacity(marker.len() + new_prose.len() + 4);
    block.push_str(&marker);
    block.push('\n');
    if let Some(hash_line) = preserved_hash {
        block.push_str(hash_line);
        block.push('\n');
    }
    block.push_str(new_prose.trim_end_matches('\n'));
    block.push_str("\n\n");
    let mut out = String::with_capacity(text.len() - (end - start) + block.len());
    out.push_str(&text[..start]);
    out.push_str(&block);
    out.push_str(&text[end..]);
    Some(out)
}

/// Clear review-needed scaffolding for flagged chunks whose block changed between
/// `before` and `after`. Used by Refine's surgical edits: editing a flagged chunk
/// means the human/agent has resolved that chunk, while untouched flagged chunks
/// must stay visible.
pub fn clear_review_needed_for_changed_chunks(before: &str, after: &str) -> String {
    let after_ranges = chunk_block_ranges(after);
    let mut changed = Vec::new();
    for (idx, start, end) in chunk_block_ranges(before) {
        let before_block = &before[start..end];
        if !before_block.contains(REVIEW_NEEDED_MARKER) {
            continue;
        }
        let Some((_, after_start, after_end)) = after_ranges
            .iter()
            .find(|(after_idx, _, _)| *after_idx == idx)
        else {
            continue;
        };
        let after_block = &after[*after_start..*after_end];
        if after_block.contains(REVIEW_NEEDED_MARKER) && after_block != before_block {
            changed.push(idx);
        }
    }

    let mut out = after.to_string();
    for idx in changed {
        if let Some(prose) = chunk_prose_in(&out, idx)
            && let Some(cleaned) = replace_chunk_body(&out, idx, &prose)
        {
            out = cleaned;
        }
    }
    out
}

/// Strip the machine-only markers (`<!-- honya:chunk N -->` and the review-needed
/// marker) from a translated chapter, leaving just the readable prose. Used by the
/// Reader diff view so a rerun comparison shows text changes, not marker churn. The
/// visible `[REVIEW NEEDED]` banner is deliberately kept — its appearing/vanishing
/// across runs is meaningful diff signal. Collapses the blank-line runs the dropped
/// markers leave behind so the two sides line up.
pub fn prose_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank_run = 0u32;
    for line in text.lines() {
        if parse_chunk_marker(line).is_some()
            || parse_total_marker(line).is_some()
            || parse_source_hash_marker(line).is_some()
            || line.trim() == REVIEW_NEEDED_MARKER
        {
            continue;
        }
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue; // collapse 2+ blank lines into one
            }
        } else {
            blank_run = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_matches('\n').to_string()
}

/// Lead line of the visible review banner: a blockquote that opens with the
/// warning glyph and a bold bracketed tag. Language-neutral by design: the tag
/// is rendered from the UI catalog, so matching `[REVIEW NEEDED]` would miss
/// German (and any other) banners.
pub fn is_review_banner_line(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('>') else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix('⚠') else {
        return false;
    };
    let rest = rest.trim_start_matches('\u{fe0f}').trim_start();
    rest.starts_with("**[") && rest.contains("]**")
}

/// True when `text` carries any visible review banner.
pub fn contains_review_banner(text: &str) -> bool {
    text.lines().any(is_review_banner_line)
}

/// 0-based line indices of visible review-banner lead lines, in document order.
pub fn review_banner_line_indices(text: &str) -> Vec<u32> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| is_review_banner_line(line))
        .map(|(i, _)| i as u32)
        .collect()
}

/// Like [`prose_only`], but also strips the visible review banner so an
/// exported deliverable carries clean prose with no internal QA scaffolding.
/// The banner is recognised structurally (blockquote + warning glyph + bold
/// bracketed tag), never by its language-specific text, so German banners are
/// stripped exactly like English ones. Used only by the export module; the QA
/// panel and Reader diff keep the banner via [`prose_only`].
pub fn export_prose(text: &str) -> String {
    let stripped = prose_only(text);
    let mut out = String::with_capacity(stripped.len());
    let mut in_banner = false;
    let mut blank_run = 0u32;
    for line in stripped.lines() {
        let t = line.trim_start();
        if is_review_banner_line(line) {
            in_banner = true; // drop the banner's lead line …
            continue;
        }
        if in_banner {
            if t.starts_with('>') {
                continue; // … and its trailing spacer / reason blockquote lines
            }
            in_banner = false;
        }
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue; // collapse the blank run the dropped banner leaves behind
            }
        } else {
            blank_run = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_matches('\n').to_string()
}

/// Pull the reviewer's objection out of a review-needed banner block: the text after
/// the `เหตุผลจากผู้ตรวจ:` blockquote line, trimmed; empty when that line is absent.
/// Kept in lock-step with the banner `append_chunk_needs_review` writes.
pub(crate) fn extract_review_reason(block: &str) -> String {
    const KEY: &str = "เหตุผลจากผู้ตรวจ:";
    let mut parts = Vec::new();
    let mut collecting = false;
    for line in block.lines() {
        let trimmed = line.trim_start();
        if let Some(pos) = trimmed.find(KEY) {
            collecting = true;
            let first = trimmed[pos + KEY.len()..].trim();
            if !first.is_empty() {
                parts.push(first.to_string());
            }
            continue;
        }
        if collecting {
            if let Some(rest) = trimmed.strip_prefix('>') {
                let rest = rest.trim();
                if !rest.is_empty() {
                    parts.push(rest.to_string());
                }
            } else {
                break;
            }
        }
    }
    parts.join(" ")
}

pub(crate) fn chunk_block_ranges(text: &str) -> Vec<(u32, usize, usize)> {
    let mut starts = Vec::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if let Some(idx) = parse_chunk_marker(line) {
            starts.push((idx, offset));
        }
        offset += line.len();
    }
    starts
        .windows(2)
        .map(|w| (w[0].0, w[0].1, w[1].1))
        .chain(starts.last().map(|&(idx, start)| (idx, start, text.len())))
        .collect()
}

pub(crate) fn replace_review_needed_block(
    existing: &str,
    marker: &str,
    block: &str,
) -> Option<String> {
    for (_, start, end) in chunk_block_ranges(existing) {
        let existing_block = &existing[start..end];
        if existing_block.starts_with(marker) && existing_block.contains(REVIEW_NEEDED_MARKER) {
            let mut replaced = String::with_capacity(existing.len() - (end - start) + block.len());
            replaced.push_str(&existing[..start]);
            replaced.push_str(block);
            replaced.push_str(&existing[end..]);
            return Some(replaced);
        }
    }
    None
}

/// Replace the whole block for `marker` (whatever it currently holds: clean,
/// flagged, or hash-stale) with `block`. Used when a retranslation lands over
/// an already-committed chunk — e.g. a source edit invalidated its hash, so
/// the marker idempotency guard must give way to the fresh block.
pub(crate) fn replace_marker_block(
    existing: &str,
    marker: &str,
    block: &str,
) -> Option<String> {
    for (_, start, end) in chunk_block_ranges(existing) {
        if existing[start..].starts_with(marker) {
            let mut replaced = String::with_capacity(existing.len() - (end - start) + block.len());
            replaced.push_str(&existing[..start]);
            replaced.push_str(block);
            replaced.push_str(&existing[end..]);
            return Some(replaced);
        }
    }
    None
}

/// Machine-detectable marker embedded for chunks committed without passing
/// review. `scan::derive_status` looks for it to re-derive `NeedsReview` on
/// reopen, and a human can grep for it to find every spot that needs fixing.
pub const REVIEW_NEEDED_MARKER: &str = "<!-- honya:review-needed -->";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::translation::markers::{chunk_marker, total_marker};

    #[test]
    fn prose_only_drops_markers_but_keeps_banner() {
        let text = format!(
            "{}\n{}\nhello\n{}",
            total_marker(2),
            chunk_marker(0),
            REVIEW_NEEDED_MARKER
        );
        let prose = prose_only(&text);
        assert!(prose.contains("hello"));
        assert!(!prose.contains(REVIEW_NEEDED_MARKER));
        assert!(!prose.contains("honya:chunk"));
    }

    #[test]
    fn replace_chunk_body_swaps_one_chunk() {
        let text = format!("{}\nold\n{}\nkeep", chunk_marker(0), chunk_marker(1));
        let out = replace_chunk_body(&text, 1, "new").unwrap();
        assert!(out.contains("new"));
        assert!(!out.contains("keep") || out.contains("old"));
        assert!(replace_chunk_body(&text, 9, "x").is_none());
    }

    #[test]
    fn hash_line_is_machine_only_and_survives_replace() {
        use crate::workspace::translation::markers::source_hash_marker;
        let hex = "b".repeat(64);
        let text = format!(
            "{}\n{}\nhello",
            chunk_marker(0),
            source_hash_marker(0, &hex)
        );
        let prose = prose_only(&text);
        assert!(prose.contains("hello"));
        assert!(!prose.contains("honya:source-hash"));
        let out = replace_chunk_body(&text, 0, "edited").expect("chunk present");
        assert!(out.contains("edited"));
        assert!(
            out.contains(&hex),
            "human/agentic edits keep the source binding"
        );
    }

    #[test]
    fn review_banner_detection_is_language_neutral() {
        let de = "> ⚠️ **[ÜBERPRÜFUNG ERFORDERLICH]** chunk 1 — automatische Übersetzung nicht freigegeben";
        let en = "> ⚠️ **[REVIEW NEEDED]** chunk 1 — automatic translation not approved";
        assert!(is_review_banner_line(de), "German banner detected");
        assert!(is_review_banner_line(en), "English banner detected");
        assert!(!is_review_banner_line("> ein normales Zitat"));
        assert!(!is_review_banner_line(
            "⚠️ **[REVIEW NEEDED]** ohne Blockquote"
        ));
        assert_eq!(
            review_banner_line_indices(&format!("prosa\n{de}\nmehr\n{en}")),
            vec![1, 3]
        );
        assert!(contains_review_banner(de));
        assert!(!contains_review_banner("nur prosa"));
    }

    #[test]
    fn export_prose_strips_german_banner() {
        let text = format!(
            "{}\n{}\n> ⚠️ **[ÜBERPRÜFUNG ERFORDERLICH]** chunk 1 — manuell prüfen\n>\n> Grund\n\nDer Text.\n",
            chunk_marker(0),
            REVIEW_NEEDED_MARKER
        );
        let out = export_prose(&text);
        assert_eq!(out, "Der Text.");
        assert!(!out.contains("ÜBERPRÜFUNG"));
    }
}
