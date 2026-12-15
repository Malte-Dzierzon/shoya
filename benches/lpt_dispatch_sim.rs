//! B1 offline DES: current FIFO dispatch vs LPT-within-`dispatch_bound`.
//!
//! Discrete-event simulation of `process_chapter_parallel` dispatch
//! semantics only: JoinSet cap = `workers + 2` (`dispatch_bound`), AIMD
//! semaphore permits start at `workers` (no-pressure base profile; the
//! limiter itself is untouched by any candidate), stagger =
//! `set_len_at_spawn * (worker_stagger_ms / workers)` (healthy branch of
//! `dynamic_dispatch_stagger_ms`, ceiling 400 ms). Commit order
//! (`BTreeMap` + `flush_ready`) does not affect makespan here because
//! flush is index-ordered streaming; it is therefore not re-simulated.
//!
//! Chunk jobs come from a token-level paragraph packer mirroring
//! `chunk_chapter` (greedy pack to target 2500, hard cap 3400) fed by a
//! light-novel-like paragraph-length mixture. Service time per chunk is
//! paired across policies (same sampled TTFT/output/tok-s per chunk
//! index in every policy run): TTFT lognormal + output tokens
//! (`est * ratio`) at a per-chunk lognormal tok/s. That makes the
//! comparison a paired scheduling question, not a noise lottery.
//!
//! Policies:
//! - `current`: pending order (index order), as today.
//! - `lpt_batch`: pending partitioned into consecutive `bound`-sized
//!   windows, each sorted by `est_tokens` desc (stable, index tie-break),
//!   spawned in that fixed flattening.
//! - `lpt_sliding`: at each spawn, pick the largest `est_tokens` among
//!   the first `bound` still-unspawned pending entries (tie: lowest
//!   index). The eligibility window slides as entries are picked.
//! - `lpt_global`: all pending sorted desc (oracle upper bound, NOT a
//!   candidate: it would violate the `dispatch_bound` window rule).
//!
//! Gate (pre-registered, see the B1 report): the candidate must cut MEAN
//! makespan by >10% on the primary realistic aggregate (short / typical /
//! long chapters and typical at workers 2/3/4, paired trials). Stress
//! profiles (long-chunk-last, uniform-random sizes) are repro/context
//! only and never constitute the gate. Default exit code is 0 so
//! `cargo bench` stays usable; set `SHOYA_LPT_SIM_STRICT=1` to exit 1
//! when the gate fails.

use std::collections::BTreeMap;

// ---------------------------------------------------------------- RNG
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut z = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.0 = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f64(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f64()
    }
    /// Lognormal via Box-Muller (deterministic given the seed stream).
    fn lognormal(&mut self, median: f64, sigma: f64) -> f64 {
        let u1 = self.f64().max(1e-12);
        let u2 = self.f64();
        let z = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
        median * (sigma * z).exp()
    }
}

// ------------------------------------------------------- job generation
#[derive(Clone)]
struct Job {
    est_tokens: usize,
    service_ms: u64,
}

/// One paragraph length in tokens: mostly short dialogue/narration,
/// a tail of long blocks that disturb greedy packing.
fn paragraph_tokens(rng: &mut Rng) -> usize {
    let r = rng.f64();
    let v = if r < 0.85 {
        rng.lognormal(60.0, 0.7)
    } else if r < 0.95 {
        rng.range(200.0, 900.0)
    } else {
        rng.range(600.0, 2200.0)
    };
    v.round().clamp(5.0, 4000.0) as usize
}

/// Token-level mirror of `chunk_chapter` packing: over-cap paragraphs are
/// split into near-equal pieces, then units are greedily packed to the
/// target; the final chunk keeps the remainder.
fn pack_chapter(total_tokens: usize, rng: &mut Rng) -> Vec<usize> {
    const TARGET: usize = 2500;
    const HARD: usize = 3400;
    let mut units: Vec<usize> = Vec::new();
    let mut acc = 0usize;
    while acc < total_tokens {
        let p = paragraph_tokens(rng);
        acc += p;
        if p > HARD {
            let n = p.div_ceil(HARD);
            let base = p / n;
            for i in 0..n {
                units.push(if i + 1 == n { p - base * (n - 1) } else { base });
            }
        } else {
            units.push(p);
        }
    }
    let mut chunks: Vec<usize> = Vec::new();
    let mut cur = 0usize;
    for u in units {
        if cur > 0 && cur + u > TARGET {
            chunks.push(cur);
            cur = u;
        } else {
            cur += u;
        }
    }
    if cur > 0 {
        chunks.push(cur);
    }
    chunks
}

fn service_ms(est: usize, rng: &mut Rng, tps_sigma: f64) -> u64 {
    let ttft = rng.lognormal(1200.0, 0.5).clamp(300.0, 8000.0);
    let ratio = rng.lognormal(0.95, 0.15).clamp(0.5, 1.8);
    let tps = rng.lognormal(70.0, tps_sigma).clamp(25.0, 220.0);
    (ttft + est as f64 * ratio / tps * 1000.0).round() as u64
}

fn realistic_jobs(total: usize, rng: &mut Rng, tps_sigma: f64) -> Vec<Job> {
    pack_chapter(total, rng)
        .into_iter()
        .map(|est| Job {
            est_tokens: est,
            service_ms: service_ms(est, rng, tps_sigma),
        })
        .collect()
}

// ------------------------------------------------------------ DES core
#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Current,
    LptBatch,
    LptSliding,
    LptGlobal,
}

struct Spawned {
    ready_ms: u64,
    seq: u64,
    idx: usize, // position in pending (0-based)
    service_ms: u64,
}

struct Outcome {
    makespan_ms: u64,
    chained: usize, // spawns whose pending-predecessor had finished
}

fn simulate(jobs: &[Job], workers: usize, policy: Policy) -> Outcome {
    let bound = workers + 2;
    let stagger_step = 400u64 / workers.max(1) as u64;

    // Spawn picker state.
    let mut batch_queue: Vec<usize> = Vec::new();
    if policy == Policy::LptBatch {
        let mut start = 0usize;
        while start < jobs.len() {
            let end = (start + bound).min(jobs.len());
            let mut idxs: Vec<usize> = (start..end).collect();
            idxs.sort_by(|&a, &b| jobs[b].est_tokens.cmp(&jobs[a].est_tokens).then(a.cmp(&b)));
            batch_queue.extend(idxs);
            start = end;
        }
    }
    let mut global_queue: Vec<usize> = (0..jobs.len()).collect();
    if policy == Policy::LptGlobal {
        global_queue.sort_by(|&a, &b| jobs[b].est_tokens.cmp(&jobs[a].est_tokens).then(a.cmp(&b)));
    }
    let mut remaining: Vec<usize> = (0..jobs.len()).collect(); // current/sliding
    let mut qi = 0usize; // cursor into batch/global queue

    let pick = |jobs: &[Job],
                remaining: &mut Vec<usize>,
                batch_queue: &[usize],
                global_queue: &[usize],
                qi: &mut usize,
                policy: Policy|
     -> Option<usize> {
        match policy {
            Policy::Current => {
                if remaining.is_empty() {
                    None
                } else {
                    Some(remaining.remove(0))
                }
            }
            Policy::LptSliding => {
                if remaining.is_empty() {
                    return None;
                }
                let w = bound.min(remaining.len());
                let mut best = 0usize;
                for k in 1..w {
                    if jobs[remaining[k]].est_tokens > jobs[remaining[best]].est_tokens {
                        best = k;
                    }
                }
                Some(remaining.remove(best))
            }
            Policy::LptBatch | Policy::LptGlobal => {
                let q = if policy == Policy::LptBatch {
                    batch_queue
                } else {
                    global_queue
                };
                let v = q.get(*qi).copied();
                if v.is_some() {
                    *qi += 1;
                }
                v
            }
        }
    };

    let mut t: u64 = 0;
    let mut joinset = 0usize;
    let mut seq = 0u64;
    let mut queue: Vec<Spawned> = Vec::new(); // spawned, awaiting permit
    let mut running: Vec<(u64, usize)> = Vec::new(); // (finish_ms, idx)
    let mut finish_at: BTreeMap<usize, u64> = BTreeMap::new();
    let mut chained = 0usize;
    let mut spawned = 0usize;
    let mut makespan = 0u64;

    while spawned < jobs.len() || !running.is_empty() || !queue.is_empty() {
        // Dispatch refill (JoinSet bound).
        while joinset < bound {
            let Some(idx) = pick(
                jobs,
                &mut remaining,
                &batch_queue,
                &global_queue,
                &mut qi,
                policy,
            ) else {
                break;
            };
            let stagger = joinset as u64 * stagger_step;
            // Continuity eligibility at spawn instant (P2 semantics):
            // predecessor is the previous pending position.
            if idx > 0
                && let Some(&f) = finish_at.get(&(idx - 1))
                && f <= t
            {
                chained += 1;
            }
            queue.push(Spawned {
                ready_ms: t + stagger,
                seq,
                idx,
                service_ms: jobs[idx].service_ms,
            });
            seq += 1;
            joinset += 1;
            spawned += 1;
        }
        // FIFO semaphore starts: earliest ready (then spawn order) first.
        queue.sort_by(|a, b| a.ready_ms.cmp(&b.ready_ms).then(a.seq.cmp(&b.seq)));
        while running.len() < workers {
            match queue.first() {
                Some(s) if s.ready_ms <= t => {
                    let s = queue.remove(0);
                    running.push((t + s.service_ms, s.idx));
                }
                _ => break,
            }
        }
        if running.is_empty() && queue.is_empty() && spawned >= jobs.len() {
            break;
        }
        // Advance to next event.
        let mut next = u64::MAX;
        for &(f, _) in &running {
            next = next.min(f);
        }
        if running.len() < workers
            && let Some(s) = queue.first()
        {
            next = next.min(s.ready_ms.max(t));
        }
        if next == u64::MAX {
            break; // cannot happen unless jobs empty
        }
        if next > t {
            t = next;
        }
        // Completions at t.
        let mut i = 0;
        while i < running.len() {
            if running[i].0 <= t {
                let (f, idx) = running.remove(i);
                finish_at.insert(idx, f);
                joinset -= 1;
                makespan = makespan.max(f);
            } else {
                i += 1;
            }
        }
    }
    Outcome {
        makespan_ms: makespan,
        chained,
    }
}

// ------------------------------------------------------------- driver
struct Profile {
    name: &'static str,
    jobs: fn(&mut Rng) -> Vec<Job>,
    workers: usize,
    primary: bool,
}

fn main() {
    const TRIALS: usize = 3000;
    let profiles: Vec<Profile> = vec![
        Profile {
            name: "realistic-short-7k-w3",
            jobs: |r| realistic_jobs(7000, r, 0.35),
            workers: 3,
            primary: true,
        },
        Profile {
            name: "realistic-typical-15k-w3",
            jobs: |r| realistic_jobs(15000, r, 0.35),
            workers: 3,
            primary: true,
        },
        Profile {
            name: "realistic-long-30k-w3",
            jobs: |r| realistic_jobs(30000, r, 0.35),
            workers: 3,
            primary: true,
        },
        Profile {
            name: "realistic-typical-15k-w2",
            jobs: |r| realistic_jobs(15000, r, 0.35),
            workers: 2,
            primary: true,
        },
        Profile {
            name: "realistic-typical-15k-w4",
            jobs: |r| realistic_jobs(15000, r, 0.35),
            workers: 4,
            primary: true,
        },
        Profile {
            name: "realistic-typical-15k-w6",
            jobs: |r| realistic_jobs(15000, r, 0.35),
            workers: 6,
            primary: false,
        },
        Profile {
            name: "realistic-noisy-tps-15k-w3",
            jobs: |r| realistic_jobs(15000, r, 0.65),
            workers: 3,
            primary: false,
        },
        Profile {
            name: "stress-long-last-w3",
            jobs: |r| {
                // Repro of the variance problem: one very long chunk last,
                // near-deterministic service (low noise), so ordering is
                // the only signal.
                let mut v: Vec<Job> = (0..8)
                    .map(|_| Job {
                        est_tokens: 1800,
                        service_ms: 0,
                    })
                    .collect();
                v.push(Job {
                    est_tokens: 3400,
                    service_ms: 0,
                });
                for j in &mut v {
                    let s = service_ms(j.est_tokens, r, 0.08);
                    j.service_ms = s;
                }
                v
            },
            workers: 3,
            primary: false,
        },
        Profile {
            name: "stress-uniform-600..3400-w3",
            jobs: |r| {
                (0..12)
                    .map(|_| {
                        let est = r.range(600.0, 3400.0).round() as usize;
                        Job {
                            est_tokens: est,
                            service_ms: service_ms(est, r, 0.2),
                        }
                    })
                    .collect()
            },
            workers: 3,
            primary: false,
        },
        Profile {
            name: "sanity-deterministic-uniform-w3",
            jobs: |r| {
                // Model sanity: service exactly proportional to est
                // (14 ms/token + fixed TTFT), est uniform 600..3400.
                // If LPT cannot win here, the DES suppresses ordering.
                (0..12)
                    .map(|_| {
                        let est = r.range(600.0, 3400.0).round() as usize;
                        Job {
                            est_tokens: est,
                            service_ms: 1200 + est as u64 * 14,
                        }
                    })
                    .collect()
            },
            workers: 3,
            primary: false,
        },
        Profile {
            name: "sanity-deterministic-packed-w3",
            jobs: |r| {
                // Same packing as realistic, but near-zero latency noise:
                // isolates packing variance from provider variance.
                realistic_jobs(15000, r, 0.02)
            },
            workers: 3,
            primary: false,
        },
    ];

    println!(
        "{:<34} {:>7} | {:>12} {:>12} {:>12} {:>12} | gains % (batch/slide/global) | chained % cur/batch/slide",
        "profile", "n", "current_ms", "batch_ms", "sliding_ms", "global_ms"
    );

    let policies = [
        Policy::Current,
        Policy::LptBatch,
        Policy::LptSliding,
        Policy::LptGlobal,
    ];
    // Primary aggregate accumulators (paired sums over primary profiles).
    let mut prim_cur: u128 = 0;
    let mut prim_batch: u128 = 0;
    let mut prim_slide: u128 = 0;
    let mut prim_global: u128 = 0;

    for p in &profiles {
        let mut rng = Rng(0xB155_5EED ^ (p.name.len() as u64) << 32 ^ p.workers as u64);
        let mut sums = [0u128; 4];
        let mut chained_sums = [0usize; 4];
        let mut n_sum = 0usize;
        let mut paired_gain_slide = 0f64; // mean per-trial % vs current
        for _ in 0..TRIALS {
            let jobs = (p.jobs)(&mut rng);
            n_sum += jobs.len();
            let mut ms = [0u64; 4];
            for (k, pol) in policies.iter().enumerate() {
                let o = simulate(&jobs, p.workers, *pol);
                ms[k] = o.makespan_ms;
                sums[k] += o.makespan_ms as u128;
                chained_sums[k] += o.chained;
            }
            if ms[0] > 0 {
                paired_gain_slide += (ms[0] as i64 - ms[2] as i64) as f64 / ms[0] as f64 * 100.0;
            }
        }
        let mean = |k: usize| sums[k] as f64 / TRIALS as f64;
        let gain = |k: usize| (mean(0) - mean(k)) / mean(0) * 100.0;
        let chain_pct = |k: usize| {
            let denom = (n_sum - TRIALS) as f64; // excluding first pending pos
            if denom <= 0.0 {
                0.0
            } else {
                chained_sums[k] as f64 / denom * 100.0
            }
        };
        println!(
            "{:<34} {:>7.1} | {:>12.0} {:>12.0} {:>12.0} {:>12.0} | {:5.2} {:5.2} {:5.2} | {:5.1} {:5.1} {:5.1}  paired_slide_mean={:.2}%",
            p.name,
            n_sum as f64 / TRIALS as f64,
            mean(0),
            mean(1),
            mean(2),
            mean(3),
            gain(1),
            gain(2),
            gain(3),
            chain_pct(0),
            chain_pct(1),
            chain_pct(2),
            paired_gain_slide / TRIALS as f64,
        );
        if p.primary {
            prim_cur += sums[0];
            prim_batch += sums[1];
            prim_slide += sums[2];
            prim_global += sums[3];
        }
    }

    let g = |a: u128, b: u128| (a as f64 - b as f64) / a as f64 * 100.0;
    let gb = g(prim_cur, prim_batch);
    let gs = g(prim_cur, prim_slide);
    let gg = g(prim_cur, prim_global);
    println!(
        "PRIMARY AGGREGATE (paired sums): current_mean_ms={:.0} batch_gain={:.2}% sliding_gain={:.2}% global_oracle_gain={:.2}%",
        prim_cur as f64 / (5.0 * TRIALS as f64),
        gb,
        gs,
        gg
    );
    let best = gb.max(gs);
    let pass = best > 10.0;
    println!(
        "GATE (>10% primary mean makespan): batch={:.2}% sliding={:.2}% -> {}",
        gb,
        gs,
        if pass { "PASS" } else { "FAIL-no-prod-change" }
    );
    if !pass && std::env::var_os("SHOYA_LPT_SIM_STRICT").is_some() {
        std::process::exit(1);
    }
}
