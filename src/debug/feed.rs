//! Feed side of the debug monitor: file paths, incremental JSONL tail with
//! rotation/truncation recovery, and the record→row projection for the log pane.

use std::path::PathBuf;

use crate::debug::bus::DebugRecord;
/// Feed + snapshot paths the monitor reads (same files the bus writes).
pub struct MonitorPaths {
    pub feed: PathBuf,
    pub snapshot: PathBuf,
}

pub fn paths() -> MonitorPaths {
    let dir = crate::config::config_dir();
    MonitorPaths {
        feed: dir.join(crate::debug::bus::FEED_FILE),
        snapshot: dir.join(crate::debug::bus::SNAPSHOT_FILE),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowKind {
    LlmStart,
    LlmFinish,
    ToolStart,
    ToolFinish,
    Log,
}

#[derive(Debug, Clone)]
pub(crate) struct MonitorRow {
    pub(crate) ts_ms: u64,
    pub(crate) kind: RowKind,
    pub(crate) level: String,
    pub(crate) text: String,
    pub(crate) call_id: Option<String>,
    pub(crate) detail: Vec<(String, String)>,
}
pub(crate) fn call_ctx(chapter: Option<u32>, chunk: Option<usize>, attempt: Option<u32>) -> String {
    match (chapter, chunk, attempt) {
        (Some(ch), Some(ck), Some(a)) => format!("ch{ch} c{} a{a}", ck + 1),
        (Some(ch), Some(ck), None) => format!("ch{ch} c{}", ck + 1),
        (Some(ch), None, _) => format!("ch{ch}"),
        _ => "-".to_string(),
    }
}
/// Incremental JSONL tail: tracks the file offset, keeps a partial-line
/// remainder, and resets when the file shrinks (rotation/truncation).
pub(crate) struct FeedTail {
    path: PathBuf,
    offset: u64,
    remainder: String,
    pub(crate) parse_errors: u64,
    total_lines: u64,
}

impl FeedTail {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset: 0,
            remainder: String::new(),
            parse_errors: 0,
            total_lines: 0,
        }
    }

    pub(crate) fn poll(&mut self) -> Vec<MonitorRow> {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Vec::new();
        };
        if meta.len() < self.offset {
            self.offset = 0;
            self.remainder.clear();
        }
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        use std::io::{Read, Seek, SeekFrom};
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        self.offset = meta.len();
        let text = String::from_utf8_lossy(&buf);
        let mut chunk = std::mem::take(&mut self.remainder);
        chunk.push_str(&text);
        let mut rows = Vec::new();
        let mut lines = chunk.split('\n').collect::<Vec<_>>();
        self.remainder = lines.pop().unwrap_or_default().to_string();
        for line in lines {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            self.total_lines += 1;
            match serde_json::from_str::<DebugRecord>(line) {
                Ok(rec) => rows.push(row_from_record(rec)),
                Err(_) => self.parse_errors += 1,
            }
        }
        rows
    }
}
pub(crate) fn row_from_record(rec: DebugRecord) -> MonitorRow {
    match rec {
        DebugRecord::LlmStarted {
            id,
            ts_ms,
            provider,
            model,
            agent,
            chapter,
            chunk,
            attempt,
            stream,
        } => MonitorRow {
            ts_ms,
            kind: RowKind::LlmStart,
            level: "info".to_string(),
            text: format!(
                "API {agent} → {provider}/{model} {}",
                call_ctx(chapter, chunk, attempt)
            ),
            call_id: Some(id.clone()),
            detail: vec![
                ("call".to_string(), id),
                ("stream".to_string(), stream.to_string()),
            ],
        },
        DebugRecord::LlmFinished {
            id,
            ts_ms,
            provider,
            model,
            agent,
            chapter,
            chunk,
            attempt,
            ok,
            duration_ms,
            ttft_ms,
            prompt_tokens,
            cached_tokens,
            completion_tokens,
            total_tokens,
            tokens_per_sec,
            cost_usd,
            error,
        } => {
            let mut detail = vec![
                ("call".to_string(), id.clone()),
                ("agent".to_string(), agent.clone()),
                ("provider".to_string(), provider.clone()),
                ("model".to_string(), model.clone()),
                ("ctx".to_string(), call_ctx(chapter, chunk, attempt)),
                ("duration".to_string(), format!("{duration_ms} ms")),
                (
                    "ttft".to_string(),
                    ttft_ms
                        .map(|t| format!("{t} ms"))
                        .unwrap_or_else(|| "-".to_string()),
                ),
                ("prompt".to_string(), prompt_tokens.to_string()),
                ("cached".to_string(), cached_tokens.to_string()),
                ("completion".to_string(), completion_tokens.to_string()),
                ("total".to_string(), total_tokens.to_string()),
                (
                    "tokens".to_string(),
                    format!("{prompt_tokens} in / {completion_tokens} out / {total_tokens} total"),
                ),
                ("tok/s".to_string(), format!("{tokens_per_sec:.1}")),
                ("cost".to_string(), format!("${cost_usd:.6}")),
            ];
            if let Some(e) = &error {
                detail.push(("error".to_string(), e.clone()));
            }
            MonitorRow {
                ts_ms,
                kind: RowKind::LlmFinish,
                level: if ok {
                    "info".to_string()
                } else {
                    "error".to_string()
                },
                text: format!(
                    "API {agent} ✓ {provider}/{model} · {completion_tokens} tok · {tokens_per_sec:.1} t/s · {} ms",
                    duration_ms
                ),
                call_id: Some(id),
                detail,
            }
        }
        DebugRecord::ToolStarted {
            id,
            ts_ms,
            name,
            context,
            args_preview,
        } => MonitorRow {
            ts_ms,
            kind: RowKind::ToolStart,
            level: "info".to_string(),
            text: format!("TOOL {name} · {context} · {args_preview}"),
            call_id: Some(id.clone()),
            detail: {
                let mut d = vec![
                    ("call".to_string(), id),
                    ("tool".to_string(), name),
                    ("args".to_string(), args_preview),
                ];
                if !context.is_empty() {
                    d.push(("context".to_string(), context));
                }
                d
            },
        },
        DebugRecord::ToolFinished {
            id,
            ts_ms,
            name,
            context,
            ok,
            duration_ms,
            detail: result,
        } => MonitorRow {
            ts_ms,
            kind: RowKind::ToolFinish,
            level: if ok {
                "info".to_string()
            } else {
                "error".to_string()
            },
            text: format!(
                "TOOL {name} {} · {duration_ms} ms · {result}",
                if ok { "✓" } else { "✕" }
            ),
            call_id: Some(id.clone()),
            detail: {
                let mut d = vec![
                    ("call".to_string(), id),
                    ("tool".to_string(), name),
                    ("result".to_string(), result),
                ];
                if !context.is_empty() {
                    d.push(("context".to_string(), context));
                }
                d
            },
        },
        DebugRecord::Log { ts_ms, level, msg } => MonitorRow {
            ts_ms,
            kind: RowKind::Log,
            level: level.clone(),
            text: msg.clone(),
            call_id: None,
            detail: vec![("level".to_string(), level)],
        },
        DebugRecord::TmSuggestions {
            ts_ms,
            agent,
            chapter,
            chunk,
            attempt,
            candidates,
            best_permille,
        } => MonitorRow {
            ts_ms,
            kind: RowKind::Log,
            level: "info".to_string(),
            text: format!(
                "TM-Vorschläge {agent} · {candidates} Kandidat(en) · best {best_permille}‰ {}",
                call_ctx(chapter, chunk, attempt)
            ),
            call_id: None,
            detail: vec![
                ("agent".to_string(), agent),
                ("candidates".to_string(), candidates.to_string()),
                ("best_permille".to_string(), best_permille.to_string()),
            ],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::bus::{FEED_FILE, SNAPSHOT_FILE};

    fn test_paths(tag: &str) -> MonitorPaths {
        let dir = std::env::temp_dir().join(format!("honya-debugmon-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        MonitorPaths {
            feed: dir.join(FEED_FILE),
            snapshot: dir.join(SNAPSHOT_FILE),
        }
    }

    fn feed_line(rec: &DebugRecord) -> String {
        serde_json::to_string(rec).unwrap()
    }
    #[test]
    fn tail_reads_incrementally_and_resets_on_truncation() {
        let paths = test_paths("tail");
        let mut tail = FeedTail::new(paths.feed.clone());
        assert!(tail.poll().is_empty(), "missing file reads as empty");
        let started = DebugRecord::LlmStarted {
            id: "llm-1".to_string(),
            ts_ms: 1,
            provider: "openrouter".to_string(),
            model: "m".to_string(),
            agent: "translator".to_string(),
            chapter: Some(2),
            chunk: None,
            attempt: None,
            stream: true,
        };
        std::fs::write(&paths.feed, format!("{}\n", feed_line(&started))).unwrap();
        let rows = tail.poll();
        assert_eq!(rows.len(), 1);
        assert!(tail.poll().is_empty(), "second poll reads nothing new");
        std::fs::write(&paths.feed, "not json\n").unwrap();
        assert!(tail.poll().is_empty(), "malformed lines are skipped");
        assert_eq!(tail.parse_errors, 1);
        std::fs::write(&paths.feed, "").unwrap();
        assert!(tail.poll().is_empty(), "truncation resets without rows");
        std::fs::write(&paths.feed, format!("{}\n", feed_line(&started))).unwrap();
        assert_eq!(tail.poll().len(), 1, "reads again after truncation");
        let _ = std::fs::remove_dir_all(paths.feed.parent().unwrap());
    }
}
