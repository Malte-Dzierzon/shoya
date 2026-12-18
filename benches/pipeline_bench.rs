//! pipeline_bench: run a small EPUB through the real `shoya` CLI pipeline
//! (import + headless translation of at most 4 chapters), tail the debug
//! bus live, and write a metrics report to `benches/results/<ts>.json`.
//!
//! `harness = false`, no new dependencies (serde_json/chrono are already
//! package dependencies). The tool only *reads* the pipeline's outputs
//! (debug-bus JSONL, session log, workspace files); `src/` is untouched.
//!
//! Invocation:
//!   cargo bench --bench pipeline_bench --locked -- [EPUB] [options]
//!   cargo bench --bench pipeline_bench --locked -- --plan --chapters 1
//!   cargo bench --bench pipeline_bench --locked -- --self-test
//!   cargo bench --bench pipeline_bench --locked -- --help
//!
//! `cargo test` builds `harness = false` benches unoptimized and *runs*
//! `main` as a smoke test (same convention as `m9_baselines`), so a bare
//! debug invocation runs only the fixture self-tests and never spawns a
//! subprocess; pass explicit arguments (or use `cargo bench`) for a real
//! run.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_CHAPTERS: usize = 4;
const DEFAULT_CHAPTERS: u32 = 2;
const BUS_POLL_MS: u64 = 500;
const BUS_FILE: &str = "debug-bus.jsonl";
/// A raw chapter counts as prose for bench selection at >= 800 bytes of
/// Markdown. Cover/image-only chapters are tiny (a single `![...](...)`
/// line, tens of bytes) or empty; real chapters are kilobytes. The
/// threshold only *selects* bench chapters — after truncation the
/// volume-wide prepass/scan sees nothing else anyway.
const PROSE_MIN_BYTES: u64 = 800;

const HELP: &str = "\
pipeline_bench — run a small EPUB through the real shoya CLI pipeline and report metrics

USAGE
  cargo bench --bench pipeline_bench --locked -- [EPUB] [OPTIONS]

ARGUMENTS
  [EPUB]                  EPUB to import. Default: first *.epub (lexicographic)
                          in benches/bookes/ next to the repo root.

OPTIONS
  --chapters <N|LIST>     Chapter count (1..=4, default 2): after import the
                          volume is truncated to the first N prose chapters
                          (>= 800 bytes in raw/ch_NNN.md) so the volume-wide
                          bible prepass/scan only reads those. An explicit CSV
                          list (max 4, e.g. 1,2 or 10,11) or --chapter keeps
                          exactly those chapter numbers instead. More than 4
                          chapters is rejected before anything starts.
  --volume <N>            Volume to translate (default 1; import always writes Vol_01).
  --chapter <N>           Single explicit chapter number (e.g. 3 when ch_001 is a cover).
  --plan                  Import only and print the plan; no headless run, no LLM calls.
  --config-dir <PATH>     Sets SHOYA_CONFIG_DIR for the child shoya processes
                          (default: the real honya config dir is reused).
  --strict                Exit non-zero when the headless child exits non-zero.
                          (Default: child failure is reported, this tool exits 0.)
  --self-test             Run the built-in parser/aggregation fixture tests.
  --help, -h              Show this help. No subprocess is started.

BEHAVIOUR
  The shoya binary is resolved in this order: $CARGO_BIN_EXE_shoya (when Cargo
  provides it), $SHOYA_BIN, <repo>/target/release/shoya,
  <repo>/target/debug/shoya. The import and headless runs happen in
  $TMPDIR/shoya-bench-<pid>-<ts> as cwd. After import, the volume inside
  that temp project is truncated to the bench chapters (see --chapters)
  before the headless run starts. While the run goes, the debug bus
  (<config-dir>/debug-bus.jsonl) is polled for new llm_finished
  records (ts_ms >= run start) and printed live; the child's stdout is
  passed through prefixed with '| '. A JSON report (bus aggregation per
  agent, slowest calls, errors, per-chapter quality signals, parsed
  session footer as cross-check) is written to benches/results/<ts>.json.
  The EPUB under benches/bookes/ is never modified or deleted.
";

// ------------------------------------------------------------------ options

#[derive(Debug, Clone, PartialEq)]
struct Opts {
    epub: Option<PathBuf>,
    chapters: Vec<u32>,
    volume: u32,
    keep: bool,
    plan: bool,
    strict: bool,
    config_dir: Option<PathBuf>,
    help: bool,
    self_test: bool,
    /// True when the user passed anything besides Cargo's `--bench` marker.
    /// Distinguishes a real (release) default run from the `cargo test`
    /// smoke run of this binary.
    explicit: bool,
    /// True for an explicit CSV list or `--chapter N`: those chapter
    /// numbers are kept verbatim by the post-import truncation. False for
    /// the count form (`--chapters 2`) and the default, where the first
    /// `chapters.len()` prose chapters of the volume are kept.
    chapters_explicit: bool,
}

fn parse_u32_flag(name: &str, raw: &str) -> Result<u32, String> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| format!("--{name} expects a positive integer, got '{raw}'"))
        .and_then(|n| {
            if n == 0 {
                Err(format!("--{name} expects a positive integer, got '{raw}'"))
            } else {
                Ok(n)
            }
        })
}

/// Resolve `--chapters`: a bare number is a *count* (`2` → [1, 2], hard cap
/// 4), a CSV list is taken literally (also capped at 4 entries). Pure, so
/// the cap is testable without launching anything.
fn resolve_chapters(raw: Option<&str>) -> Result<Vec<u32>, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((1..=DEFAULT_CHAPTERS).collect());
    };
    let parse_one = |s: &str| -> Result<u32, String> {
        s.trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("invalid chapter entry '{s}' in --chapters '{raw}'"))
    };
    if !raw.contains(',') {
        let n = parse_one(raw)?;
        if n as usize > MAX_CHAPTERS {
            return Err(format!(
                "--chapters {n} exceeds the hard cap of {MAX_CHAPTERS} chapters"
            ));
        }
        return Ok((1..=n).collect());
    }
    let mut out: Vec<u32> = Vec::new();
    for part in raw.split(',') {
        let n = parse_one(part)?;
        if !out.contains(&n) {
            out.push(n);
        }
    }
    if out.len() > MAX_CHAPTERS {
        return Err(format!(
            "--chapters '{raw}' lists {} chapters, over the hard cap of {MAX_CHAPTERS}",
            out.len()
        ));
    }
    Ok(out)
}

fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts {
        epub: None,
        chapters: Vec::new(),
        volume: 1,
        keep: false,
        plan: false,
        strict: false,
        config_dir: None,
        help: false,
        self_test: false,
        explicit: false,
        chapters_explicit: false,
    };
    let mut chapters_raw: Option<String> = None;
    let mut chapter_single: Option<u32> = None;
    let mut i = 0;
    // Value for `--flag value` / already-extracted `--flag=value` forms.
    let take_value =
        |i: &mut usize, inline: Option<String>, name: &str| -> Result<String, String> {
            if let Some(v) = inline {
                return Ok(v);
            }
            match args.get(*i + 1) {
                Some(v) if !v.starts_with("--") => {
                    *i += 1;
                    Ok(v.clone())
                }
                _ => Err(format!("--{name} needs a value")),
            }
        };
    let set_positional = |opts: &mut Opts, v: String| -> Result<(), String> {
        if opts.epub.is_some() {
            return Err(format!(
                "multiple EPUB arguments given ('{}' and '{v}')",
                opts.epub.as_deref().unwrap_or(Path::new("")).display()
            ));
        }
        opts.epub = Some(PathBuf::from(v));
        Ok(())
    };
    while i < args.len() {
        let arg = &args[i];
        if arg == "--bench" {
            i += 1;
            continue;
        }
        opts.explicit = true;
        // `--flag=value` splits.
        let (flag, inline): (&str, Option<String>) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        match flag {
            "--help" | "-h" => opts.help = true,
            "--self-test" => opts.self_test = true,
            "--keep" => opts.keep = true,
            "--plan" => opts.plan = true,
            "--strict" => opts.strict = true,
            "--chapters" | "--chapters-csv" => {
                chapters_raw = Some(take_value(&mut i, inline, "chapters")?);
            }
            "--chapter" => {
                // Explicit single chapter number (not a count), e.g. to skip
                // a cover-only ch_001: `--chapter 3`.
                let v = take_value(&mut i, inline, "chapter")?;
                chapter_single = Some(parse_u32_flag("chapter", &v)?);
            }
            "--volume" => {
                let v = take_value(&mut i, inline, "volume")?;
                opts.volume = parse_u32_flag("volume", &v)?;
            }
            "--config-dir" => {
                let v = take_value(&mut i, inline, "config-dir")?;
                if v.is_empty() {
                    return Err("--config-dir needs a non-empty path".to_string());
                }
                opts.config_dir = Some(PathBuf::from(v));
            }
            "--epub" => {
                let v = take_value(&mut i, inline, "epub")?;
                set_positional(&mut opts, v)?;
            }
            _ if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' (see --help)"));
            }
            _ => set_positional(&mut opts, arg.clone())?,
        }
        i += 1;
    }
    if chapter_single.is_some() && chapters_raw.is_some() {
        return Err("--chapter and --chapters are mutually exclusive".to_string());
    }
    opts.chapters_explicit =
        chapter_single.is_some() || chapters_raw.as_deref().is_some_and(|raw| raw.contains(','));
    opts.chapters = match chapter_single {
        Some(n) => vec![n],
        None => resolve_chapters(chapters_raw.as_deref())?,
    };
    Ok(opts)
}

// ------------------------------------------------------------------ helpers

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn stamp14() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Effective honya config dir, mirroring `src/config.rs::config_dir`
/// (non-test build): explicit override, else SHOYA_CONFIG_DIR /
/// HONYA_CONFIG_DIR (non-empty), else $XDG_CONFIG_HOME/honya (absolute
/// only), else $HOME/.config/honya, else .config/honya.
fn effective_config_dir(
    override_dir: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(d) = override_dir.filter(|p| !p.as_os_str().is_empty()) {
        return d.to_path_buf();
    }
    for name in ["SHOYA_CONFIG_DIR", "HONYA_CONFIG_DIR"] {
        if let Some(v) = env(name).filter(|v| !v.is_empty()) {
            return PathBuf::from(v);
        }
    }
    if let Some(xdg) = env("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return p.join("honya");
        }
    }
    if let Some(home) = env("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".config").join("honya");
    }
    PathBuf::from(".config").join("honya")
}

fn choose_epub(arg: Option<&Path>, manifest: &Path, cwd: &Path) -> Result<PathBuf, String> {
    if let Some(arg) = arg {
        let p = if arg.is_absolute() {
            arg.to_path_buf()
        } else {
            cwd.join(arg)
        };
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!(
            "EPUB not found: {} — pass an existing .epub path \
             (expected default location: {}/benches/bookes/*.epub)",
            p.display(),
            manifest.display()
        ));
    }
    let mut dirs: Vec<PathBuf> = vec![manifest.join("benches").join("bookes")];
    let cwd_dir = cwd.join("benches").join("bookes");
    if !dirs.contains(&cwd_dir) {
        dirs.push(cwd_dir);
    }
    for dir in &dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
            })
            .collect();
        names.sort_by(|a, b| a.file_name().cmp(&b.file_name()).then_with(|| a.cmp(b)));
        if let Some(first) = names.into_iter().next() {
            return Ok(first);
        }
    }
    Err(format!(
        "no .epub found in {}/benches/bookes/ — place an EPUB there or pass its path as the first argument",
        manifest.display()
    ))
}

fn binary_candidates(
    manifest: &Path,
    cargo_bin: Option<&str>,
    shoya_bin: Option<&str>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for cand in [cargo_bin, shoya_bin] {
        if let Some(c) = cand.filter(|s| !s.is_empty()) {
            out.push(PathBuf::from(c));
        }
    }
    out.push(manifest.join("target").join("release").join("shoya"));
    out.push(manifest.join("target").join("debug").join("shoya"));
    out
}

fn pick_binary(candidates: &[PathBuf], exists: &dyn Fn(&Path) -> bool) -> Result<PathBuf, String> {
    candidates
        .iter()
        .find(|p| exists(p))
        .cloned()
        .ok_or_else(|| {
            let tried = candidates
                .iter()
                .map(|p| format!("  {}", p.display()))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "shoya binary not found; tried (in order):\n{tried}\n\
                 hint: `cargo build --release --locked` or set SHOYA_BIN=<path>"
            )
        })
}

fn resolve_binary(manifest: &Path) -> Result<PathBuf, String> {
    let candidates = binary_candidates(
        manifest,
        option_env!("CARGO_BIN_EXE_shoya"),
        std::env::var("SHOYA_BIN").ok().as_deref(),
    );
    pick_binary(&candidates, &|p: &Path| p.is_file())
}

/// Boolean-only provider-key probe (never prints a key): any key env var
/// non-empty, or a non-empty `*.key`/`config.json` key field in the config
/// dir. Used only to decide whether a live smoke run is possible.
fn provider_key_present(config_dir: &Path) -> bool {
    const VARS: &[&str] = &[
        "SHOYA_API_KEY",
        "HONYA_API_KEY",
        "OPENROUTER_API_KEY",
        "SHOYA_OPENCODE_API_KEY",
        "HONYA_OPENCODE_API_KEY",
        "OPENCODE_API_KEY",
        "SHOYA_TOKENROUTER_API_KEY",
        "TOKENROUTER_API_KEY",
        "SHOYA_GOOGLE_API_KEY",
        "GOOGLE_API_KEY",
    ];
    if VARS
        .iter()
        .any(|v| std::env::var(v).is_ok_and(|s| !s.trim().is_empty()))
    {
        return true;
    }
    // Fallback key files beside the config.
    for name in ["opencode.key", "openrouter.key", "tokenrouter.key"] {
        if std::fs::metadata(config_dir.join(name)).is_ok_and(|m| m.len() > 0) {
            return true;
        }
    }
    // Persisted config: any string value whose key mentions api_key/key
    // and is non-empty (boolean only; values never leave this function).
    let Ok(text) = std::fs::read_to_string(config_dir.join("config.json")) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    fn any_key(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(map) => map.iter().any(|(k, val)| {
                (k.to_ascii_lowercase().contains("api_key")
                    || k.to_ascii_lowercase().ends_with("_key"))
                    && val.as_str().is_some_and(|s| !s.trim().is_empty())
                    || any_key(val)
            }),
            serde_json::Value::Array(items) => items.iter().any(any_key),
            _ => false,
        }
    }
    any_key(&value)
}

fn apply_child_env(cmd: &mut Command, config_override: Option<&Path>) {
    if let Some(dir) = config_override {
        cmd.env("SHOYA_CONFIG_DIR", dir);
    }
}

fn make_workdir() -> Result<(PathBuf, String), String> {
    let marker = format!("{}-{}", std::process::id(), now_ms() / 1000);
    let base = std::env::temp_dir().join(format!("shoya-bench-{marker}"));
    let mut dir = base.clone();
    let mut n = 1;
    while dir.exists() {
        dir = PathBuf::from(format!("{}-{n}", base.display()));
        n += 1;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok((dir, marker))
}

/// Delete only a directory this tool created under the system temp dir.
fn cleanup_workdir(workdir: &Path) {
    let tmp = std::env::temp_dir();
    let name_ok = workdir
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with("shoya-bench-"));
    if workdir.starts_with(&tmp) && name_ok {
        let _ = std::fs::remove_dir_all(workdir);
    }
}

fn find_project_dir(workdir: &Path, slug: &str) -> PathBuf {
    let expected = workdir.join(slug);
    if expected.is_dir() {
        return expected;
    }
    // Fallback: first subdir that looks like a shoya project.
    if let Ok(entries) = std::fs::read_dir(workdir) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in &dirs {
            if d.join("PROJECT.md").is_file()
                || std::fs::read_dir(d).is_ok_and(|mut it| {
                    it.any(|e| {
                        e.is_ok_and(|e| {
                            e.path()
                                .file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| s.starts_with("Vol_"))
                        })
                    })
                })
            {
                return d.clone();
            }
        }
        if let Some(first) = dirs.into_iter().next() {
            return first;
        }
    }
    expected
}

/// Raw chapter numbers under the imported volume: prefer Vol_01 (the
/// import hard-codes volume 1), else the first Vol_* dir.
fn list_raw_chapters(project_dir: &Path) -> (Vec<u32>, Option<PathBuf>) {
    let mut vol_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(project_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("Vol_"))
            {
                vol_dirs.push(p);
            }
        }
    }
    vol_dirs.sort();
    let vol_dir = vol_dirs
        .iter()
        .find(|p| p.ends_with("Vol_01"))
        .cloned()
        .or_else(|| vol_dirs.into_iter().next());
    let Some(vol_dir) = vol_dir else {
        return (Vec::new(), None);
    };
    let mut chapters = Vec::new();
    if let Ok(entries) = std::fs::read_dir(vol_dir.join("raw")) {
        for e in entries.flatten() {
            let p = e.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            if let Some(num) = stem.strip_prefix("ch_")
                && let Ok(n) = num.parse::<u32>()
            {
                chapters.push(n);
            }
        }
    }
    chapters.sort_unstable();
    chapters.dedup();
    (chapters, Some(vol_dir))
}

/// `(chapter_number, byte_len)` for every `raw/ch_NNN.md` in one volume
/// dir, ascending by chapter number. Missing dir → empty.
fn raw_chapter_sizes(vol_dir: &Path) -> Vec<(u32, u64)> {
    let mut out: Vec<(u32, u64)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(vol_dir.join("raw")) {
        for e in entries.flatten() {
            let p = e.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            if let Some(num) = stem.strip_prefix("ch_")
                && let Ok(n) = num.parse::<u32>()
                && let Ok(meta) = e.metadata()
            {
                out.push((n, meta.len()));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Prose chapter numbers (size >= [`PROSE_MIN_BYTES`]), ascending.
fn prose_chapters(files: &[(u32, u64)]) -> Vec<u32> {
    files
        .iter()
        .filter(|(_, len)| *len >= PROSE_MIN_BYTES)
        .map(|(n, _)| *n)
        .collect()
}

/// Pure bench chapter selection over `(number, bytes)` pairs.
///
/// Count form (`explicit == None`): the first `count` prose chapters —
/// leading cover/image-only chapters are skipped, so `--chapters 2` on a
/// book whose ch_001 is a cover keeps chapters 3 and 4. Explicit form
/// (`Some(list)`): exactly the listed numbers that exist as raw files,
/// in list order (deduplicated). Returns `(kept, prose_total)`.
fn select_bench_chapters(
    files: &[(u32, u64)],
    explicit: Option<&[u32]>,
    count: usize,
) -> (Vec<u32>, usize) {
    let prose = prose_chapters(files);
    let prose_total = prose.len();
    let kept = match explicit {
        Some(list) => {
            let mut out: Vec<u32> = Vec::new();
            for n in list {
                if files.iter().any(|(num, _)| num == n) && !out.contains(n) {
                    out.push(*n);
                }
            }
            out
        }
        None => prose.into_iter().take(count).collect(),
    };
    (kept, prose_total)
}

/// Delete every `raw/ch_NNN.md` in `vol_dir` whose number is not in
/// `kept`, plus the matching `translated/ch_NNN.md` stub (the importer
/// writes translated stubs for image-only chapters). Only files matching
/// `ch_<number>.md` inside this bench project's own volume dirs are
/// touched. Returns `(deleted_raw_files, deleted_translated_stubs)`.
fn truncate_volume(vol_dir: &Path, kept: &[u32]) -> Result<(usize, usize), String> {
    let mut deleted_raw = 0usize;
    let mut deleted_translated = 0usize;
    let raw_dir = vol_dir.join("raw");
    let Ok(entries) = std::fs::read_dir(&raw_dir) else {
        return Err(format!("cannot read raw chapter dir {}", raw_dir.display()));
    };
    for e in entries.flatten() {
        let p = e.path();
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let Some(num) = stem.strip_prefix("ch_").and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if kept.contains(&num) {
            continue;
        }
        std::fs::remove_file(&p).map_err(|e| format!("cannot delete {}: {e}", p.display()))?;
        deleted_raw += 1;
        let stub = vol_dir.join("translated").join(format!("ch_{num:03}.md"));
        if stub.is_file() {
            std::fs::remove_file(&stub)
                .map_err(|e| format!("cannot delete {}: {e}", stub.display()))?;
            deleted_translated += 1;
        }
    }
    Ok((deleted_raw, deleted_translated))
}

// ------------------------------------------------------------- bus records

#[derive(Debug, Clone, PartialEq)]
struct LlmRecord {
    id: String,
    ts_ms: u64,
    provider: String,
    model: String,
    agent: String,
    chapter: Option<u32>,
    chunk: Option<usize>,
    attempt: Option<u32>,
    ok: bool,
    duration_ms: u64,
    ttft_ms: Option<u64>,
    prompt_tokens: u64,
    cached_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    tokens_per_sec: f64,
    cost_usd: f64,
    error: Option<String>,
}

fn v_u64(v: &serde_json::Value, key: &str) -> u64 {
    v.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0)
}

fn v_f64(v: &serde_json::Value, key: &str) -> f64 {
    v.get(key)
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0)
}

fn v_str(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Parse one `llm_finished` JSONL line; `None` for any other record type
/// or malformed input. No ts filtering here (see `in_run`).
fn parse_llm_record(line: &str) -> Option<LlmRecord> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("type").and_then(serde_json::Value::as_str) != Some("llm_finished") {
        return None;
    }
    let opt_u = |key: &str| {
        v.get(key)
            .and_then(serde_json::Value::as_u64)
            .map(|n| n as u32)
    };
    Some(LlmRecord {
        id: v_str(&v, "id"),
        ts_ms: v_u64(&v, "ts_ms"),
        provider: v_str(&v, "provider"),
        model: v_str(&v, "model"),
        agent: {
            let a = v_str(&v, "agent");
            if a.is_empty() { "unknown".into() } else { a }
        },
        chapter: opt_u("chapter"),
        chunk: v
            .get("chunk")
            .and_then(serde_json::Value::as_u64)
            .map(|n| n as usize),
        attempt: opt_u("attempt"),
        ok: v
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        duration_ms: v_u64(&v, "duration_ms"),
        ttft_ms: v.get("ttft_ms").and_then(serde_json::Value::as_u64),
        prompt_tokens: v_u64(&v, "prompt_tokens"),
        cached_tokens: v_u64(&v, "cached_tokens"),
        completion_tokens: v_u64(&v, "completion_tokens"),
        total_tokens: v_u64(&v, "total_tokens"),
        tokens_per_sec: v_f64(&v, "tokens_per_sec"),
        cost_usd: v_f64(&v, "cost_usd"),
        error: v
            .get("error")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

fn in_run(r: &LlmRecord, start_ts_ms: u64) -> bool {
    r.ts_ms >= start_ts_ms
}

fn format_llm_line(r: &LlmRecord) -> String {
    if r.ok {
        format!(
            "✓ {} {} {} tok · {:.1} tok/s · {}ms · ${:.6}",
            r.agent, r.model, r.completion_tokens, r.tokens_per_sec, r.duration_ms, r.cost_usd
        )
    } else {
        format!(
            "✗ {} {} ch={} chunk={} attempt={} · {} · {}ms",
            r.agent,
            r.model,
            r.chapter.map_or_else(|| "-".into(), |c| c.to_string()),
            r.chunk.map_or_else(|| "-".into(), |c| c.to_string()),
            r.attempt.map_or_else(|| "-".into(), |c| c.to_string()),
            r.error.as_deref().unwrap_or("failed"),
            r.duration_ms
        )
    }
}

/// Incremental tail of the bus file: byte offset + partial-line buffer,
/// reset when the file shrinks (rotation). Dedupes by record id.
struct BusTail {
    path: PathBuf,
    offset: u64,
    partial: String,
    seen: HashSet<String>,
}

impl BusTail {
    fn new(path: PathBuf) -> Self {
        let offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Self {
            path,
            offset,
            partial: String::new(),
            seen: HashSet::new(),
        }
    }

    fn poll(&mut self, start_ts_ms: u64) -> Vec<LlmRecord> {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Vec::new();
        };
        if meta.len() < self.offset {
            self.offset = 0;
            self.partial.clear();
        }
        if meta.len() == self.offset {
            return Vec::new();
        }
        let Ok(mut f) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut bytes = Vec::new();
        if f.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        self.offset += bytes.len() as u64;
        self.partial.push_str(&String::from_utf8_lossy(&bytes));
        let mut out = Vec::new();
        while let Some(idx) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=idx).collect();
            if let Some(rec) = parse_llm_record(&line) {
                let first = self.seen.insert(rec.id.clone());
                if first && in_run(&rec, start_ts_ms) {
                    out.push(rec);
                }
            }
        }
        out
    }
}

/// Final authoritative sweep: read the rotated sibling (`<file>.1`) and the
/// current bus file whole, keep records at/after `start_ts_ms`, dedupe by
/// id against what live polling already collected.
fn collect_final(
    bus_path: &Path,
    start_ts_ms: u64,
    collected: &mut Vec<LlmRecord>,
    seen: &mut HashSet<String>,
) {
    let rotated = PathBuf::from(format!("{}.1", bus_path.display()));
    for path in [rotated, bus_path.to_path_buf()] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines() {
            if let Some(rec) = parse_llm_record(line)
                && in_run(&rec, start_ts_ms)
                && seen.insert(rec.id.clone())
            {
                collected.push(rec);
            }
        }
    }
    collected.sort_by(|a, b| a.ts_ms.cmp(&b.ts_ms).then_with(|| a.id.cmp(&b.id)));
}

// -------------------------------------------------------------- aggregation

#[derive(Debug, Clone, Default, PartialEq)]
struct AggReport {
    calls: u64,
    ok: u64,
    errors: u64,
    retries: u64,
    prompt_tokens: u64,
    completion_tokens: u64,
    cached_tokens: u64,
    total_tokens: u64,
    cost_usd: f64,
    duration_avg_ms: f64,
    duration_p50_ms: u64,
    duration_p95_ms: u64,
    duration_max_ms: u64,
    ttft_ms_avg: Option<f64>,
    tokens_per_sec_weighted: f64,
}

/// Nearest-rank percentile on an ascending-sorted slice.
fn percentile(sorted: &[u64], pct: u64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let n = sorted.len() as u64;
    let rank = (pct * n).div_ceil(100).clamp(1, n);
    sorted[(rank - 1) as usize]
}

fn agg_of(records: &[&LlmRecord]) -> AggReport {
    let mut agg = AggReport::default();
    let mut durations: Vec<u64> = Vec::with_capacity(records.len());
    let mut ttft_sum: u64 = 0;
    let mut ttft_n: u64 = 0;
    let mut duration_sum_ms: u64 = 0;
    for r in records {
        agg.calls += 1;
        if r.ok {
            agg.ok += 1
        } else {
            agg.errors += 1
        }
        if r.attempt.is_some_and(|a| a > 1) {
            agg.retries += 1;
        }
        agg.prompt_tokens += r.prompt_tokens;
        agg.completion_tokens += r.completion_tokens;
        agg.cached_tokens += r.cached_tokens;
        agg.total_tokens += r.total_tokens;
        agg.cost_usd += r.cost_usd;
        durations.push(r.duration_ms);
        duration_sum_ms += r.duration_ms;
        if let Some(t) = r.ttft_ms {
            ttft_sum += t;
            ttft_n += 1;
        }
    }
    durations.sort_unstable();
    if !durations.is_empty() {
        agg.duration_avg_ms = duration_sum_ms as f64 / durations.len() as f64;
        agg.duration_p50_ms = percentile(&durations, 50);
        agg.duration_p95_ms = percentile(&durations, 95);
        agg.duration_max_ms = *durations.last().unwrap_or(&0);
    }
    if ttft_n > 0 {
        agg.ttft_ms_avg = Some(ttft_sum as f64 / ttft_n as f64);
    }
    if duration_sum_ms > 0 {
        agg.tokens_per_sec_weighted =
            agg.completion_tokens as f64 / (duration_sum_ms as f64 / 1000.0);
    }
    agg
}

impl AggReport {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "calls": self.calls,
            "ok": self.ok,
            "errors": self.errors,
            "retries": self.retries,
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "cached_tokens": self.cached_tokens,
            "total_tokens": self.total_tokens,
            "cost_usd": self.cost_usd,
            "duration_ms": {
                "avg": self.duration_avg_ms,
                "p50": self.duration_p50_ms,
                "p95": self.duration_p95_ms,
                "max": self.duration_max_ms,
            },
            "ttft_ms_avg": self.ttft_ms_avg,
            "tokens_per_sec_weighted": self.tokens_per_sec_weighted,
        })
    }
}

fn slowest_calls(records: &[LlmRecord], limit: usize) -> Vec<serde_json::Value> {
    let mut refs: Vec<&LlmRecord> = records.iter().collect();
    refs.sort_by(|a, b| {
        b.duration_ms
            .cmp(&a.duration_ms)
            .then_with(|| a.ts_ms.cmp(&b.ts_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    refs.into_iter()
        .take(limit)
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "agent": r.agent,
                "provider": r.provider,
                "model": r.model,
                "chapter": r.chapter,
                "chunk": r.chunk,
                "attempt": r.attempt,
                "duration_ms": r.duration_ms,
                "completion_tokens": r.completion_tokens,
                "total_tokens": r.total_tokens,
                "tokens_per_sec": r.tokens_per_sec,
                "ok": r.ok,
                "error": r.error,
            })
        })
        .collect()
}

fn error_list(records: &[LlmRecord]) -> Vec<serde_json::Value> {
    records
        .iter()
        .filter(|r| !r.ok)
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "agent": r.agent,
                "model": r.model,
                "chapter": r.chapter,
                "chunk": r.chunk,
                "attempt": r.attempt,
                "duration_ms": r.duration_ms,
                "error": r.error,
            })
        })
        .collect()
}

fn per_chapter_report(records: &[LlmRecord], requested: &[u32]) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let mut emit = |chapter: Option<u32>| {
        let subset: Vec<&LlmRecord> = records.iter().filter(|r| r.chapter == chapter).collect();
        let agg = agg_of(&subset);
        let duration_total: u64 = subset.iter().map(|r| r.duration_ms).sum();
        let ok_rate = if agg.calls == 0 {
            serde_json::Value::Null
        } else {
            serde_json::json!(agg.ok as f64 / agg.calls as f64)
        };
        out.push(serde_json::json!({
            "chapter": chapter,
            "calls": agg.calls,
            "ok": agg.ok,
            "errors": agg.errors,
            "retries": agg.retries,
            "prompt_tokens": agg.prompt_tokens,
            "completion_tokens": agg.completion_tokens,
            "cached_tokens": agg.cached_tokens,
            "total_tokens": agg.total_tokens,
            "cost_usd": agg.cost_usd,
            "duration_ms_total": duration_total,
            "duration_ms": {
                "avg": agg.duration_avg_ms,
                "p50": agg.duration_p50_ms,
                "p95": agg.duration_p95_ms,
                "max": agg.duration_max_ms,
            },
            "ok_rate": ok_rate,
        }));
    };
    for ch in requested {
        emit(Some(*ch));
    }
    if records.iter().any(|r| r.chapter.is_none()) {
        emit(None);
    }
    out
}

// -------------------------------------------------------- footer / quality

#[derive(Debug, Clone, PartialEq)]
struct FinishedSummary {
    done: u64,
    failed: u64,
    need_review: u64,
    stopped: bool,
}

fn parse_finished_line(line: &str) -> Option<FinishedSummary> {
    let rest = line.split("finished: ").nth(1)?;
    let mut nums = [0u64; 3];
    let mut digits = String::new();
    let mut slot = 0;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            if slot >= 3 {
                break;
            }
            nums[slot] = digits.parse().ok()?;
            digits.clear();
            slot += 1;
            if slot == 3 {
                break;
            }
        }
    }
    if slot < 2 && !digits.is_empty() {
        nums[slot] = digits.parse().ok()?;
        slot += 1;
    }
    if slot < 3 {
        return None;
    }
    Some(FinishedSummary {
        done: nums[0],
        failed: nums[1],
        need_review: nums[2],
        stopped: rest.contains("(stopped)"),
    })
}

fn parse_finished(lines: &[String]) -> Option<FinishedSummary> {
    lines.iter().rev().find_map(|l| parse_finished_line(l))
}

#[derive(Debug, Clone, PartialEq)]
struct SessionFooter {
    file: String,
    wall_s: f64,
    wall_raw: String,
    api_calls: u64,
    tool_calls: u64,
    errors: u64,
    tokens: u64,
    cost_usd: f64,
}

/// `fmt_dur` shapes from session.rs: `123ms`, `12.3s`, `2m05s`.
fn parse_duration_s(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if let Some(ms) = s.strip_suffix("ms") {
        return ms.trim().parse::<f64>().ok().map(|v| v / 1000.0);
    }
    if let Some((mins, secs)) = s.split_once('m') {
        let secs = secs.strip_suffix('s').unwrap_or(secs);
        return Some(mins.trim().parse::<f64>().ok()? * 60.0 + secs.trim().parse::<f64>().ok()?);
    }
    s.strip_suffix('s')
        .and_then(|v| v.trim().parse::<f64>().ok())
}

fn parse_session_footer(text: &str, file_name: &str) -> Option<SessionFooter> {
    let line = text.lines().rev().find(|l| l.contains("session end"))?;
    let segs: Vec<&str> = line.split('·').map(str::trim).collect();
    if segs.len() < 8 {
        return None;
    }
    let num = |seg: &str| -> Option<u64> { seg.split_whitespace().next()?.parse::<u64>().ok() };
    let wall_raw = segs[2].to_string();
    let cost_raw = segs[7]
        .trim()
        .trim_start_matches('$')
        .trim()
        .trim_end_matches('=')
        .trim();
    Some(SessionFooter {
        file: file_name.to_string(),
        wall_s: parse_duration_s(&wall_raw)?,
        wall_raw,
        api_calls: num(segs[3])?,
        tool_calls: num(segs[4])?,
        errors: num(segs[5])?,
        tokens: num(segs[6])?,
        cost_usd: cost_raw.parse::<f64>().ok()?,
    })
}

fn newest_session(project_dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(project_dir).ok()?.flatten() {
        let p = e.path();
        let name_ok = p
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("session-") && s.ends_with(".log"));
        if !name_ok {
            continue;
        }
        let modified = e.metadata().and_then(|m| m.modified()).ok()?;
        if best.as_ref().is_none_or(|(t, _)| modified >= *t) {
            best = Some((modified, p));
        }
    }
    best.map(|(_, p)| p)
}

/// Entries in CHARACTERS.md / GLOSSARY.md: the `honya:data` JSON block
/// holds `{"characters":[...]}` / `{"terms":[...]}` (see
/// src/workspace/domain/{characters,glossary}.rs). Fallback signal:
/// `- ` bullet lines outside the data block are not counted separately;
/// bullets are reported as their own field for transparency.
fn metadata_file_report(path: &Path, data_key: &str) -> serde_json::Value {
    let Ok(bytes) = std::fs::read(path) else {
        return serde_json::json!({
            "present": false, "entries": null, "bullet_lines": 0, "bytes": 0,
        });
    };
    let text = String::from_utf8_lossy(&bytes);
    let bullet_lines = text
        .lines()
        .filter(|l| l.trim_start().starts_with("- "))
        .count();
    let mut entries: Option<usize> = None;
    if let Some(start) = text.find("<!-- honya:data") {
        let after = &text[start..];
        if let Some(end) = after.find("honya:data -->") {
            let inner = after[..end].trim_start_matches("<!-- honya:data").trim();
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(inner) {
                entries = v
                    .get(data_key)
                    .and_then(serde_json::Value::as_array)
                    .map(Vec::len);
            }
        }
    }
    serde_json::json!({
        "present": true,
        "entries": entries,
        "bullet_lines": bullet_lines,
        "bytes": bytes.len(),
    })
}

fn char_count(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).chars().count() as u64)
}

fn chapter_quality(project_dir: &Path, volume: u32, ch: u32) -> serde_json::Value {
    let vol_dir = project_dir.join(format!("Vol_{volume:02}"));
    let raw_path = vol_dir.join("raw").join(format!("ch_{ch:03}.md"));
    let translated_path = vol_dir.join("translated").join(format!("ch_{ch:03}.md"));
    let raw_chars = char_count(&raw_path);
    let translated_chars = char_count(&translated_path);
    let mut flags: Vec<&str> = Vec::new();
    match raw_chars {
        None => flags.push("raw_missing"),
        Some(0) => flags.push("raw_empty"),
        _ => {}
    }
    match translated_chars {
        None => flags.push("translated_missing"),
        Some(0) => flags.push("translated_empty"),
        _ => {}
    }
    let ratio = match (raw_chars, translated_chars) {
        (Some(raw), Some(tr)) if raw > 0 => Some(tr as f64 / raw as f64),
        _ => None,
    };
    serde_json::json!({
        "chapter": ch,
        "raw_chars": raw_chars,
        "translated_chars": translated_chars,
        "ratio": ratio,
        "flags": flags,
    })
}

fn cross_check_notes(footer: &SessionFooter, total: &AggReport, wall_s: f64) -> Vec<String> {
    let mut notes = Vec::new();
    if footer.api_calls != total.calls {
        notes.push(format!(
            "session footer api_calls {} != bus llm calls {}",
            footer.api_calls, total.calls
        ));
    }
    if footer.tokens != total.total_tokens {
        notes.push(format!(
            "session footer tokens {} != bus total_tokens {}",
            footer.tokens, total.total_tokens
        ));
    }
    if (footer.cost_usd - total.cost_usd).abs() > 0.000_001 {
        notes.push(format!(
            "session footer cost ${:.6} != bus cost ${:.6}",
            footer.cost_usd, total.cost_usd
        ));
    }
    if footer.errors != total.errors {
        notes.push(format!(
            "session footer errors {} != bus llm errors {} (footer also counts tool/log errors)",
            footer.errors, total.errors
        ));
    }
    if (footer.wall_s - wall_s).abs() > 2.0 {
        notes.push(format!(
            "session footer wall {:.1}s differs from bench wall {:.1}s by >2s (spawn/startup not in session wall)",
            footer.wall_s, wall_s
        ));
    }
    notes
}

// ------------------------------------------------------------------- report

fn report_path(manifest: &Path) -> PathBuf {
    let dir = manifest.join("benches").join("results");
    let mut path = dir.join(format!("{}.json", stamp14()));
    if path.exists() {
        path = dir.join(format!("{}-{}.json", stamp14(), std::process::id()));
    }
    path
}

fn write_report(manifest: &Path, report: &serde_json::Value) -> Result<PathBuf, String> {
    let path = report_path(manifest);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let text =
        serde_json::to_string_pretty(report).map_err(|e| format!("report serialize: {e}"))?;
    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

fn tail_lines(lines: &[String], n: usize) -> Vec<String> {
    let skip = lines.len().saturating_sub(n);
    lines[skip..].to_vec()
}

// ---------------------------------------------------------------------- run

struct ImportOutcome {
    exit_code: i32,
    wall_s: f64,
    stdout: String,
    stderr: String,
}

fn run_import(
    bin: &Path,
    epub: &Path,
    title: &str,
    workdir: &Path,
    config_override: Option<&Path>,
) -> Result<ImportOutcome, String> {
    let started = Instant::now();
    let mut cmd = Command::new(bin);
    cmd.args(["--import"])
        .arg(epub)
        .args(["--project", title])
        .current_dir(workdir)
        .stdin(Stdio::null());
    apply_child_env(&mut cmd, config_override);
    let out = cmd
        .output()
        .map_err(|e| format!("cannot spawn {} --import: {e}", bin.display()))?;
    Ok(ImportOutcome {
        exit_code: out.status.code().unwrap_or(-1),
        wall_s: started.elapsed().as_secs_f64(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn base_report(
    opts: &Opts,
    epub: &Path,
    bin: &Path,
    workdir: &Path,
    slug: &str,
) -> serde_json::Value {
    let config_dir =
        effective_config_dir(opts.config_dir.as_deref(), &|name| std::env::var(name).ok());
    serde_json::json!({
        "tool": "pipeline_bench",
        "schema": 1,
        "mode": if opts.plan { "plan" } else { "run" },
        "epub": epub.display().to_string(),
        "binary": bin.display().to_string(),
        "volume": opts.volume,
        "chapters": opts.chapters,
        "imported_chapters_total": serde_json::Value::Null,
        "prose_chapters_total": serde_json::Value::Null,
        "bench_chapters": [],
        "volume_truncated": false,
        "truncated_chapters": 0,
        "translated_stubs_removed": 0,
        "keep": opts.keep,
        "config_dir": config_dir.display().to_string(),
        "config_dir_override": opts.config_dir.as_ref().map(|p| p.display().to_string()),
        "provider_key_present": provider_key_present(&config_dir),
        "workdir": workdir.display().to_string(),
        "project_slug": slug,
        "started_at_ms": now_ms(),
    })
}

/// Report status for a headless run: the child exits 0 even when the queue
/// stopped with failed chapters (observed in the Faceless live smoke:
/// exit 0 with `finished: 0 done, 2 failed (stopped)`), so a bench run is
/// only "ok" when the child succeeded *and* no chapter failed/stopped.
fn run_status(exit_code: i32, finished: Option<&FinishedSummary>) -> &'static str {
    let finished_failed = matches!(finished, Some(f) if f.failed > 0 || f.stopped);
    if exit_code != 0 || finished_failed {
        "failed"
    } else {
        "ok"
    }
}
fn print_summary(report: &serde_json::Value) {
    let wall = report
        .get("wall_time_s")
        .and_then(serde_json::Value::as_f64);
    let total = report.get("total");
    let calls = total
        .and_then(|t| t.get("calls"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cost = total
        .and_then(|t| t.get("cost_usd"))
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0);
    let tps = total
        .and_then(|t| t.get("tokens_per_sec_weighted"))
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(0.0);
    println!("--- pipeline_bench summary ---");
    if let Some(w) = wall {
        println!("wall_time: {w:.1}s");
    }
    if let Some(code) = report.get("exit_code").and_then(serde_json::Value::as_i64) {
        println!("headless exit code: {code}");
    }
    println!("llm calls: {calls} · weighted {tps:.1} tok/s · cost ${cost:.6}");
    if report
        .get("volume_truncated")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        println!(
            "volume truncated: kept bench chapters {:?} ({} imported, {} prose, {} raw files deleted)",
            report
                .get("bench_chapters")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(serde_json::Value::as_u64)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            report
                .get("imported_chapters_total")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            report
                .get("prose_chapters_total")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            report
                .get("truncated_chapters")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
        );
    }
    if let Some(report_path) = report
        .get("report_path")
        .and_then(serde_json::Value::as_str)
    {
        println!("report: {report_path}");
    }
    if report.get("keep").and_then(serde_json::Value::as_bool) == Some(true)
        && let Some(wd) = report.get("workdir").and_then(serde_json::Value::as_str)
    {
        println!("workdir kept: {wd}");
    }
}

fn finish(
    opts: &Opts,
    manifest: &Path,
    mut report: serde_json::Value,
    workdir: &Path,
    exit: i32,
) -> i32 {
    match write_report(manifest, &report) {
        Ok(path) => {
            if let Some(obj) = report.as_object_mut() {
                obj.insert(
                    "report_path".into(),
                    serde_json::Value::String(path.display().to_string()),
                );
            }
            println!("report written to {}", path.display());
            print_summary(&report);
        }
        Err(e) => {
            eprintln!("pipeline_bench: {e}");
            if !opts.keep {
                cleanup_workdir(workdir);
            }
            return 1;
        }
    }
    if opts.keep {
        println!("workdir kept: {}", workdir.display());
    } else {
        cleanup_workdir(workdir);
        println!("workdir deleted: {}", workdir.display());
    }
    exit
}

fn run_pipeline(opts: &Opts) -> i32 {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cwd = std::env::current_dir().unwrap_or_else(|_| manifest.clone());

    let epub = match choose_epub(opts.epub.as_deref(), &manifest, &cwd) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pipeline_bench: {e}");
            return 1;
        }
    };
    let bin = match resolve_binary(&manifest) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pipeline_bench: {e}");
            return 1;
        }
    };
    let (workdir, marker) = match make_workdir() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("pipeline_bench: {e}");
            return 1;
        }
    };
    // Slug-safe by construction ([a-z0-9-]); shoya's slugify is the identity here.
    let slug = format!("shoya-bench-{marker}");
    println!("epub: {}", epub.display());
    println!("binary: {}", bin.display());
    println!("workdir: {}", workdir.display());
    println!("chapters: {:?} (volume {})", opts.chapters, opts.volume);

    // ---- import -------------------------------------------------------
    let import = match run_import(&bin, &epub, &slug, &workdir, opts.config_dir.as_deref()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("pipeline_bench: {e}");
            if !opts.keep {
                cleanup_workdir(&workdir);
            }
            return 1;
        }
    };
    for line in import.stdout.lines() {
        println!("| {line}");
    }
    if !import.stderr.is_empty() {
        for line in import.stderr.lines() {
            eprintln!("! {line}");
        }
    }
    let project_dir = find_project_dir(&workdir, &slug);
    let (available, _import_vol) = if project_dir.is_dir() {
        list_raw_chapters(&project_dir)
    } else {
        (Vec::new(), None)
    };
    println!(
        "import: exit {} in {:.1}s · {} raw chapters available: {:?}",
        import.exit_code,
        import.wall_s,
        available.len(),
        available
    );

    let mut base = base_report(opts, &epub, &bin, &workdir, &slug);
    if let Some(o) = base.as_object_mut() {
        o.insert(
            "project_dir".into(),
            serde_json::Value::String(project_dir.display().to_string()),
        );
        o.insert(
            "import".into(),
            serde_json::json!({
                "exit_code": import.exit_code,
                "wall_time_s": import.wall_s,
                "stdout_tail": tail_lines(
                    &import.stdout.lines().map(str::to_string).collect::<Vec<_>>(), 50),
                "stderr": import.stderr,
                "chapters_found": available.len(),
                "chapter_numbers": available,
            }),
        );
    }

    if import.exit_code != 0 || !project_dir.is_dir() {
        let msg = if import.exit_code != 0 {
            format!("import failed with exit code {}", import.exit_code)
        } else {
            format!(
                "import produced no project directory at {}",
                project_dir.display()
            )
        };
        eprintln!("pipeline_bench: {msg} (see report)");
        if let Some(obj) = base.as_object_mut() {
            obj.insert("status".into(), serde_json::json!("import_failed"));
            obj.insert("exit_code".into(), serde_json::Value::Null);
            obj.insert("wall_time_s".into(), serde_json::Value::Null);
            obj.insert("notes".into(), serde_json::json!([msg]));
        }
        return finish(opts, &manifest, base, &workdir, 1);
    }

    // ---- truncate volume to bench chapters ---------------------------
    // The volume-wide bible prepass/scan reads every raw/ch_*.md of the
    // imported volume, so --chapters alone would not bound cost/time on a
    // 273-chapter book. Keep only the selected bench chapters in this temp
    // project (the source EPUB under benches/bookes/ is never touched).
    let vol_dir = project_dir.join(format!("Vol_{:02}", opts.volume));
    let sizes = raw_chapter_sizes(&vol_dir);
    let imported_total = sizes.len();
    let explicit_arg: Option<&[u32]> = if opts.chapters_explicit {
        Some(&opts.chapters)
    } else {
        None
    };
    let (bench_chapters, prose_total) =
        select_bench_chapters(&sizes, explicit_arg, opts.chapters.len());
    let mut trunc_notes: Vec<String> = Vec::new();
    if opts.chapters_explicit {
        for n in &opts.chapters {
            if !sizes.iter().any(|(num, _)| num == n) {
                trunc_notes.push(format!(
                    "explicitly requested chapter {n} not present in {}",
                    vol_dir.join("raw").display()
                ));
            }
        }
    } else if bench_chapters.len() < opts.chapters.len() {
        trunc_notes.push(format!(
            "only {} prose chapters (>= {PROSE_MIN_BYTES} bytes) in volume, requested {}",
            bench_chapters.len(),
            opts.chapters.len()
        ));
    }
    if bench_chapters.is_empty() {
        let msg = format!(
            "no bench chapters selectable in {} ({} raw chapters imported, {} prose >= {PROSE_MIN_BYTES} bytes; import writes Vol_01, so --volume must match an imported volume)",
            vol_dir.display(),
            imported_total,
            prose_total
        );
        eprintln!("pipeline_bench: {msg} (see report)");
        trunc_notes.push(msg);
        if let Some(obj) = base.as_object_mut() {
            obj.insert(
                "status".into(),
                serde_json::json!(if opts.plan { "plan" } else { "failed" }),
            );
            obj.insert("exit_code".into(), serde_json::Value::Null);
            obj.insert("wall_time_s".into(), serde_json::Value::Null);
            obj.insert(
                "imported_chapters_total".into(),
                serde_json::json!(imported_total),
            );
            obj.insert(
                "prose_chapters_total".into(),
                serde_json::json!(prose_total),
            );
            obj.insert("bench_chapters".into(), serde_json::json!([] as [u32; 0]));
            obj.insert("notes".into(), serde_json::json!(trunc_notes));
        }
        return finish(
            opts,
            &manifest,
            base,
            &workdir,
            if opts.plan { 0 } else { 1 },
        );
    }
    let (deleted_raw, deleted_stubs) = match truncate_volume(&vol_dir, &bench_chapters) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("pipeline_bench: truncation failed: {e} (see report)");
            trunc_notes.push(format!("truncation failed: {e}"));
            if let Some(obj) = base.as_object_mut() {
                obj.insert("status".into(), serde_json::json!("failed"));
                obj.insert("exit_code".into(), serde_json::Value::Null);
                obj.insert("wall_time_s".into(), serde_json::Value::Null);
                obj.insert(
                    "imported_chapters_total".into(),
                    serde_json::json!(imported_total),
                );
                obj.insert(
                    "prose_chapters_total".into(),
                    serde_json::json!(prose_total),
                );
                obj.insert("bench_chapters".into(), serde_json::json!(bench_chapters));
                obj.insert("notes".into(), serde_json::json!(trunc_notes));
            }
            return finish(opts, &manifest, base, &workdir, 1);
        }
    };
    println!(
        "truncation: {} raw chapters imported, {} prose (>= {PROSE_MIN_BYTES} bytes), keeping bench chapters {:?}, deleted {} raw files + {} translated stubs",
        imported_total, prose_total, bench_chapters, deleted_raw, deleted_stubs
    );
    if let Some(obj) = base.as_object_mut() {
        obj.insert(
            "imported_chapters_total".into(),
            serde_json::json!(imported_total),
        );
        obj.insert(
            "prose_chapters_total".into(),
            serde_json::json!(prose_total),
        );
        obj.insert("bench_chapters".into(), serde_json::json!(bench_chapters));
        obj.insert("volume_truncated".into(), serde_json::json!(true));
        obj.insert("truncated_chapters".into(), serde_json::json!(deleted_raw));
        obj.insert(
            "translated_stubs_removed".into(),
            serde_json::json!(deleted_stubs),
        );
    }

    // ---- plan mode ----------------------------------------------------
    if opts.plan {
        let missing: Vec<u32> = opts
            .chapters
            .iter()
            .filter(|c| !available.contains(c))
            .copied()
            .collect();
        println!(
            "plan: import done, {imported_total} raw chapters imported, {prose_total} prose (>= {PROSE_MIN_BYTES} bytes); bench chapters kept: {bench_chapters:?} (deleted {deleted_raw} raw files + {deleted_stubs} translated stubs); requested {:?} (explicit={}, missing {:?})",
            opts.chapters, opts.chapters_explicit, missing
        );
        println!("plan: no headless run, no LLM calls made");
        if let Some(obj) = base.as_object_mut() {
            obj.insert("status".into(), serde_json::json!("plan"));
            obj.insert("exit_code".into(), serde_json::Value::Null);
            obj.insert("wall_time_s".into(), serde_json::Value::Null);
            obj.insert(
                "plan".into(),
                serde_json::json!({
                    "requested_chapters": opts.chapters,
                    "chapters_explicit": opts.chapters_explicit,
                    "available_chapters": available,
                    "bench_chapters": bench_chapters,
                    "missing_chapters": missing,
                }),
            );
            let mut plan_notes = vec!["plan mode: import only, no LLM calls made".to_string()];
            plan_notes.extend(trunc_notes.iter().cloned());
            obj.insert("notes".into(), serde_json::json!(plan_notes));
            obj.insert(
                "quality".into(),
                serde_json::json!({
                    "chapters": bench_chapters.iter()
                        .map(|ch| chapter_quality(&project_dir, opts.volume, *ch))
                        .collect::<Vec<_>>(),
                    "characters": metadata_file_report(&project_dir.join("CHARACTERS.md"), "characters"),
                    "glossary": metadata_file_report(&project_dir.join("GLOSSARY.md"), "terms"),
                    "finished_summary": null,
                    "needs_review": null,
                }),
            );
        }
        return finish(opts, &manifest, base, &workdir, 0);
    }

    // ---- headless run, live -------------------------------------------
    let config_dir = effective_config_dir(opts.config_dir.as_deref(), &|n| std::env::var(n).ok());
    let bus_path = config_dir.join(BUS_FILE);
    let start_ts_ms = now_ms();
    let chapters_csv = bench_chapters
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let mut cmd = Command::new(&bin);
    cmd.args(["--headless", "--project", &slug, "--volume"])
        .arg(opts.volume.to_string())
        .args(["--chapters", &chapters_csv])
        .current_dir(&workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    apply_child_env(&mut cmd, opts.config_dir.as_deref());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("pipeline_bench: cannot spawn headless run: {e}");
            if !opts.keep {
                cleanup_workdir(&workdir);
            }
            return 1;
        }
    };
    let child_stdout = child.stdout.take().expect("stdout piped");
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let captured = Arc::clone(&captured);
        std::thread::spawn(move || {
            let reader = BufReader::new(child_stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                println!("| {line}");
                if let Ok(mut guard) = captured.lock() {
                    guard.push(line);
                }
            }
        })
    };

    let mut tail = BusTail::new(bus_path.clone());
    let mut collected: Vec<LlmRecord> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let run_started = Instant::now();
    let exit_code: i32;
    loop {
        for rec in tail.poll(start_ts_ms) {
            println!("{}", format_llm_line(&rec));
            if seen.insert(rec.id.clone()) {
                collected.push(rec);
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code().unwrap_or(-1);
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(BUS_POLL_MS)),
            Err(e) => {
                eprintln!("pipeline_bench: waiting for headless child failed: {e}");
                exit_code = -1;
                break;
            }
        }
    }
    let wall_s = run_started.elapsed().as_secs_f64();
    let _ = reader.join();
    // Drain anything written just before exit, then the authoritative sweep.
    for rec in tail.poll(start_ts_ms) {
        if seen.insert(rec.id.clone()) {
            collected.push(rec);
        }
    }
    collect_final(&bus_path, start_ts_ms, &mut collected, &mut seen);
    let stdout_lines: Vec<String> = captured.lock().map(|g| g.clone()).unwrap_or_default();
    println!(
        "headless done: exit {exit_code} · wall {wall_s:.1}s · {} llm_finished records",
        collected.len()
    );

    // ---- session footer (cross-check) ----------------------------------
    let mut footer: Option<SessionFooter> = None;
    if let Some(session_path) = newest_session(&project_dir) {
        let fname = session_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("session.log")
            .to_string();
        // The writer flushes the footer around child exit; give it a moment.
        for _ in 0..10 {
            let text = std::fs::read_to_string(&session_path).ok();
            if let Some(f) = text
                .as_deref()
                .and_then(|t| parse_session_footer(t, &fname))
            {
                footer = Some(f);
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    // ---- aggregation + quality -----------------------------------------
    let all_refs: Vec<&LlmRecord> = collected.iter().collect();
    let total = agg_of(&all_refs);
    let mut by_agent: BTreeMap<String, Vec<&LlmRecord>> = BTreeMap::new();
    for r in &collected {
        by_agent.entry(r.agent.clone()).or_default().push(r);
    }
    let agents_json: serde_json::Map<String, serde_json::Value> = by_agent
        .iter()
        .map(|(name, recs)| (name.clone(), agg_of(recs).to_json()))
        .collect();
    let finished = parse_finished(&stdout_lines);
    let mut notes = trunc_notes.clone();
    notes.extend(
        footer
            .as_ref()
            .map(|f| cross_check_notes(f, &total, wall_s))
            .unwrap_or_default(),
    );
    let quality_chapters: Vec<serde_json::Value> = bench_chapters
        .iter()
        .map(|ch| chapter_quality(&project_dir, opts.volume, *ch))
        .collect();

    if let Some(obj) = base.as_object_mut() {
        obj.insert(
            "status".into(),
            serde_json::json!(run_status(exit_code, finished.as_ref())),
        );
        obj.insert("exit_code".into(), serde_json::json!(exit_code));
        obj.insert("wall_time_s".into(), serde_json::json!(wall_s));
        obj.insert(
            "run".into(),
            serde_json::json!({
                "start_ts_ms": start_ts_ms,
                "wall_time_s": wall_s,
                "exit_code": exit_code,
                "chapters_csv": chapters_csv,
            }),
        );
        obj.insert("agents".into(), serde_json::Value::Object(agents_json));
        obj.insert("total".into(), total.to_json());
        obj.insert(
            "slowest_calls".into(),
            serde_json::json!(slowest_calls(&collected, 10)),
        );
        obj.insert("errors".into(), serde_json::json!(error_list(&collected)));
        obj.insert(
            "per_chapter".into(),
            serde_json::json!(per_chapter_report(&collected, &bench_chapters)),
        );
        obj.insert(
            "quality".into(),
            serde_json::json!({
                "chapters": quality_chapters,
                "finished_summary": finished.as_ref().map(|f| serde_json::json!({
                    "done": f.done, "failed": f.failed,
                    "need_review": f.need_review, "stopped": f.stopped,
                })),
                "needs_review": finished.as_ref().map(|f| f.need_review),
                "characters": metadata_file_report(&project_dir.join("CHARACTERS.md"), "characters"),
                "glossary": metadata_file_report(&project_dir.join("GLOSSARY.md"), "terms"),
            }),
        );
        obj.insert(
            "session_footer".into(),
            footer.as_ref().map_or(serde_json::Value::Null, |f| {
                serde_json::json!({
                    "file": f.file,
                    "wall_s": f.wall_s,
                    "wall_raw": f.wall_raw,
                    "api_calls": f.api_calls,
                    "tool_calls": f.tool_calls,
                    "errors": f.errors,
                    "tokens": f.tokens,
                    "cost_usd": f.cost_usd,
                })
            }),
        );
        obj.insert(
            "bus".into(),
            serde_json::json!({
                "file": bus_path.display().to_string(),
                "records_in_run": collected.len(),
            }),
        );
        obj.insert(
            "headless_stdout_tail".into(),
            serde_json::json!(tail_lines(&stdout_lines, 50)),
        );
        obj.insert("notes".into(), serde_json::json!(notes));
    }

    let exit = if opts.strict && exit_code != 0 { 1 } else { 0 };
    finish(opts, &manifest, base, &workdir, exit)
}

// ---------------------------------------------------------------- self-test
// Fixture checks for the pure parsers/aggregation. These run via
// `--self-test` and via the debug smoke run under `cargo test` (see module
// doc): `#[cfg(test)]` libtest tests cannot run in a `harness = false`
// bench binary, so the checks are plain functions returning Result.

const START: u64 = 1_700_000_000_000;
const FIXTURE_LINES: [&str; 6] = [
    // ok call, translator ch1 chunk0 attempt1
    r#"{"type":"llm_finished","id":"llm-1","ts_ms":1700000001000,"provider":"p","model":"m1","agent":"translator","chapter":1,"chunk":0,"attempt":1,"ok":true,"duration_ms":1000,"ttft_ms":200,"prompt_tokens":100,"cached_tokens":10,"completion_tokens":50,"total_tokens":150,"tokens_per_sec":50.0,"cost_usd":0.001,"error":null}"#,
    // ok call, translator ch1 chunk1 attempt1 (slowest)
    r#"{"type":"llm_finished","id":"llm-2","ts_ms":1700000002000,"provider":"p","model":"m1","agent":"translator","chapter":1,"chunk":1,"attempt":1,"ok":true,"duration_ms":3000,"ttft_ms":400,"prompt_tokens":200,"cached_tokens":0,"completion_tokens":150,"total_tokens":350,"tokens_per_sec":50.0,"cost_usd":0.003,"error":null}"#,
    // error call, reviewer ch2 attempt2 (retry)
    r#"{"type":"llm_finished","id":"llm-3","ts_ms":1700000003000,"provider":"p","model":"m2","agent":"reviewer","chapter":2,"chunk":0,"attempt":2,"ok":false,"duration_ms":2000,"ttft_ms":null,"prompt_tokens":10,"cached_tokens":0,"completion_tokens":0,"total_tokens":10,"tokens_per_sec":0.0,"cost_usd":0.0,"error":"boom"}"#,
    // foreign record before run start — must be filtered out
    r#"{"type":"llm_finished","id":"llm-0","ts_ms":1699999999999,"provider":"p","model":"m1","agent":"translator","chapter":1,"chunk":0,"attempt":1,"ok":true,"duration_ms":99999,"ttft_ms":1,"prompt_tokens":9999,"cached_tokens":0,"completion_tokens":9999,"total_tokens":19998,"tokens_per_sec":1.0,"cost_usd":9.99,"error":null}"#,
    // non-llm record — ignored
    r#"{"type":"tool_finished","id":"tool-1","ts_ms":1700000001500,"name":"x","context":"","ok":true,"duration_ms":5,"detail":""}"#,
    // malformed — ignored
    "{not json",
];

fn fixture_records() -> Vec<LlmRecord> {
    FIXTURE_LINES
        .iter()
        .filter_map(|l| parse_llm_record(l))
        .filter(|r| in_run(r, START))
        .collect()
}

fn check(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg.into()) }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn test_filter_ts() -> Result<(), String> {
    let parsed: Vec<LlmRecord> = FIXTURE_LINES
        .iter()
        .filter_map(|l| parse_llm_record(l))
        .collect();
    check(
        parsed.len() == 4,
        format!("expected 4 llm records parsed, got {}", parsed.len()),
    )?;
    let recs = fixture_records();
    check(
        recs.len() == 3,
        format!("ts filter must keep 3, got {}", recs.len()),
    )?;
    check(
        recs.iter().all(|r| r.id != "llm-0"),
        "pre-run record llm-0 must be filtered by ts_ms",
    )?;
    check(recs.iter().all(|r| !r.id.is_empty()), "ids must be parsed")
}

fn test_aggregation() -> Result<(), String> {
    let recs = fixture_records();
    let refs: Vec<&LlmRecord> = recs.iter().collect();
    let agg = agg_of(&refs);
    check(
        agg.calls == 3 && agg.ok == 2 && agg.errors == 1,
        format!("calls/ok/errors: {agg:?}"),
    )?;
    check(
        agg.retries == 1,
        format!("retries (attempt>1) = {}, want 1", agg.retries),
    )?;
    check(
        agg.prompt_tokens == 310
            && agg.completion_tokens == 200
            && agg.cached_tokens == 10
            && agg.total_tokens == 510,
        format!("token sums: {agg:?}"),
    )?;
    check(
        close(agg.cost_usd, 0.004),
        format!("cost {} want 0.004", agg.cost_usd),
    )?;
    // durations [1000,3000,2000] sorted [1000,2000,3000]
    check(
        close(agg.duration_avg_ms, 2000.0),
        format!("avg {} want 2000", agg.duration_avg_ms),
    )?;
    check(
        agg.duration_p50_ms == 2000,
        format!(
            "p50 {} want 2000 (nearest-rank ceil(0.5*3)=2)",
            agg.duration_p50_ms
        ),
    )?;
    check(
        agg.duration_p95_ms == 3000,
        format!("p95 {} want 3000", agg.duration_p95_ms),
    )?;
    check(agg.duration_max_ms == 3000, "max duration")?;
    check(
        agg.ttft_ms_avg.is_some_and(|t| close(t, 300.0)),
        format!(
            "ttft avg {:?} want Some(300) (error record has None)",
            agg.ttft_ms_avg
        ),
    )?;
    check(
        close(agg.tokens_per_sec_weighted, 200.0 / 6.0),
        format!(
            "weighted tok/s {} want {}",
            agg.tokens_per_sec_weighted,
            200.0 / 6.0
        ),
    )?;
    // per-agent: translator only (2 calls)
    let tr: Vec<&LlmRecord> = recs.iter().filter(|r| r.agent == "translator").collect();
    let a = agg_of(&tr);
    check(
        a.calls == 2 && a.prompt_tokens == 300 && a.completion_tokens == 200,
        format!("translator agg {a:?}"),
    )?;
    check(
        a.duration_p50_ms == 1000,
        format!(
            "translator p50 {} want 1000 (ceil(0.5*2)=1)",
            a.duration_p50_ms
        ),
    )?;
    check(a.duration_p95_ms == 3000, "translator p95")?;
    Ok(())
}

fn test_slowest_and_errors() -> Result<(), String> {
    let recs = fixture_records();
    let slow = slowest_calls(&recs, 10);
    check(slow.len() == 3, "slowest must list all 3")?;
    let ids: Vec<&str> = slow
        .iter()
        .filter_map(|v| v.get("id").and_then(|x| x.as_str()))
        .collect();
    check(
        ids == ["llm-2", "llm-3", "llm-1"],
        format!("slowest order {ids:?} want [llm-2 llm-3 llm-1]"),
    )?;
    let errs = error_list(&recs);
    check(errs.len() == 1, "exactly one error record")?;
    check(
        errs[0].get("agent").and_then(|v| v.as_str()) == Some("reviewer")
            && errs[0].get("error").and_then(|v| v.as_str()) == Some("boom"),
        format!("error entry {errs:?}"),
    )?;
    let per_ch = per_chapter_report(&recs, &[1, 2, 3]);
    check(
        per_ch.len() == 3,
        format!("per_chapter len {} (no null-chapter records)", per_ch.len()),
    )?;
    check(
        per_ch[0].get("calls").and_then(serde_json::Value::as_u64) == Some(2)
            && per_ch[0]
                .get("ok_rate")
                .and_then(serde_json::Value::as_f64)
                .is_some_and(|r| close(r, 1.0)),
        format!("ch1 entry {:?}", per_ch[0]),
    )?;
    check(
        per_ch[2].get("ok_rate").is_some_and(|v| v.is_null()),
        "ch3 with no calls must have null ok_rate",
    )
}

fn test_chapter_cap() -> Result<(), String> {
    check(
        resolve_chapters(Some("5")).is_err(),
        "--chapters 5 must be rejected",
    )?;
    check(
        resolve_chapters(Some("1,2,3,4,5")).is_err(),
        "--chapters 1,2,3,4,5 must be rejected",
    )?;
    check(
        resolve_chapters(Some("4")).map(|v| v.len()) == Ok(4),
        "--chapters 4 must give 4 chapters",
    )?;
    check(
        resolve_chapters(None) == Ok(vec![1, 2]),
        "default must be chapters [1,2]",
    )?;
    check(
        resolve_chapters(Some("1,2")) == Ok(vec![1, 2]),
        "explicit 1,2 must pass",
    )?;
    check(
        resolve_chapters(Some("10,11")) == Ok(vec![10, 11]),
        "explicit list entries are chapter numbers, not a count",
    )?;
    check(
        resolve_chapters(Some("0")).is_err(),
        "chapter 0 must be rejected",
    )?;
    check(
        resolve_chapters(Some("a,b")).is_err(),
        "non-numeric must be rejected",
    )?;
    // Via the full arg parser (this is the pre-subprocess gate).
    check(
        parse_args(&["--chapters".into(), "5".into()]).is_err(),
        "parse_args --chapters 5 must error",
    )?;
    check(
        parse_args(&["--chapters=1,2,3,4,5".into()]).is_err(),
        "parse_args --chapters=1,2,3,4,5 must error",
    )?;
    check(
        parse_args(&["--bench".into(), "--chapters".into(), "2".into()])
            .is_ok_and(|o| o.chapters == [1, 2] && o.explicit),
        "--bench marker is stripped; --chapters counts as explicit",
    )?;
    check(
        parse_args(&["--chapter".into(), "3".into()]).is_ok_and(|o| o.chapters == [3]),
        "--chapter 3 must be the explicit chapter list [3], not a count",
    )?;
    check(
        parse_args(&[
            "--chapter".into(),
            "3".into(),
            "--chapters".into(),
            "1".into(),
        ])
        .is_err(),
        "--chapter together with --chapters must error",
    )?;
    check(
        parse_args(&["--bench".into()]).is_ok_and(|o| !o.explicit),
        "--bench marker alone must not count as explicit run args",
    )
}

fn test_finished_parse() -> Result<(), String> {
    let line = "[2026-01-01T00:00:00Z] finished: 2 done, 1 failed, 3 need review";
    let f = parse_finished_line(line).ok_or("finished line must parse")?;
    check(
        f.done == 2 && f.failed == 1 && f.need_review == 3 && !f.stopped,
        format!("{f:?}"),
    )?;
    let stopped = parse_finished(&[
        "noise".to_string(),
        "[t] finished: 0 done, 0 failed, 1 need review (stopped)".to_string(),
    ])
    .ok_or("stopped line must parse")?;
    check(
        stopped.stopped && stopped.need_review == 1,
        format!("{stopped:?}"),
    )?;
    check(
        parse_finished(&["nothing here".to_string()]).is_none(),
        "no finished line → None",
    )
}

fn test_session_footer_parse() -> Result<(), String> {
    let text = "header\n[12:00:00.000] API x\n=== session end · 2026-12-18 12:00:10 · 12.3s · 5 api · 2 tools · 1 errors · 1234 tok · $0.012345 ===\n";
    let f = parse_session_footer(text, "session-x.log").ok_or("footer must parse")?;
    check(
        f.api_calls == 5 && f.tool_calls == 2 && f.errors == 1 && f.tokens == 1234,
        format!("{f:?}"),
    )?;
    check(
        close(f.cost_usd, 0.012345) && close(f.wall_s, 12.3),
        format!("{f:?}"),
    )?;
    check(
        close(parse_duration_s("250ms").unwrap_or(-1.0), 0.25),
        "ms duration",
    )?;
    check(
        close(parse_duration_s("2m05s").unwrap_or(-1.0), 125.0),
        "m:ss duration",
    )?;
    check(
        parse_session_footer("no footer here", "s.log").is_none(),
        "missing footer → None",
    )
}

fn test_binary_resolution_order() -> Result<(), String> {
    let manifest = Path::new("/repo");
    let cands = binary_candidates(manifest, Some("/cargo/shoya"), Some("/env/shoya"));
    check(
        cands[0].as_path() == Path::new("/cargo/shoya")
            && cands[1].as_path() == Path::new("/env/shoya"),
        format!("order must start CARGO_BIN_EXE, SHOYA_BIN: {cands:?}"),
    )?;
    check(
        cands[2].as_path() == Path::new("/repo/target/release/shoya")
            && cands[3].as_path() == Path::new("/repo/target/debug/shoya"),
        format!("fallbacks release then debug: {cands:?}"),
    )?;
    let picked = pick_binary(&cands, &|p| p == Path::new("/repo/target/debug/shoya"))?;
    check(
        picked.as_path() == Path::new("/repo/target/debug/shoya"),
        "first existing candidate wins",
    )?;
    check(
        pick_binary(&cands, &|_| false).is_err(),
        "no existing candidate must error with the tried list",
    )?;
    // Empty env values are skipped, not treated as paths.
    let cands2 = binary_candidates(manifest, Some(""), Some(""));
    check(
        cands2.len() == 2,
        format!("empty candidates skipped: {cands2:?}"),
    )
}

fn test_live_format() -> Result<(), String> {
    let recs = fixture_records();
    let ok = recs
        .iter()
        .find(|r| r.id == "llm-2")
        .ok_or("llm-2 fixture")?;
    let line = format_llm_line(ok);
    check(
        line.starts_with('✓') && line.contains("translator") && line.contains("3000ms"),
        format!("ok live line: {line}"),
    )?;
    let err = recs
        .iter()
        .find(|r| r.id == "llm-3")
        .ok_or("llm-3 fixture")?;
    let line = format_llm_line(err);
    check(
        line.starts_with('✗') && line.contains("boom") && line.contains("attempt=2"),
        format!("error live line: {line}"),
    )
}

fn test_config_dir_precedence() -> Result<(), String> {
    fn env_closure<'a>(vals: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name: &str| -> Option<String> {
            vals.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_string())
        }
    }
    let env = env_closure;
    let d = effective_config_dir(
        Some(Path::new("/ov")),
        &env(&[("SHOYA_CONFIG_DIR", "/cfg")]),
    );
    check(
        d.as_path() == Path::new("/ov"),
        "explicit --config-dir wins over env",
    )?;
    let d = effective_config_dir(
        None,
        &env(&[("SHOYA_CONFIG_DIR", "/cfg"), ("HOME", "/home/u")]),
    );
    check(d.as_path() == Path::new("/cfg"), "SHOYA_CONFIG_DIR next")?;
    let d = effective_config_dir(
        None,
        &env(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/home/u")]),
    );
    check(
        d.as_path() == Path::new("/xdg/honya"),
        "XDG_CONFIG_HOME/honya",
    )?;
    let d = effective_config_dir(None, &env(&[("HOME", "/home/u")]));
    check(
        d.as_path() == Path::new("/home/u/.config/honya"),
        "HOME fallback",
    )
}

fn test_truncation_selection() -> Result<(), String> {
    // Faceless-like shape: leading cover (44 B) + title page (101 B) are
    // not prose; chapters 3..5 are real prose; chapter 6 is another stub.
    let files: [(u32, u64); 6] = [
        (1, 44),
        (2, 101),
        (3, 11_595),
        (4, 13_297),
        (5, 11_772),
        (6, 12),
    ];
    check(
        prose_chapters(&files) == [3, 4, 5],
        format!("prose chapters {:?} want [3,4,5]", prose_chapters(&files)),
    )?;
    let (kept, prose_total) = select_bench_chapters(&files, None, 2);
    check(
        kept == [3, 4] && prose_total == 3,
        format!("count=2 kept {kept:?} prose_total {prose_total} want [3,4]/3"),
    )?;
    let (kept, _) = select_bench_chapters(&files, None, 4);
    check(
        kept == [3, 4, 5],
        format!("count=4 with only 3 prose chapters kept {kept:?} want [3,4,5]"),
    )?;
    let (kept, prose_total) = select_bench_chapters(&files, Some(&[5]), 1);
    check(
        kept == [5] && prose_total == 3,
        format!("explicit [5] kept {kept:?} want [5]"),
    )?;
    let (kept, _) = select_bench_chapters(&files, Some(&[1, 99]), 2);
    check(
        kept == [1],
        format!("explicit [1,99] kept {kept:?} want [1] (99 does not exist)"),
    )?;
    // Threshold boundary: exactly 800 bytes counts as prose, 799 does not.
    let edge: [(u32, u64); 2] = [(1, PROSE_MIN_BYTES), (2, PROSE_MIN_BYTES - 1)];
    check(
        prose_chapters(&edge) == [1],
        format!("threshold edge {:?} want [1]", prose_chapters(&edge)),
    )?;
    // Arg-parser side: count form is not explicit, comma form and
    // --chapter are.
    check(
        parse_args(&["--chapters".into(), "2".into()])
            .is_ok_and(|o| !o.chapters_explicit && o.chapters == [1, 2]),
        "--chapters 2 must be the count form (not explicit)",
    )?;
    check(
        parse_args(&["--chapters".into(), "10,11".into()])
            .is_ok_and(|o| o.chapters_explicit && o.chapters == [10, 11]),
        "--chapters 10,11 must be explicit",
    )?;
    check(
        parse_args(&["--chapter".into(), "3".into()])
            .is_ok_and(|o| o.chapters_explicit && o.chapters == [3]),
        "--chapter 3 must be explicit",
    )
}

fn test_run_status_semantics() -> Result<(), String> {
    let ok_finished = FinishedSummary {
        done: 2,
        failed: 0,
        need_review: 0,
        stopped: false,
    };
    let failed_finished = FinishedSummary {
        done: 0,
        failed: 2,
        need_review: 0,
        stopped: true,
    };
    check(
        run_status(0, Some(&ok_finished)) == "ok",
        "clean run must be ok",
    )?;
    check(
        run_status(0, None) == "ok",
        "exit 0 without finished line stays ok",
    )?;
    check(
        run_status(0, Some(&failed_finished)) == "failed",
        "exit 0 with 0 done / 2 failed (stopped) must be failed, not ok",
    )?;
    check(
        run_status(1, Some(&ok_finished)) == "failed",
        "child exit 1 must be failed",
    )?;
    check(
        run_status(1, None) == "failed",
        "child exit 1 without finished line must be failed",
    )
}

fn run_self_tests() -> i32 {
    type SelfTest = fn() -> Result<(), String>;
    let tests: [(&str, SelfTest); 11] = [
        ("parse_filter_ts", test_filter_ts),
        (
            "aggregation_sums_percentiles_weighted_tps",
            test_aggregation,
        ),
        ("slowest_calls_and_error_list", test_slowest_and_errors),
        ("chapter_cap_rejects_over_four", test_chapter_cap),
        ("finished_line_parse", test_finished_parse),
        ("session_footer_parse", test_session_footer_parse),
        ("binary_resolution_order", test_binary_resolution_order),
        ("llm_live_format", test_live_format),
        ("config_dir_precedence", test_config_dir_precedence),
        (
            "truncation_selects_first_n_prose",
            test_truncation_selection,
        ),
        ("run_status_failed_on_stopped", test_run_status_semantics),
    ];
    let mut failures = 0;
    for (name, f) in tests {
        match f() {
            Ok(()) => println!("self-test {name}: PASS"),
            Err(e) => {
                println!("self-test {name}: FAIL — {e}");
                failures += 1;
            }
        }
    }
    if failures == 0 {
        println!("self-tests: {}/{} passed", tests.len(), tests.len());
        0
    } else {
        eprintln!("self-tests: {failures} FAILED");
        1
    }
}

// --------------------------------------------------------------------- main

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("pipeline_bench: {e}\n\n{HELP}");
            std::process::exit(2);
        }
    };
    if opts.help {
        print!("{HELP}");
        return;
    }
    if opts.self_test {
        std::process::exit(run_self_tests());
    }
    // `cargo test` smoke-runs this binary (debug assertions, no explicit
    // args): only exercise fixtures, never spawn subprocesses or LLM calls.
    if cfg!(debug_assertions) && !opts.explicit {
        println!("pipeline_bench: debug smoke run (cargo test) — self-tests only, no subprocesses");
        std::process::exit(run_self_tests());
    }
    std::process::exit(run_pipeline(&opts));
}
