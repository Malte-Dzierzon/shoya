//! translation/io — split from translation.rs.
use super::body::{
    REVIEW_NEEDED_MARKER, chunk_block_ranges, replace_marker_block, replace_review_needed_block,
};
use super::markers::{
    chunk_marker, chunk_source_hashes_in, parse_total_marker, source_hash_marker, total_chunks_in,
    total_marker,
};
use crate::agents::audit::FindingKind;
use crate::model::TargetLanguage;
use crate::workspace::Workspace;
use crate::workspace::io::data_block::atomic_write;

/// Drop chunk blocks that a shrinking `total` orphaned: index >= `total` can
/// no longer belong to the current chunking. Only hash-bound blocks are
/// removed — a stored source-hash line proves the block is machine-committed
/// output of the old chunking (stale by construction at an out-of-range
/// index). Hash-absent legacy blocks stay: without that proof, deleting them
/// here could destroy the only copy of hand-kept text.
fn strip_hash_bound_orphans(text: &str, total: u32) -> String {
    let ranges = chunk_block_ranges(text);
    if !ranges.iter().any(|(idx, _, _)| *idx >= total) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut removed = false;
    for (idx, start, end) in ranges {
        let stale = idx >= total && chunk_source_hashes_in(&text[start..end]).contains_key(&idx);
        if stale {
            out.push_str(&text[cursor..start]);
            cursor = end;
            removed = true;
        }
    }
    if !removed {
        return text.to_string();
    }
    out.push_str(&text[cursor..]);
    out
}

/// Record the chapter's expected chunk count in its translated file so that,
/// after a stop or crash, the resting status can be derived as partial rather
/// than done. Idempotent; if a previous run recorded a different total (chunk
/// config changed), the old marker is replaced and hash-bound orphan blocks
/// at idx >= the new total are stripped so
/// dead text from the old chunking cannot migrate into export.
pub async fn record_total_chunks(ws: &Workspace, chapter: u32, total: u32) -> std::io::Result<()> {
    let path = ws.translated(chapter);
    let existing = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let cleaned = strip_hash_bound_orphans(&existing, total);
    match total_chunks_in(&cleaned) {
        Some(n) if n == total => {
            if cleaned != existing {
                // Crash-safe write; this file is the resume substrate.
                crate::workspace::io::data_block::atomic_write(&path, &cleaned)
            } else {
                Ok(())
            }
        }
        Some(_) => {
            let marker = total_marker(total);
            let mut out = String::with_capacity(cleaned.len());
            for (i, line) in cleaned.lines().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                if parse_total_marker(line).is_some() {
                    out.push_str(&marker);
                } else {
                    out.push_str(line);
                }
            }
            if cleaned.ends_with('\n') {
                out.push('\n');
            }
            // Crash-safe write; this file is the resume substrate.
            crate::workspace::io::data_block::atomic_write(&path, &out)
        }
        None => {
            // Crash-safe create-or-append: read-modify-atomic_write instead of
            // an O_APPEND handle, so a kill mid-write leaves old-or-new, never
            // a torn tail. Single-writer per chapter (serial loop / ordered
            // commit), so the read-modify-write is race-free.
            let mut out = cleaned;
            let mut block = total_marker(total);
            block.push_str("\n\n");
            out.push_str(&block);
            crate::workspace::io::data_block::atomic_write(&path, &out)
        }
    }
}

/// Reviewer-reason sidecar: the chapter file keeps only the one-line
/// `[REVIEW NEEDED]` banner; the full reviewer reason lives here so QA and the
/// Reader keep the detail without re-polluting the chapter text. Chunks are
/// 0-based, matching `review_needed_details_in`.
fn review_reasons_path(ws: &Workspace, chapter: u32) -> std::path::PathBuf {
    ws.vol_dir.join(format!("review-reasons-{chapter:02}.json"))
}

/// Persist a reviewer reason for a flagged chunk (best-effort; the banner in
/// the chapter file is the durable flag, this is the detail).
pub fn write_review_reason(
    ws: &Workspace,
    chapter: u32,
    chunk_idx: u32,
    reason: &str,
) -> std::io::Result<()> {
    let path = review_reasons_path(ws, chapter);
    let mut map: std::collections::BTreeMap<String, String> =
        crate::workspace::io::data_block::read_json_or_default(&path);
    map.insert(chunk_idx.to_string(), reason.to_string());
    crate::workspace::io::data_block::atomic_write_json(&path, &map)
}

/// Sidecar counterpart to `chunk_review_reason_in`: `""` when absent.
pub fn read_review_reason(ws: &Workspace, chapter: u32, chunk_idx: u32) -> String {
    crate::workspace::io::data_block::read_json_or_default::<
        std::collections::BTreeMap<String, String>,
    >(&review_reasons_path(ws, chapter))
    .get(&chunk_idx.to_string())
    .cloned()
    .unwrap_or_default()
}

/// Append a pre-built `block` to `chapter`'s translated file, guarded by
/// `marker` for idempotency. Returns bytes written (0 when `marker` is already
/// present, i.e. a replay no-op). `existing` is the caller's already-read
/// file content when it has one (`append_chunk_with_hash` passes its guard
/// read through, marker absent there); `None` reads the file here — exactly
/// once either way, the same content serving the marker check and the
/// append base. A failed read means an empty base, as before.
async fn append_guarded(
    ws: &Workspace,
    chapter: u32,
    marker: &str,
    block: &str,
    existing: Option<String>,
) -> std::io::Result<usize> {
    let path = ws.translated(chapter);
    let existing = match existing {
        Some(content) => Some(content),
        None => tokio::fs::read_to_string(&path).await.ok(),
    };

    // Idempotency: skip if the chunk's marker already exists, except when the
    // existing block is a prior review-needed commit. In that case a successful
    // retranslation must replace the flagged block so the chapter can become
    // clean/done again instead of staying NeedsReview forever.
    if let Some(existing) = &existing
        && existing.contains(marker)
    {
        if let Some(replaced) = replace_review_needed_block(existing, marker, block) {
            // Crash-safe overwrite; this file is the resume substrate.
            atomic_write(&path, &replaced)?;
        }
        return Ok(0);
    }

    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    // Crash-safe append (M10): read-modify-atomic_write instead of an O_APPEND
    // handle, so a kill mid-write leaves old-or-new, never a torn tail. Plain
    // concatenation is byte-identical to appending. Single-writer per chapter
    // (serial loop / ordered commit), so the read-modify-write is race-free.
    let mut out = existing.unwrap_or_default();
    out.push_str(block);
    atomic_write(&path, &out)?;
    Ok(block.len())
}

/// Append chunk `chunk_index` of `chapter`, guarded by its marker. Returns bytes
/// written (0 when the chunk was already present, i.e. a no-op). Legacy
/// marker-only write kept for tool/test callers; the pipeline binds hashes
/// via [`append_chunk_with_hash`], so these read back as hash-absent.
pub async fn append_chunk(
    ws: &Workspace,
    chapter: u32,
    chunk_index: u32,
    translated_text: &str,
) -> std::io::Result<usize> {
    let marker = chunk_marker(chunk_index);

    // Trailing blank line keeps successive chunks separated.
    let mut block = String::with_capacity(translated_text.len() + marker.len() + 4);
    block.push_str(&marker);
    block.push('\n');
    block.push_str(translated_text.trim_end_matches('\n'));
    block.push_str("\n\n");

    append_guarded(ws, chapter, &marker, &block, None).await
}

/// Append chunk `chunk_index` bound to `source_hash` (see
/// `markers::source_chunk_hash`). The hash line rides right after the chunk
/// marker inside the same appended block, so the write stays single-file
/// atomic and resume can tell a stale chunk from a fresh one. Unlike the
/// legacy path, a retranslation over a hash-stale (or flagged) block replaces
/// it in place, so an edited source upgrades the file instead of no-op'ing
/// behind the marker guard. A verbatim replay still returns 0.
pub async fn append_chunk_with_hash(
    ws: &Workspace,
    chapter: u32,
    chunk_index: u32,
    translated_text: &str,
    source_hash: &str,
) -> std::io::Result<usize> {
    let marker = chunk_marker(chunk_index);
    let hash_line = source_hash_marker(chunk_index, source_hash);

    // Trailing blank line keeps successive chunks separated.
    let mut block =
        String::with_capacity(translated_text.len() + marker.len() + hash_line.len() + 5);
    block.push_str(&marker);
    block.push('\n');
    block.push_str(&hash_line);
    block.push('\n');
    block.push_str(translated_text.trim_end_matches('\n'));
    block.push_str("\n\n");

    let existing = tokio::fs::read_to_string(ws.translated(chapter)).await.ok();
    if let Some(existing) = &existing
        && existing.contains(&marker)
    {
        // Same source hash already on disk: a replay, keep the first write.
        // (Legacy marker idempotency, now bound to the source identity.)
        if super::markers::chunk_source_hashes_in(existing)
            .get(&chunk_index)
            .is_some_and(|stored| stored == source_hash)
        {
            return Ok(0);
        }
        if existing.contains(&block) {
            return Ok(0);
        }
        // Crash-safe overwrite; this file is the resume substrate.
        if let Some(replaced) = replace_marker_block(existing, &marker, &block) {
            atomic_write(&ws.translated(chapter), &replaced)?;
            return Ok(block.len());
        }
        return Ok(0);
    }

    // Marker absent in `existing` (or the file is unreadable/absent, which
    // `append_guarded` treats as an empty base): hand the single read
    // through instead of re-reading twice on the miss path.
    append_guarded(ws, chapter, &marker, &block, existing).await
}

/// Append the last (unapproved) attempt for a chunk that exhausted its review
/// retries, flagged so the chapter still completes and a human can find and fix
/// it later. Writes the chunk marker, the machine-readable `REVIEW_NEEDED_MARKER`,
/// and a visible Markdown banner in the project's target language above the
/// translation. The reviewer's reason is deliberately NOT written into the file —
/// it travels with the `ChunkNeedsReview` event instead. Idempotent on replay
/// via the chunk marker, like `append_chunk`.
pub async fn append_chunk_needs_review(
    ws: &Workspace,
    chapter: u32,
    chunk_index: u32,
    translated_text: &str,
    attempts: u32,
    target_language: TargetLanguage,
) -> std::io::Result<usize> {
    append_chunk_needs_review_inner(
        ws,
        chapter,
        chunk_index,
        translated_text,
        attempts,
        target_language,
        None,
    )
    .await
}

/// As [`append_chunk_needs_review`], plus a machine-readable
/// `<!-- honya:qa-kind:<label> -->` marker naming the QA layer that owned
/// the needs-review decision (U15). The marker distinguishes a mechanical
/// guard failure from an LLM-semantic rejection without changing the
/// visible banner prose. Callers that cannot name a deciding layer (infra
/// failures, legacy/test paths) use the unkinded [`append_chunk_needs_review`]
/// and the block carries no marker rather than a guessed one.
#[allow(clippy::too_many_arguments)]
pub async fn append_chunk_needs_review_with_kind(
    ws: &Workspace,
    chapter: u32,
    chunk_index: u32,
    translated_text: &str,
    attempts: u32,
    target_language: TargetLanguage,
    kind: FindingKind,
) -> std::io::Result<usize> {
    append_chunk_needs_review_inner(
        ws,
        chapter,
        chunk_index,
        translated_text,
        attempts,
        target_language,
        Some(kind),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn append_chunk_needs_review_inner(
    ws: &Workspace,
    chapter: u32,
    chunk_index: u32,
    translated_text: &str,
    attempts: u32,
    target_language: TargetLanguage,
    kind: Option<FindingKind>,
) -> std::io::Result<usize> {
    let marker = chunk_marker(chunk_index);

    let tag = crate::agents::language::review_needed_tag(target_language);
    let detail = crate::agents::language::review_needed_detail(target_language, attempts);

    let mut block = String::new();
    block.push_str(&marker);
    block.push('\n');
    block.push_str(REVIEW_NEEDED_MARKER);
    block.push('\n');
    if let Some(kind) = kind {
        block.push_str(&format!("<!-- honya:qa-kind:{} -->\n", kind.as_str()));
    }
    block.push_str(&format!(
        "> ⚠️ **[{tag}]** chunk {n} — {detail}\n",
        n = chunk_index + 1,
    ));
    block.push('\n');
    block.push_str(translated_text.trim_end_matches('\n'));
    block.push_str("\n\n");

    append_guarded(ws, chapter, &marker, &block, None).await
}

/// Delete the translated output for `chapter`, if any, so a user-requested
/// restart begins from chunk 0 instead of resuming from existing markers.
pub fn reset_chapter(ws: &Workspace, chapter: u32) -> std::io::Result<()> {
    match std::fs::remove_file(ws.translated(chapter)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Remove a chapter entirely: its `raw/`, `translated/`, and archived `reruns/`
/// files. Missing files are not an error. Scan tolerates the gap this leaves in
/// chapter numbering, so surviving chapters keep their numbers.
pub fn delete_chapter(ws: &Workspace, chapter: u32) -> std::io::Result<()> {
    for path in [ws.raw(chapter), ws.translated(chapter)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    match std::fs::remove_dir_all(ws.reruns_dir(chapter)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Highest `raw/ch_NNN.md` number present in the active volume, 0 if none. Used
/// to append imported chapters after the current last one.
pub fn max_chapter_number(ws: &Workspace) -> u32 {
    let raw_dir = ws.vol_dir.join("raw");
    let mut max = 0;
    if let Ok(entries) = std::fs::read_dir(&raw_dir) {
        for entry in entries.flatten() {
            if let Some(n) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".md"))
                .and_then(|s| s.strip_prefix("ch_"))
                .and_then(|s| s.parse::<u32>().ok())
            {
                max = max.max(n);
            }
        }
    }
    max
}

/// Read the full accumulated Thai for `chapter` (empty string when absent).
pub async fn read_translated(ws: &Workspace, chapter: u32) -> String {
    tokio::fs::read_to_string(ws.translated(chapter))
        .await
        .unwrap_or_default()
}

/// Blocking twin for setup paths that already hold no async context.
pub fn read_translated_blocking(ws: &Workspace, chapter: u32) -> String {
    std::fs::read_to_string(ws.translated(chapter)).unwrap_or_default()
}

/// Overwrite the cleansed source Markdown for `chapter` to `raw/ch_NNN.md`.
pub fn write_raw(ws: &Workspace, chapter: u32, markdown: &str) -> std::io::Result<()> {
    atomic_write(&ws.raw(chapter), markdown)
}

/// Write image-only content straight to `translated/`: these chapters skip the
/// agents, so the cleansed image-link Markdown is the finished translation.
pub fn write_image_only(ws: &Workspace, chapter: u32, markdown: &str) -> std::io::Result<()> {
    atomic_write(&ws.translated(chapter), markdown)
}

#[cfg(test)]
mod tests {
    use super::super::markers::chunk_source_hashes_in;
    use super::*;

    #[tokio::test]
    async fn raw_round_trip_through_translated_file() {
        let base = std::env::temp_dir().join(format!("shoya_split_io_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        std::fs::create_dir_all(ws.vol_dir.clone()).unwrap();
        assert_eq!(max_chapter_number(&ws), 0);
        assert_eq!(read_translated(&ws, 9).await, "");
        write_image_only(&ws, 9, "本文").unwrap();
        assert_eq!(read_translated_blocking(&ws, 9), "本文");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn hashed_append_stores_hash_and_stays_idempotent() {
        let base = std::env::temp_dir().join(format!("shoya_hash_io_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        let hex = "c".repeat(64);
        let n = append_chunk_with_hash(&ws, 1, 0, "text", &hex)
            .await
            .unwrap();
        assert!(n > 0);
        // Replay is a no-op on the chunk marker, like the legacy path.
        let again = append_chunk_with_hash(&ws, 1, 0, "other", &hex)
            .await
            .unwrap();
        assert_eq!(again, 0);
        let body = read_translated(&ws, 1).await;
        assert_eq!(
            chunk_source_hashes_in(&body).get(&0).map(String::as_str),
            Some(hex.as_str())
        );
        assert!(body.contains("text"));
        // A retranslation with a new hash (edited source) replaces the stale
        // block in place instead of no-op'ing behind the marker guard.
        let hex2 = "d".repeat(64);
        let n2 = append_chunk_with_hash(&ws, 1, 0, "revised", &hex2)
            .await
            .unwrap();
        assert!(n2 > 0);
        let body2 = read_translated(&ws, 1).await;
        assert!(body2.contains("revised"));
        assert!(!body2.contains("text"));
        assert_eq!(
            body2.matches("honya:chunk 0").count(),
            1,
            "stale block replaced, not duplicated"
        );
        assert_eq!(
            chunk_source_hashes_in(&body2).get(&0).map(String::as_str),
            Some(hex2.as_str())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// M10 kill-mid-write: appends go through read-modify-atomic_write (temp +
    /// flush + rename), so a crash between the temp write and the rename leaves
    /// the old file intact — never a torn tail — and the next append still
    /// completes with exactly old+block and no temp litter.
    #[tokio::test]
    async fn append_leaves_old_or_new_never_torn() {
        let base = std::env::temp_dir().join(format!("shoya_append_torn_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        write_image_only(&ws, 3, "old content").unwrap();

        // Simulate the crash: temp sibling written, rename never happened.
        let path = ws.translated(3);
        let tmp = crate::fs::temp_sibling(&path);
        std::fs::write(&tmp, "torn tail {{{").unwrap();

        let n = append_chunk(&ws, 3, 0, "new text").await.unwrap();
        assert!(n > 0, "append writes the block");
        let body = read_translated(&ws, 3).await;
        assert!(
            body.starts_with("old content"),
            "old content survives: {body:?}"
        );
        assert!(body.contains("new text"), "block appended: {body:?}");
        assert!(!body.contains("torn tail"), "no torn bytes: {body:?}");
        assert_eq!(body.matches("honya:chunk 0").count(), 1);
        // The completed append's own temp is renamed away; the simulated
        // crash temp is an orphan by design (unique temp names, F15.2).
        let simulated = tmp.file_name().unwrap().to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&tmp);
        assert!(!tmp.exists(), "no temp litter after a completed append");
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp") && *n != simulated)
            .collect();
        assert!(leftovers.is_empty(), "no temp siblings left: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// W4-1: when the recorded total shrinks (edited source, coarser chunking),
    /// hash-bound blocks at idx >= new total are orphans of the old chunking and
    /// must not migrate into export. Hash-absent/legacy blocks are kept (no data
    /// loss without hash proof).
    #[tokio::test]
    async fn shrinking_total_removes_hash_bound_orphan_blocks_only() {
        let base = std::env::temp_dir().join(format!("shoya_orphan_io_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        let hex = "a".repeat(64);
        record_total_chunks(&ws, 1, 3).await.unwrap();
        append_chunk_with_hash(&ws, 1, 0, "block null", &hex)
            .await
            .unwrap();
        append_chunk_with_hash(&ws, 1, 1, "block eins", &hex)
            .await
            .unwrap();
        append_chunk_with_hash(&ws, 1, 2, "block zwei orphan", &hex)
            .await
            .unwrap();
        append_chunk(&ws, 1, 3, "legacy orphan ohne hash")
            .await
            .unwrap();

        record_total_chunks(&ws, 1, 2).await.unwrap();
        let body = read_translated(&ws, 1).await;
        assert_eq!(super::super::markers::total_chunks_in(&body), Some(2));
        assert!(body.contains("block null"), "in-range block kept: {body:?}");
        assert!(body.contains("block eins"), "in-range block kept: {body:?}");
        assert!(
            !body.contains("block zwei orphan"),
            "hash-bound orphan removed: {body:?}"
        );
        assert!(
            !body.contains("honya:chunk 2"),
            "orphan marker removed: {body:?}"
        );
        assert!(
            body.contains("legacy orphan ohne hash"),
            "hash-absent block kept (no data loss): {body:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
