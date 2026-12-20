//! Per-translation-run session log: one clean, human-readable file per run in
//! the project directory (`session-YYYYMMDD-HHMMSS-pid<PID>.log`).
//!
//! Same records as the JSONL feed, rendered as timestamped one-liners with
//! chapter context, durations, tokens and cost — so a hanging or slow run can
//! be reconstructed afterwards (with an agent). Only the newest
//! [`SESSION_KEEP`] files are kept; the writer thread owns the file, so the
//! producer never blocks on disk IO.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::debug::bus::DebugRecord;

/// Keep the newest N session files per project directory.
pub const SESSION_KEEP: usize = 20;
/// Session files this module owns (rotation never touches anything else).
const SESSION_PREFIX: &str = "session-";

/// Filename for a new session log, e.g. `session-20261211-121650-pid318095.log`.
pub fn session_filename() -> String {
    let now = chrono::Local::now();
    format!(
        "session-{}-pid{}.log",
        now.format("%Y%m%d-%H%M%S"),
        std::process::id()
    )
}

fn stamp(ts_ms: u64) -> String {
    chrono::DateTime::<chrono::Local>::from(UNIX_EPOCH + Duration::from_millis(ts_ms))
        .format("%H:%M:%S%.3f")
        .to_string()
}

fn fmt_dur(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{:02}s", ms / 60_000, ms % 60_000 / 1000)
    }
}

/// Empty chapter context renders as nothing so tool/log lines stay compact.
fn ctx_prefix(chapter: Option<u32>, chunk: Option<usize>, attempt: Option<u32>) -> String {
    let ctx = crate::debug::feed::call_ctx(chapter, chunk, attempt);
    if ctx == "-" {
        String::new()
    } else {
        format!("{ctx} ")
    }
}

/// One clean log line per record. `None` is unreachable today (every record
/// renders) but keeps the writer tolerant of future variants.
pub(crate) fn render_session_line(rec: &DebugRecord) -> Option<String> {
    match rec {
        DebugRecord::LlmStarted {
            ts_ms,
            provider,
            model,
            agent,
            chapter,
            chunk,
            attempt,
            stream,
            ..
        } => Some(format!(
            "[{}] {}API {agent} → {provider}/{model}{}",
            stamp(*ts_ms),
            ctx_prefix(*chapter, *chunk, *attempt),
            if *stream { " · stream" } else { "" },
        )),
        DebugRecord::LlmFinished {
            ts_ms,
            provider,
            model,
            agent,
            chapter,
            chunk,
            attempt,
            ok,
            duration_ms,
            think_ms,
            prompt_tokens,
            completion_tokens,
            tokens_per_sec,
            cost_usd,
            error,
            ..
        } => {
            let head = format!(
                "[{}] {}API {agent} {} {provider}/{model}",
                stamp(*ts_ms),
                ctx_prefix(*chapter, *chunk, *attempt),
                if *ok { "✓" } else { "✕" },
            );
            if *ok {
                let think = think_ms
                    .map(|t| format!(" · think {}", fmt_dur(t)))
                    .unwrap_or_default();
                Some(format!(
                    "{head} · {prompt_tokens} in / {completion_tokens} out · {tokens_per_sec:.1} t/s · {}{think} · ${cost_usd:.6}",
                    fmt_dur(*duration_ms),
                ))
            } else {
                Some(format!(
                    "{head} · {} · {prompt_tokens} in / {completion_tokens} out · {}",
                    error.as_deref().unwrap_or("failed"),
                    fmt_dur(*duration_ms),
                ))
            }
        }
        DebugRecord::ToolStarted {
            ts_ms,
            name,
            context,
            args_preview,
            ..
        } => {
            let ctx = if context.is_empty() {
                String::new()
            } else {
                format!("{context} · ")
            };
            Some(format!(
                "[{}] TOOL {name} · {ctx}{args_preview}",
                stamp(*ts_ms)
            ))
        }
        DebugRecord::ToolFinished {
            ts_ms,
            name,
            context,
            ok,
            duration_ms,
            detail,
            ..
        } => {
            let ctx = if context.is_empty() {
                String::new()
            } else {
                format!("{context} · ")
            };
            Some(format!(
                "[{}] TOOL {name} {} · {ctx}{} · {detail}",
                stamp(*ts_ms),
                if *ok { "✓" } else { "✕" },
                fmt_dur(*duration_ms),
            ))
        }
        DebugRecord::Log { ts_ms, level, msg } => Some(format!(
            "[{}] {} {msg}",
            stamp(*ts_ms),
            level.to_uppercase()
        )),
        DebugRecord::TmSuggestions {
            ts_ms,
            agent,
            vol: _,
            chapter,
            chunk,
            attempt,
            candidates,
            best_permille,
        } => Some(format!(
            "[{}] TM-Vorschläge {agent} · {candidates} Kandidat(en) · best {best_permille}‰ · ch={} chunk={} attempt={}",
            stamp(*ts_ms),
            chapter.map_or_else(|| "-".to_string(), |v| v.to_string()),
            chunk.map_or_else(|| "-".to_string(), |v| v.to_string()),
            attempt.map_or_else(|| "-".to_string(), |v| v.to_string()),
        )),
        DebugRecord::TmHit {
            ts_ms,
            agent,
            chapter,
            chunk,
            attempt,
            ..
        } => Some(format!(
            "[{}] TM-Hit {agent}{}",
            stamp(*ts_ms),
            ctx_prefix(*chapter, *chunk, *attempt),
        )),
        DebugRecord::PhaseStarted {
            ts_ms,
            kind,
            chapter,
            chunk,
            ..
        } => Some(format!(
            "[{}] PHASE {kind} start{}",
            stamp(*ts_ms),
            ctx_prefix(*chapter, *chunk, None),
        )),
        DebugRecord::PhaseFinished {
            ts_ms,
            kind,
            chapter,
            chunk,
            ok,
            duration_ms,
            detail,
            ..
        } => {
            let head = format!(
                "[{}] PHASE {kind} {}{} · {}",
                stamp(*ts_ms),
                if *ok { "✓" } else { "✕" },
                ctx_prefix(*chapter, *chunk, None),
                fmt_dur(*duration_ms),
            );
            Some(if detail.is_empty() {
                head
            } else {
                format!("{head} · {detail}")
            })
        }
        DebugRecord::Guard {
            ts_ms,
            chapter,
            chunk,
            attempt,
            classes,
            ..
        } => {
            let blocking: u32 = classes.iter().map(|c| c.blocking).sum();
            let advisory: u32 = classes.iter().map(|c| c.advisory).sum();
            let summary = classes
                .iter()
                .map(|c| format!("{} {}b/{}a", c.class, c.blocking, c.advisory))
                .collect::<Vec<_>>()
                .join(" ");
            Some(format!(
                "[{}] Guard{} · {blocking} blocking · {advisory} advisory{}",
                stamp(*ts_ms),
                ctx_prefix(*chapter, *chunk, *attempt),
                if summary.is_empty() {
                    String::new()
                } else {
                    format!(" · {summary}")
                },
            ))
        }
        DebugRecord::PresyncCoverage {
            ts_ms,
            vol,
            chapter,
            covered,
            outcome,
        } => Some(format!(
            "[{}] Presync-Coverage · ch{chapter} vol {} · {} ({outcome})",
            stamp(*ts_ms),
            vol.map_or_else(|| "-".to_string(), |v| v.to_string()),
            if *covered { "covered" } else { "uncovered" },
        )),
    }
}

fn session_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(SESSION_PREFIX) && n.ends_with(".log"))
        })
        .filter_map(|p| {
            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            Some((mtime, p))
        })
        .collect();
    out.sort();
    out.into_iter().map(|(_, p)| p).collect()
}

/// Delete oldest `session-*.log` files beyond `keep` (newest survive).
fn prune_sessions(dir: &Path, keep: usize) {
    let files = session_files(dir);
    if files.len() > keep {
        for old in files.iter().take(files.len() - keep) {
            let _ = std::fs::remove_file(old);
        }
    }
}

pub(crate) struct SessionLog {
    file: BufWriter<File>,
    started_ms: u64,
    api_calls: u64,
    tool_calls: u64,
    errors: u64,
    tokens: u64,
    cost: f64,
}

impl SessionLog {
    pub(crate) fn open(path: &Path, label: &str) -> Option<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = File::create(path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let started_ms = crate::debug::bus::now_ms();
        let mut s = Self {
            file: BufWriter::new(file),
            started_ms,
            api_calls: 0,
            tool_calls: 0,
            errors: 0,
            tokens: 0,
            cost: 0.0,
        };
        let _ = writeln!(
            s.file,
            "=== shoya session \"{label}\" · started {} · pid {} ===",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            std::process::id(),
        );
        if let Some(dir) = path.parent() {
            prune_sessions(dir, SESSION_KEEP);
        }
        Some(s)
    }

    fn account(&mut self, rec: &DebugRecord) {
        match rec {
            DebugRecord::LlmFinished {
                ok,
                total_tokens,
                cost_usd,
                ..
            } => {
                self.api_calls += 1;
                self.tokens += u64::from(*total_tokens);
                self.cost += *cost_usd;
                if !ok {
                    self.errors += 1;
                }
            }
            DebugRecord::ToolFinished { ok, .. } => {
                self.tool_calls += 1;
                if !ok {
                    self.errors += 1;
                }
            }
            DebugRecord::Log { level, .. } if level == "error" => self.errors += 1,
            _ => {}
        }
    }

    pub(crate) fn push_line(&mut self, feed_line: &str) {
        let Ok(rec) = serde_json::from_str::<DebugRecord>(feed_line) else {
            return;
        };
        self.account(&rec);
        if let Some(text) = render_session_line(&rec) {
            let _ = writeln!(self.file, "{text}");
        }
    }

    pub(crate) fn close(mut self) {
        let wall = fmt_dur(crate::debug::bus::now_ms().saturating_sub(self.started_ms));
        let _ = writeln!(
            self.file,
            "=== session end · {} · {} · {} api · {} tools · {} errors · {} tok · ${:.6} ===",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            wall,
            self.api_calls,
            self.tool_calls,
            self.errors,
            self.tokens,
            self.cost,
        );
        let _ = self.file.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{DebugRecord, now_ms};
    use std::time::SystemTime;

    fn started() -> DebugRecord {
        DebugRecord::LlmStarted {
            id: "llm-1".to_string(),
            ts_ms: 1_735_000_000_123,
            provider: "openrouter".to_string(),
            model: "m".to_string(),
            agent: "translator".to_string(),
            vol: Some(2),
            chapter: Some(21),
            chunk: Some(1),
            attempt: Some(0),
            stream: true,
        }
    }

    #[test]
    fn session_lines_carry_context_and_units() {
        let line = render_session_line(&started()).unwrap();
        assert!(line.contains("ch21 c2 a0"), "{line}");
        assert!(line.contains("API translator → openrouter/m"), "{line}");
        let fin = DebugRecord::LlmFinished {
            id: "llm-1".to_string(),
            ts_ms: 1_735_000_027_000,
            provider: "openrouter".to_string(),
            model: "m".to_string(),
            agent: "translator".to_string(),
            vol: Some(2),
            chapter: Some(21),
            chunk: Some(1),
            attempt: Some(0),
            ok: true,
            duration_ms: 27_900,
            ttft_ms: Some(4500),
            think_ms: Some(12_000),
            prompt_tokens: 2008,
            cached_tokens: 0,
            completion_tokens: 412,
            total_tokens: 2420,
            tokens_per_sec: 11.1,
            cost_usd: 0.000_123,
            error: None,
        };
        let line = render_session_line(&fin).unwrap();
        for want in ["✓", "2008 in / 412 out", "11.1 t/s", "27.9s", "$0.000123"] {
            assert!(line.contains("think 12.0s"), "{line}");
            assert!(line.contains(want), "{line}");
        }
        let tool = DebugRecord::ToolFinished {
            id: "tool-9".to_string(),
            ts_ms: 1_735_000_027_000,
            name: "upsert_term".to_string(),
            context: "ch 3".to_string(),
            ok: false,
            duration_ms: 4,
            detail: "rejected".to_string(),
        };
        let line = render_session_line(&tool).unwrap();
        for want in ["✕", "ch 3", "4ms", "rejected"] {
            assert!(line.contains(want), "{line}");
        }
        let phase = DebugRecord::PhaseFinished {
            id: "phase-1".to_string(),
            ts_ms: 1_735_000_027_000,
            kind: "chapter".to_string(),
            vol: Some(2),
            chapter: Some(21),
            chunk: None,
            ok: false,
            duration_ms: 65_000,
            detail: "looping 1/3: stall".to_string(),
        };
        let line = render_session_line(&phase).unwrap();
        for want in ["PHASE chapter ✕", "ch21", "1m05s", "looping 1/3"] {
            assert!(line.contains(want), "{line}");
        }
        let hit = DebugRecord::TmHit {
            ts_ms: 1_735_000_027_000,
            agent: "translator".to_string(),
            vol: Some(2),
            chapter: Some(21),
            chunk: Some(0),
            attempt: Some(1),
        };
        let line = render_session_line(&hit).unwrap();
        assert!(line.contains("TM-Hit translator"), "{line}");
    }

    #[test]
    fn prune_keeps_newest_sessions() {
        let dir = std::env::temp_dir().join(format!("shoya-sess-{}/x", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..7 {
            let p = dir.join(format!("session-2026010{i}-120000-pid1.log"));
            std::fs::write(&p, "x").unwrap();
            let t = SystemTime::now() - Duration::from_secs(100 - i as u64);
            File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "untouched").unwrap();
        prune_sessions(&dir, 3);
        let mut kept: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        kept.sort();
        assert_eq!(kept.len(), 4, "{kept:?}");
        assert!(kept.contains(&"notes.txt".to_string()));
        assert!(kept.iter().any(|n| n.contains("20260106")), "{kept:?}");
        assert!(!kept.iter().any(|n| n.contains("20260100")), "{kept:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
    #[test]
    fn session_file_collects_feed_lines_with_footer() {
        use crate::debug::bus::Recorder;
        use crate::llm::{ChatRequest, Message};

        let dir = std::env::temp_dir().join(format!("shoya-sessrun-{}/run", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = Recorder::with_paths(dir.join("bus.jsonl"), dir.join("snap.json"));
        rec.start_writer();
        rec.start_session(&dir, "test run".to_string());
        rec.record_log("info", "chapter 21 started");
        let req = ChatRequest::new("m", vec![Message::user("hi")]);
        let call = rec.start_llm(
            "openrouter",
            &req.model,
            &crate::debug::calls::CallMeta::default(),
            false,
        );
        call.finish(None, None);
        rec.end_session();

        let mut log = String::new();
        for _ in 0..250 {
            if let Ok(mut entries) = std::fs::read_dir(&dir)
                && let Some(p) = entries.find_map(|e| {
                    let p = e.ok()?.path();
                    p.file_name()?
                        .to_str()?
                        .starts_with(SESSION_PREFIX)
                        .then_some(p)
                })
                && let Ok(text) = std::fs::read_to_string(&p)
                && text.contains("session end")
            {
                log = text;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            log.contains("session end"),
            "session log with footer appears"
        );
        for want in [
            "shoya session \"test run\"",
            "chapter 21 started",
            "API unknown",
            "1 api",
            "0 errors",
        ] {
            assert!(log.contains(want), "{log}");
        }
    }
}
