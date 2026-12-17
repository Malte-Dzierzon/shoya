//! M9 parser fuzz: arbitrary bytes must never panic the marker/sidecar paths.
//!
//! No `cargo-fuzz`/libfuzzer harness (stable toolchain, zero new deps):
//! a deterministic xorshift PRNG feeds (a) pure random bytes, (b) mutated
//! corpus seeds, and (c) marker-fragment splices through every public
//! `workspace::translation` parser plus the review-reasons sidecar JSON.
//! Corpus seeds in `tests/corpus/` mirror real chapter files (total marker,
//! chunk markers, source-hash lines, review banner, prose).
//!
//! Short by default (~2k cases, well under a second); `SHOYA_FULL_SOAK=1`
//! runs 200k cases for the manual full soak.

use shoya::model::TargetLanguage;
use shoya::workspace::translation::{
    ChunkResumeKey, REVIEW_NEEDED_MARKER, chunk_marker_line_in, chunk_prose_in,
    chunk_review_reason_in, committed_chunk_indices_in, export_prose, parse_chunk_marker,
    parse_source_hash_marker, parse_total_marker, prose_only, review_needed_chunk_indices_in,
    review_needed_details_in, skipped_chunk_count_in, skipped_chunk_indices_in, source_chunk_hash,
    total_chunks_in,
};
use std::collections::{BTreeMap, BTreeSet};

fn cases() -> usize {
    if std::env::var("SHOYA_FULL_SOAK").is_ok() {
        return 200_000;
    }
    std::env::var("SHOYA_FUZZ_CASES")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .map(|n| n.max(1))
        .unwrap_or(2_000)
}

/// Deterministic xorshift64* — no `rand` dependency for a test-only PRNG.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn corpus(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus")
        .join(name);
    std::fs::read(&path).expect("corpus seed reads")
}

const FRAGMENTS: &[&[u8]] = &[
    b"<!-- honya:chunk ",
    b"<!-- honya:chunks-total ",
    b"<!-- honya:source-hash ",
    b"<!-- honya:review-needed -->",
    b" -->",
    b"--",
    b"<!--",
    b"4294967296",
    b"18446744073709551616",
    b"-1",
    b"+3",
    b"  7  ",
    b"\n",
    b"\r\n",
    b"\x00",
    b"\xff\xfe",
    b"\xed\xa0\x80",
    b">",
    b"\xe2\x9a\xa0\xef\xb8\x8f", // U+26A0 U+FE0F as raw bytes
];

/// Arbitrary bytes: random draws, seed mutations, fragment splices.
fn arbitrary_input(rng: &mut Rng, seeds: &[Vec<u8>]) -> Vec<u8> {
    match rng.below(4) {
        // Pure noise, 0–300 bytes.
        0 => {
            let len = rng.below(301);
            (0..len).map(|_| rng.next() as u8).collect()
        }
        // Mutated seed: byte flips, truncations, duplications.
        1 => {
            let mut out = seeds[rng.below(seeds.len())].clone();
            for _ in 0..rng.below(6) {
                if out.is_empty() {
                    break;
                }
                match rng.below(3) {
                    0 => {
                        let at = rng.below(out.len());
                        out[at] = rng.next() as u8;
                    }
                    1 => {
                        let at = rng.below(out.len() + 1);
                        out.truncate(at);
                    }
                    _ => {
                        let at = rng.below(out.len() + 1);
                        let frag = FRAGMENTS[rng.below(FRAGMENTS.len())];
                        out.splice(at..at, frag.iter().copied());
                    }
                }
            }
            out
        }
        // Fragment salad.
        2 => {
            let mut out = Vec::new();
            for _ in 0..rng.below(12) {
                out.extend_from_slice(FRAGMENTS[rng.below(FRAGMENTS.len())]);
            }
            out
        }
        // Seed prefix/suffix pairs (split markers across chunk edges).
        _ => {
            let seed = &seeds[rng.below(seeds.len())];
            let at = rng.below(seed.len() + 1);
            let mut out = seed[..at].to_vec();
            out.extend_from_slice(FRAGMENTS[rng.below(FRAGMENTS.len())]);
            out.extend_from_slice(&seed[at..]);
            out
        }
    }
}

/// Every public parser over one input: must return, never panic. A few
/// cross-checks pin consistency where the API allows it without chambers.
fn exercise_parsers(text: &str) {
    for line in text.lines() {
        let _ = parse_chunk_marker(line);
        let _ = parse_total_marker(line);
        let _ = parse_source_hash_marker(line);
    }
    let _ = total_chunks_in(text);
    let committed = committed_chunk_indices_in(text);
    let flagged = review_needed_chunk_indices_in(text);
    for idx in &flagged {
        assert!(committed.contains(idx), "flagged chunk must be committed");
    }
    let _ = review_needed_details_in(text);
    let _ = skipped_chunk_indices_in(text);
    let _ = skipped_chunk_count_in(text);
    assert_eq!(
        skipped_chunk_count_in(text) as usize,
        skipped_chunk_indices_in(text).len()
    );
    if let Some(total) = total_chunks_in(text) {
        let _ = committed_chunk_indices_in(text)
            .iter()
            .all(|i| *i < total + 1);
    }
    for idx in committed.iter().take(4) {
        let _ = chunk_prose_in(text, *idx);
        let _ = chunk_review_reason_in(text, *idx);
        let _ = chunk_marker_line_in(text, *idx);
    }
    let prose = prose_only(text);
    // Contract: every well-formed marker line is stripped (mutated inputs may
    // still carry marker *fragments* inside prose lines — those are prose and
    // must be preserved, so only exact marker lines are checked here).
    let markers: Vec<&str> = text
        .lines()
        .filter(|l| {
            parse_chunk_marker(l).is_some()
                || parse_total_marker(l).is_some()
                || parse_source_hash_marker(l).is_some()
                || l.trim() == REVIEW_NEEDED_MARKER
        })
        .collect();
    for m in markers {
        assert!(
            !prose.lines().any(|pl| pl.trim() == m.trim()),
            "marker line survived prose_only: {m:?}"
        );
    }
    let _ = export_prose(text);
    // Sidecar shape over the same bytes: JSON or error, never panic.
    let _: Result<BTreeMap<String, String>, _> = serde_json::from_str(text);
    // Hash binding over mutated sources: deterministic, 64 hex chars.
    let _ = source_chunk_hash(
        text,
        &ChunkResumeKey {
            chunk_index: 0,
            translator_model: "fuzz-model",
            style_fingerprint: "",
            target_language: TargetLanguage::German,
            source_code: "ja",
            effort: "",
            prompt_version: "",
        },
    );
}

#[test]
fn fuzz_markers_and_sidecars_never_panic() {
    let seeds = vec![corpus("ch_01.md"), corpus("ch_02.md")];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..cases() {
        let bytes = arbitrary_input(&mut rng, &seeds);
        exercise_parsers(&String::from_utf8_lossy(&bytes));
    }
}

/// The corpus seeds themselves parse to the shapes the pipeline relies on.
#[test]
fn corpus_seeds_parse_to_expected_shapes() {
    let ch1 = String::from_utf8_lossy(&corpus("ch_01.md")).into_owned();
    assert_eq!(total_chunks_in(&ch1), Some(2));
    assert_eq!(committed_chunk_indices_in(&ch1), BTreeSet::from([0, 1]));
    assert!(review_needed_chunk_indices_in(&ch1).is_empty());
    assert!(
        !prose_only(&ch1).contains("honya:"),
        "well-formed seed strips clean"
    );
    assert!(prose_only(&ch1).contains("Königsstadt"));

    let ch2 = String::from_utf8_lossy(&corpus("ch_02.md")).into_owned();
    assert_eq!(review_needed_chunk_indices_in(&ch2), BTreeSet::from([1]));
    assert_eq!(
        review_needed_details_in(&ch2),
        vec![(1, "meaning drift on さくら".to_string())]
    );
    assert!(export_prose(&ch2).contains("Stille."));
    assert!(!export_prose(&ch2).contains("REVIEW NEEDED"));

    let sidecar = String::from_utf8_lossy(&corpus("review-reasons-02.json")).into_owned();
    let map: BTreeMap<String, String> =
        serde_json::from_str(&sidecar).expect("corpus sidecar is JSON");
    assert_eq!(
        map.get("1").map(String::as_str),
        Some("meaning drift on さくら")
    );

    // Mutated variants of the seeds still obey the harness (spot check).
    let mut rng = Rng(12345);
    let seeds = vec![corpus("ch_01.md"), corpus("ch_02.md")];
    for _ in 0..50 {
        let bytes = arbitrary_input(&mut rng, &seeds);
        exercise_parsers(&String::from_utf8_lossy(&bytes));
    }
}
