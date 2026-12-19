//! Write/append/read translated chapters. Approved translation is appended chunk-by-chunk
//! behind a `<!-- honya:chunk N -->` marker; a repeated `N` is a no-op, so retries
//! and replays stay idempotent (risks.txt #11). Append/read are async (pipeline
//! task); write_raw/write_image_only are sync (import path).
mod body;
mod io;
mod markers;
#[allow(unused_imports)] // test-only names also resolve here
pub use self::body::{
    REVIEW_NEEDED_MARKER, clear_review_needed_for_changed_chunks, contains_review_banner,
    export_prose, is_review_banner_line, prose_only, replace_chunk_body,
    review_banner_line_indices,
};
#[allow(unused_imports)] // test-only names also resolve here
pub use self::io::{
    append_chunk, append_chunk_needs_review, append_chunk_needs_review_with_kind,
    append_chunk_with_hash, delete_chapter, max_chapter_number, read_review_reason,
    read_translated, read_translated_blocking, record_total_chunks, reset_chapter,
    write_image_only, write_raw, write_review_reason,
};
#[allow(unused_imports)] // test-only names also resolve here
pub use self::markers::{
    ChapterScan, ChunkResumeKey, chunk_marker_line_in, chunk_prose_in, chunk_review_reason_in,
    chunk_source_hashes_in, committed_chunk_indices_in, hash_verified_clean_indices,
    parse_chunk_marker, parse_source_hash_marker, parse_total_marker,
    review_needed_chunk_indices_in, review_needed_details_in, scan_chapter_markers,
    skipped_chunk_count_in, skipped_chunk_indices_in, source_chunk_hash, source_hash_marker,
    style_fingerprint, total_chunks_in,
};
#[allow(unused_imports)] // used only under cfg(test)
use self::markers::{chunk_marker, total_marker};
#[allow(unused_imports)] // used only under cfg(test)
use crate::model::TargetLanguage;
#[allow(unused_imports)] // used only under cfg(test)
use crate::workspace::Workspace;
#[allow(unused_imports)] // used only under cfg(test)
use std::collections::BTreeSet;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_reasons_round_trip_through_the_sidecar() {
        let base = std::env::temp_dir().join(format!("shoya_qa_{}", std::process::id()));
        let ws = Workspace::new(base.clone(), 1);
        std::fs::create_dir_all(ws.vol_dir.clone()).unwrap();
        assert_eq!(read_review_reason(&ws, 3, 0), "");
        write_review_reason(&ws, 3, 0, "meaning drift on さくら").unwrap();
        write_review_reason(&ws, 3, 2, "second flag").unwrap();
        assert_eq!(read_review_reason(&ws, 3, 0), "meaning drift on さくら");
        assert_eq!(read_review_reason(&ws, 3, 2), "second flag");
        assert_eq!(read_review_reason(&ws, 3, 1), "");
        assert_eq!(read_review_reason(&ws, 4, 0), "");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chunk_prose_and_review_reason_and_replace() {
        let text = format!(
            "{total}\n\n{m0}\nสวัสดีชาวโลก\n\n{m1}\n{rn}\n> ⚠️ **[REVIEW NEEDED]** chunk 2\n>\n> เหตุผลจากผู้ตรวจ: meaning drift\n\nบรรทัดที่สอง\n",
            total = total_marker(2),
            m0 = chunk_marker(0),
            m1 = chunk_marker(1),
            rn = REVIEW_NEEDED_MARKER,
        );

        assert_eq!(chunk_prose_in(&text, 0).as_deref(), Some("สวัสดีชาวโลก"));
        assert_eq!(chunk_prose_in(&text, 1).as_deref(), Some("บรรทัดที่สอง"));
        assert_eq!(chunk_prose_in(&text, 9), None);

        assert_eq!(chunk_review_reason_in(&text, 0), None);
        assert_eq!(
            chunk_review_reason_in(&text, 1).as_deref(),
            Some("meaning drift")
        );

        let updated = replace_chunk_body(&text, 1, "แก้ไขแล้ว").expect("chunk present");
        assert!(updated.contains(&chunk_marker(1)));
        assert!(!updated.contains(REVIEW_NEEDED_MARKER));
        assert!(!updated.contains("[REVIEW NEEDED]"));
        assert!(updated.contains("แก้ไขแล้ว"));
        assert!(updated.contains("สวัสดีชาวโลก"));
        assert_eq!(chunk_review_reason_in(&updated, 1), None);
    }

    #[test]
    fn clear_review_needed_for_changed_chunks_preserves_untouched_flags() {
        let text = format!(
            "{total}\n\n{m0}\n{rn}\n> ⚠️ **[REVIEW NEEDED]** chunk 1\n>\n> เหตุผลจากผู้ตรวจ: tone drift\n\nร่างเก่า\n\n{m1}\n{rn}\n> ⚠️ **[REVIEW NEEDED]** chunk 2\n>\n> เหตุผลจากผู้ตรวจ: missing line\n\nอีกจุด\n",
            total = total_marker(2),
            m0 = chunk_marker(0),
            m1 = chunk_marker(1),
            rn = REVIEW_NEEDED_MARKER,
        );
        let edited = text.replacen("ร่างเก่า", "แก้แล้ว", 1);

        let cleaned = clear_review_needed_for_changed_chunks(&text, &edited);

        assert_eq!(
            review_needed_chunk_indices_in(&cleaned),
            BTreeSet::from([1])
        );
        assert_eq!(chunk_prose_in(&cleaned, 0).as_deref(), Some("แก้แล้ว"));
        assert_eq!(chunk_review_reason_in(&cleaned, 0), None);
        assert_eq!(
            chunk_review_reason_in(&cleaned, 1).as_deref(),
            Some("missing line")
        );
    }

    fn temp_ws(tag: &str) -> (std::path::PathBuf, Workspace) {
        let base = std::env::temp_dir().join(format!("shoya_tr_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = Workspace::new(base.clone(), 1);
        (base, ws)
    }

    /// `max_chapter_number` finds the highest `raw/ch_NNN.md`, and `delete_chapter`
    /// removes a chapter's raw/translated/reruns without touching its neighbours —
    /// leaving a gap the scan tolerates.
    #[test]
    fn delete_and_max_chapter() {
        let (base, ws) = temp_ws("delete");
        assert_eq!(max_chapter_number(&ws), 0, "empty volume");

        for ch in [1u32, 2, 3] {
            write_raw(&ws, ch, &format!("body {ch}")).unwrap();
        }
        std::fs::create_dir_all(ws.translated(2).parent().unwrap()).unwrap();
        std::fs::write(ws.translated(2), "แปลแล้ว").unwrap();
        std::fs::create_dir_all(ws.reruns_dir(2)).unwrap();
        std::fs::write(ws.reruns_dir(2).join("old.md"), "x").unwrap();
        assert_eq!(max_chapter_number(&ws), 3);

        delete_chapter(&ws, 2).unwrap();
        assert!(!ws.raw(2).exists(), "raw removed");
        assert!(!ws.translated(2).exists(), "translated removed");
        assert!(!ws.reruns_dir(2).exists(), "reruns removed");
        assert!(ws.raw(1).exists() && ws.raw(3).exists(), "neighbours kept");
        assert_eq!(max_chapter_number(&ws), 3, "gap at 2, max still 3");

        // Deleting an absent chapter is a no-op, not an error.
        delete_chapter(&ws, 99).unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }

    /// A chunk that exhausts its review attempts is committed (so the chapter can
    /// complete) but flagged in-file: machine marker for `scan`, a visible banner
    /// in the project language, and the last attempt's text. Replays are no-ops.
    #[tokio::test]
    async fn needs_review_chunk_is_flagged_and_idempotent() {
        let (base, ws) = temp_ws("needs_review");

        let n = append_chunk_needs_review(
            &ws,
            5,
            8, // 0-based index → "chunk 9" in the banner
            "Die Übersetzung steht noch aus",
            3,
            TargetLanguage::German,
        )
        .await
        .unwrap();
        assert!(n > 0, "first write returns bytes written");

        let body = read_translated(&ws, 5).await;
        assert!(
            body.contains(REVIEW_NEEDED_MARKER),
            "machine marker present"
        );
        assert!(
            body.contains("<!-- honya:chunk 8 -->"),
            "chunk marker present"
        );
        assert!(
            body.contains("[ÜBERPRÜFUNG ERFORDERLICH]"),
            "visible banner present in the project language"
        );
        assert!(
            body.contains("chunk 9"),
            "banner shows the 1-based chunk number"
        );
        assert!(
            body.contains("Die Übersetzung steht noch aus"),
            "the last attempted translation is committed, not dropped"
        );
        assert!(
            !body.contains("meaning drift"),
            "the reviewer reason stays out of the file"
        );

        assert_eq!(
            review_needed_chunk_indices_in(&body),
            BTreeSet::from([8]),
            "review-needed chunk index is detectable"
        );

        // The QA panel reads each flagged chunk's index; the reviewer reason
        // travels with the ChunkNeedsReview event, never in the file.
        let details = review_needed_details_in(&body);
        assert_eq!(details.len(), 1, "one flagged chunk: {details:?}");
        assert_eq!(details[0].0, 8, "chunk index surfaced");
        assert_eq!(details[0].1, "", "no reviewer reason stored in the file");

        // Re-flagging the same chunk is idempotent in marker count.
        let again = append_chunk_needs_review(&ws, 5, 8, "x", 3, TargetLanguage::German)
            .await
            .unwrap();
        assert_eq!(again, 0, "re-flagging the same chunk adds no new marker");

        // A later approved retranslation replaces the flagged block in-place,
        // removes the review marker, and still keeps exactly one chunk marker.
        let plain = append_chunk(&ws, 5, 8, "Die geprüfte Übersetzung")
            .await
            .unwrap();
        assert_eq!(plain, 0, "clean replacement adds no new marker");
        let cleaned = read_translated(&ws, 5).await;
        assert!(!cleaned.contains(REVIEW_NEEDED_MARKER));
        assert!(cleaned.contains("Die geprüfte Übersetzung"));
        assert_eq!(committed_chunk_indices_in(&cleaned), BTreeSet::from([8]));
        assert!(review_needed_chunk_indices_in(&cleaned).is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn needs_review_banner_speaks_the_project_language() {
        for (target, tag, detail) in [
            (
                TargetLanguage::German,
                "ÜBERPRÜFUNG ERFORDERLICH",
                "manuell prüfen",
            ),
            (TargetLanguage::English, "REVIEW NEEDED", "manual review"),
            // W3: Thai projects get the Thai banner (was the English fallback).
            (TargetLanguage::Thai, "ต้องตรวจสอบ", "2 ครั้ง"),
            (TargetLanguage::French, "RÉVISION REQUISE", "tentatives"),
            (TargetLanguage::Japanese, "要確認", "回の試行"),
        ] {
            let (base, ws) = temp_ws("needs_review_banner");
            append_chunk_needs_review(&ws, 2, 5, "draft text", 2, target)
                .await
                .unwrap();

            let body = read_translated(&ws, 2).await;
            assert!(
                body.contains(&format!("[{tag}]")),
                "banner tag for {target:?}: {body:?}"
            );
            assert!(
                body.contains(detail),
                "banner detail for {target:?}: {body:?}"
            );

            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// U15: the kinded needs-review block stamps the deciding QA layer as a
    /// machine-readable marker; the legacy unkinded block carries none.
    #[tokio::test]
    async fn needs_review_banner_carries_qa_kind_marker() {
        let (base, ws) = temp_ws("needs_review_kind");
        append_chunk_needs_review_with_kind(
            &ws,
            2,
            5,
            "draft text",
            2,
            TargetLanguage::German,
            crate::agents::audit::FindingKind::Mechanical,
        )
        .await
        .unwrap();
        let body = read_translated(&ws, 2).await;
        assert!(
            body.contains("<!-- honya:qa-kind:mechanical -->"),
            "kind marker present: {body:?}"
        );
        assert!(
            body.contains(REVIEW_NEEDED_MARKER),
            "review marker still present: {body:?}"
        );
        let _ = std::fs::remove_dir_all(&base);

        let (base, ws) = temp_ws("needs_review_kind_legacy");
        append_chunk_needs_review(&ws, 2, 5, "draft text", 2, TargetLanguage::German)
            .await
            .unwrap();
        let body = read_translated(&ws, 2).await;
        assert!(
            !body.contains("honya:qa-kind"),
            "unkinded legacy block carries no guessed marker: {body:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A review-needed chunk committed with no usable translation counts as *skipped*
    /// (the chapter is partially translated); one committed with a salvaged best
    /// attempt does not. Clean (approved) chunks never count.
    #[tokio::test]
    async fn skipped_chunks_are_empty_review_commits() {
        let (base, ws) = temp_ws("skipped");

        // Chunk 0: clean approved translation.
        append_chunk(&ws, 1, 0, "Geprüfte Übersetzung")
            .await
            .unwrap();
        // Chunk 1: flagged but salvaged (best attempt has content) → not skipped.
        append_chunk_needs_review(&ws, 1, 1, "Entwurf", 3, TargetLanguage::German)
            .await
            .unwrap();
        // Chunk 2: flagged with NO usable translation → skipped (only marker + banner).
        append_chunk_needs_review(&ws, 1, 2, "", 3, TargetLanguage::German)
            .await
            .unwrap();

        let body = read_translated(&ws, 1).await;
        assert_eq!(
            skipped_chunk_indices_in(&body),
            BTreeSet::from([2]),
            "only the empty review commit is a skip"
        );
        assert_eq!(skipped_chunk_count_in(&body), 1);

        // A later approved retranslation of the skipped chunk clears the skip.
        append_chunk(&ws, 1, 2, "Nachgereicht").await.unwrap();
        let fixed = read_translated(&ws, 1).await;
        assert!(
            skipped_chunk_indices_in(&fixed).is_empty(),
            "fixing the empty chunk removes the skip"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Resume substrate: an aborted run leaves the total marker plus whatever
    /// chunks landed; a later run must skip exactly the clean committed chunks
    /// and retranslate review-needed and missing ones — no token re-spend.
    #[tokio::test]
    async fn resume_skips_only_clean_committed_chunks() {
        let (base, ws) = temp_ws("resume");

        // Chunk 0 landed clean, chunk 1 landed flagged, chunk 2 never started.
        record_total_chunks(&ws, 1, 3).await.unwrap();
        append_chunk(&ws, 1, 0, "Geprüfte Übersetzung")
            .await
            .unwrap();
        append_chunk_needs_review(&ws, 1, 1, "Entwurf", 3, TargetLanguage::German)
            .await
            .unwrap();

        let body = read_translated(&ws, 1).await;
        assert_eq!(total_chunks_in(&body), Some(3));
        let committed = committed_chunk_indices_in(&body);
        let needs_review = review_needed_chunk_indices_in(&body);
        let clean: BTreeSet<u32> = committed.difference(&needs_review).cloned().collect();
        assert_eq!(clean, BTreeSet::from([0]), "resume skips chunk 0 only");
        assert!(needs_review.contains(&1), "chunk 1 must retranslate");
        assert!(!committed.contains(&2), "chunk 2 was never committed");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// M3: hash-verified resume. Two hashed chunks land; editing the source of
    /// exactly one must drop exactly that one from the clean set, a
    /// translator-model or style switch must invalidate both, and a legacy
    /// marker-only file reads as hash-absent (retranslate once) until it is
    /// rewritten with hashes.
    #[tokio::test]
    async fn resume_hash_binding_retranslates_only_stale_chunks() {
        let (base, ws) = temp_ws("resume_hash");
        let lang = TargetLanguage::German;
        let key = |idx: u32| ChunkResumeKey {
            chunk_index: idx,
            translator_model: "model-a",
            style_fingerprint: "style-a",
            target_language: lang,
            source_code: "ja",
            effort: "",
            prompt_version: "prompt-a",
        };

        record_total_chunks(&ws, 1, 2).await.unwrap();
        for (idx, src) in [(0u32, "Quelle null"), (1u32, "Quelle eins")] {
            let hash = source_chunk_hash(src, &key(idx));
            append_chunk_with_hash(&ws, 1, idx, "Text", &hash)
                .await
                .unwrap();
        }
        let body = read_translated(&ws, 1).await;
        assert_eq!(total_chunks_in(&body), Some(2), "total_marker preserved");

        // Editing the source of chunk 1 drops exactly chunk 1.
        let clean = hash_verified_clean_indices(
            &body,
            &[(0, "Quelle null"), (1, "Quelle eins bearbeitet")],
            "model-a",
            "style-a",
            lang,
            "ja",
            "",
            "prompt-a",
        );
        assert_eq!(clean, BTreeSet::from([0]));

        // A translator-model (or style) switch drops every chunk: commits
        // written under another model must not be silently skipped.
        let clean = hash_verified_clean_indices(
            &body,
            &[(0, "Quelle null"), (1, "Quelle eins")],
            "model-b",
            "style-a",
            lang,
            "ja",
            "",
            "prompt-a",
        );
        assert!(clean.is_empty(), "model switch retranslates");
        let clean = hash_verified_clean_indices(
            &body,
            &[(0, "Quelle null"), (1, "Quelle eins")],
            "model-a",
            "style-b",
            lang,
            "ja",
            "",
            "prompt-a",
        );
        assert!(clean.is_empty(), "style switch retranslates");

        // Legacy marker-only project: hash-absent, never silently trusted.
        let (base_old, ws_old) = temp_ws("resume_legacy");
        record_total_chunks(&ws_old, 1, 1).await.unwrap();
        append_chunk(&ws_old, 1, 0, "Alte Übersetzung")
            .await
            .unwrap();
        let old_body = read_translated(&ws_old, 1).await;
        assert!(chunk_source_hashes_in(&old_body).is_empty());
        assert!(
            hash_verified_clean_indices(
                &old_body,
                &[(0, "Quelle null")],
                "model-a",
                "style-a",
                lang,
                "ja",
                "",
                "prompt-a"
            )
            .is_empty(),
            "old project retranslates once"
        );
        // After the retranslate lands with hashes, the next resume skips it.
        reset_chapter(&ws_old, 1).unwrap();
        record_total_chunks(&ws_old, 1, 1).await.unwrap();
        let hash = source_chunk_hash("Quelle null", &key(0));
        append_chunk_with_hash(&ws_old, 1, 0, "Neue Übersetzung", &hash)
            .await
            .unwrap();
        let upgraded = read_translated(&ws_old, 1).await;
        assert_eq!(
            hash_verified_clean_indices(
                &upgraded,
                &[(0, "Quelle null")],
                "model-a",
                "style-a",
                lang,
                "ja",
                "",
                "prompt-a"
            ),
            BTreeSet::from([0]),
            "upgraded project resumes cleanly"
        );

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&base_old);
    }

    /// The chunks-total marker is recorded once, updated in place when the
    /// chunking changed, never displayed, and read back for status derivation.
    #[tokio::test]
    async fn total_chunks_marker_roundtrip() {
        let (base, ws) = temp_ws("total_marker");

        record_total_chunks(&ws, 1, 5).await.unwrap();
        let body = read_translated(&ws, 1).await;
        assert_eq!(total_chunks_in(&body), Some(5));

        // Same total again is a no-op (no duplicate markers).
        record_total_chunks(&ws, 1, 5).await.unwrap();
        let body = read_translated(&ws, 1).await;
        assert_eq!(
            body.matches("honya:chunks-total").count(),
            1,
            "marker must not duplicate"
        );

        // Chunks append after the marker; a changed total replaces it in place.
        append_chunk(&ws, 1, 0, "หนึ่ง").await.unwrap();
        record_total_chunks(&ws, 1, 7).await.unwrap();
        let body = read_translated(&ws, 1).await;
        assert_eq!(total_chunks_in(&body), Some(7));
        assert_eq!(body.matches("honya:chunks-total").count(), 1);
        assert!(body.contains("หนึ่ง"), "existing chunks survive the update");

        // The marker is machine-only: prose_only must strip it.
        assert!(!prose_only(&body).contains("honya:chunks-total"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
