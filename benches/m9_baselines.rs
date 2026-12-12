//! M9 bench baselines: AIMD transitions, scheduler admission, marker parsing.
//!
//! Zero-dependency (`harness = false`): plain `std::time::Instant` loops so
//! `cargo bench` stays fast on stable with no new crates. Short by default
//! (bounded iterations, each bench well under a second); `SHOYA_FULL_SOAK=1`
//! multiplies every count for the manual full soak. `SHOYA_BENCH_ITERS=N`
//! overrides the short counts directly.
//!
//! Committed baseline comparison: results are checked against
//! `benches/baselines/m9.json`. A bench slower than 4x its baseline fails so
//! CI catches real regressions without flaking on noisy runners. Refresh the
//! file deliberately with `SHOYA_UPDATE_BASELINES=1 cargo bench` (manual step,
//! then commit the diff).

use shoya::agents::aimd::AimdLimiter;
use shoya::llm::client::{Lane, scheduler_for};
use shoya::workspace::translation::{
    committed_chunk_indices_in, export_prose, parse_chunk_marker, parse_total_marker,
    prose_only, review_needed_chunk_indices_in, total_chunks_in,
};
use std::collections::BTreeMap;
use std::time::Instant;

/// Generous regression factor: CI runners are noisy; only real cliffs fail.
const REGRESSION_FACTOR: f64 = 4.0;

fn iters(default: u64) -> u64 {
    if std::env::var("SHOYA_FULL_SOAK").is_ok() {
        return default * 50;
    }
    std::env::var("SHOYA_BENCH_ITERS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(|n| n.max(1))
        .unwrap_or(default)
}

fn bench_aimd_transitions(n: u64) -> f64 {
    let limiter = AimdLimiter::new(64);
    let start = Instant::now();
    for _ in 0..n {
        let _ = limiter.on_clean_chunk();
        let _ = limiter.on_pressure();
    }
    let ns = start.elapsed().as_nanos() as f64;
    ns / (2 * n) as f64
}

/// Synthetic translated chapter: `chunks` clean chunks plus one flagged chunk.
fn synthetic_chapter(chunks: u32) -> String {
    let mut out = String::from("<!-- honya:chunks-total 64 -->\n\n");
    let hex = "a".repeat(64);
    for i in 0..chunks {
        out.push_str(&format!(
            "<!-- honya:chunk {i} -->\n<!-- honya:source-hash {i} {hex} -->\nBilingual prose line {i}.\n\n"
        ));
    }
    // One review-needed chunk so the flagged path is timed too.
    out.push_str("<!-- honya:chunk 63 -->\n<!-- honya:review-needed -->\n> \u{26a0}\u{fe0f} **[REVIEW NEEDED]** chunk 64\n\nบรรทัดที่สอง\n\n");
    out
}

fn bench_marker_parse(n_docs: u64) -> f64 {
    // Well-formed doc, built once; the timed part is parse-only.
    let good = synthetic_chapter(63);
    let start = Instant::now();
    for _ in 0..n_docs {
        for line in good.lines() {
            let _ = parse_chunk_marker(line);
            let _ = parse_total_marker(line);
        }
        let _ = total_chunks_in(&good);
        let _ = committed_chunk_indices_in(&good);
        let _ = review_needed_chunk_indices_in(&good);
    }
    start.elapsed().as_nanos() as f64 / n_docs as f64
}

fn bench_prose_export(n_docs: u64) -> f64 {
    let good = synthetic_chapter(63);
    let start = Instant::now();
    for _ in 0..n_docs {
        let _ = prose_only(&good);
        let _ = export_prose(&good);
    }
    start.elapsed().as_nanos() as f64 / n_docs as f64
}

fn bench_scheduler_admission(n: u64) -> f64 {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("bench runtime builds");
    let sched = scheduler_for("m9-bench-local");
    let start = Instant::now();
    rt.block_on(async {
        for _ in 0..n {
            drop(sched.acquire(Lane::Translation).await);
        }
    });
    start.elapsed().as_nanos() as f64 / n as f64
}

fn baseline_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("benches")
        .join("baselines")
        .join("m9.json")
}

fn load_baseline() -> BTreeMap<String, f64> {
    std::fs::read_to_string(baseline_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn main() {
    // `Result` propagation, no `unwrap` in the failure path: a missing
    // baseline file is reported, not panicked on.
    let results: Vec<(&str, f64)> = vec![
        ("aimd_ns_per_transition", bench_aimd_transitions(iters(20_000))),
        ("marker_parse_ns_per_doc", bench_marker_parse(iters(50))),
        ("prose_export_ns_per_doc", bench_prose_export(iters(50))),
        (
            "scheduler_admit_ns_per_guard",
            bench_scheduler_admission(iters(2_000)),
        ),
    ];

    println!("{:<32} {:>14} {:>14} {:>10}", "bench", "ns/op", "baseline", "status");
    let baseline = load_baseline();
    let mut failures = 0;
    let mut fresh = BTreeMap::new();
    for (name, ns) in &results {
        fresh.insert(name.to_string(), *ns);
        match baseline.get(*name) {
            Some(base) => {
                let ok = *ns <= base * REGRESSION_FACTOR;
                if !ok {
                    failures += 1;
                }
                println!(
                    "{:<32} {:>14.1} {:>14.1} {:>10}",
                    name,
                    ns,
                    base,
                    if ok { "ok" } else { "REGRESSED" }
                );
            }
            None => println!("{name:<32} {ns:>14.1} {:>14} {:>10}", "-", "no-baseline"),
        }
    }

    if std::env::var("SHOYA_UPDATE_BASELINES").is_ok() {
        let path = baseline_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(&fresh) {
            Ok(text) => {
                if let Err(e) = std::fs::write(&path, format!("{text}\n")) {
                    eprintln!("baseline write failed: {e}");
                    std::process::exit(2);
                }
                println!("baselines updated at {}", path.display());
            }
            Err(e) => {
                eprintln!("baseline serialize failed: {e}");
                std::process::exit(2);
            }
        }
        return;
    }

    // `cargo test` builds this target unoptimized: smoke-run only, compare
    // solely under `cargo bench` (release profile) where timings are stable.
    if cfg!(debug_assertions) {
        println!("debug build: timings not compared (run `cargo bench` for the gate)");
        return;
    }

    if failures > 0 {
        eprintln!("{failures} bench(es) regressed > {REGRESSION_FACTOR}x baseline");
        std::process::exit(1);
    }
}
