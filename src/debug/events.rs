//! Curated projection of [`AppEvent`]s onto the debug feed.
//!
//! High-frequency stream/usage deltas are deliberately excluded — live call
//! progress arrives via the snapshot, completions via the finish records.

use crate::debug::bus::{DebugRecord, DebugScope, Recorder, now_ms, preview};
use crate::model::{AppEvent, LogLevel};

impl Recorder {
    /// Refine tool events arrive as already-paired AppEvents (with string
    /// ids), so they are recorded straight through without an active map.
    pub fn record_external_tool(&self, id: &str, name: &str, phase: &str, ok: bool, detail: &str) {
        let rec = match phase {
            "started" => DebugRecord::ToolStarted {
                id: format!("refine-{id}"),
                ts_ms: now_ms(),
                name: name.to_string(),
                context: "refine".to_string(),
                args_preview: preview(detail),
            },
            _ => DebugRecord::ToolFinished {
                id: format!("refine-{id}"),
                ts_ms: now_ms(),
                name: name.to_string(),
                context: "refine".to_string(),
                ok,
                duration_ms: 0,
                detail: preview(detail),
            },
        };
        self.emit(&rec);
    }

    pub fn record_log(&self, level: &str, msg: &str) {
        self.emit(&DebugRecord::Log {
            ts_ms: now_ms(),
            level: level.to_string(),
            msg: msg.to_string(),
        });
    }

    /// Record one chunk's TM fuzzy suggestion outcome, attributed via
    /// the call's [`DebugScope`]. Scores/counts only: source and payload
    /// text never enter the debug feed.
    pub fn record_tm_suggestions(
        &self,
        scope: Option<&DebugScope>,
        candidates: usize,
        best_permille: u32,
    ) {
        self.emit(&DebugRecord::TmSuggestions {
            ts_ms: now_ms(),
            agent: scope.map(|s| s.agent.clone()).unwrap_or_default(),
            chapter: scope.and_then(|s| s.chapter),
            chunk: scope.and_then(|s| s.chunk),
            attempt: scope.and_then(|s| s.attempt),
            candidates,
            best_permille,
        });
    }
    /// Curated projection of [`AppEvent`]s onto the feed. High-frequency
    /// stream/usage deltas are deliberately excluded — live call progress
    /// arrives via the snapshot, completions via the finish records.
    pub fn record_app_event(&self, ev: &AppEvent) {
        if !self.enabled() {
            return;
        }
        let line = match ev {
            AppEvent::Log { level, msg } => Some((Self::level_label(*level), msg.clone())),
            AppEvent::Error { context, msg } => Some(("error", format!("{context}: {msg}"))),
            AppEvent::ChapterStarted { chapter } => {
                self.set_run_active(true);
                Some(("info", format!("chapter {chapter} started")))
            }
            AppEvent::ChapterCompleted { chapter } => {
                Some(("info", format!("chapter {chapter} done")))
            }
            AppEvent::ChapterFailed { chapter, reason } => {
                Some(("error", format!("chapter {chapter} failed: {reason}")))
            }
            AppEvent::VolumeStarted { vol, label } => Some((
                "info",
                format!("volume {vol:02}{}", label.as_deref().unwrap_or_default()),
            )),
            AppEvent::PrepassStarted { vol } => {
                self.set_run_active(true);
                Some(("info", format!("vol {vol:02} pre-scan started")))
            }
            AppEvent::PresyncStarted { vol, chapter } => {
                self.set_presync_active(true);
                Some((
                    "info",
                    match chapter {
                        Some(ch) => format!("window scan started · vol {vol:02} ch {ch}"),
                        None => format!("window scan started · vol {vol:02}"),
                    },
                ))
            }
            AppEvent::PresyncFinished { vol, chapter } => {
                self.set_presync_active(false);
                Some((
                    "info",
                    match chapter {
                        Some(ch) => format!("window scan done · vol {vol:02} ch {ch}"),
                        None => format!("window scan done · vol {vol:02}"),
                    },
                ))
            }
            AppEvent::PrepassFinished {
                vol,
                characters,
                terms,
                examples,
            } => Some((
                "info",
                format!(
                    "vol {vol:02} pre-scan done · {characters} chars, {terms} terms, {examples} examples"
                ),
            )),
            AppEvent::PrepassFailed { vol, reason } => {
                Some(("error", format!("vol {vol:02} pre-scan failed: {reason}")))
            }
            AppEvent::TranslatorRequested {
                chapter,
                chunk,
                attempt,
            } => Some((
                "info",
                format!(
                    "API translator requested · ch {chapter} chunk {} (attempt {attempt})",
                    chunk + 1
                ),
            )),
            AppEvent::TranslatorReturned {
                chapter,
                chunk,
                attempt,
                tokens,
                ..
            } => Some((
                "info",
                format!(
                    "API translator returned · ch {chapter} chunk {} · {} tok (attempt {attempt})",
                    chunk + 1,
                    tokens.total
                ),
            )),
            AppEvent::ReviewerRequested {
                chapter,
                chunk,
                attempt,
            } => Some((
                "info",
                format!(
                    "API reviewer requested · ch {chapter} chunk {} (attempt {attempt})",
                    chunk + 1
                ),
            )),
            AppEvent::ReviewerReturned {
                chapter,
                chunk,
                attempt,
                verdict,
                ..
            } => Some((
                "info",
                format!(
                    "API reviewer {verdict:?} · ch {chapter} chunk {} (attempt {attempt})",
                    chunk + 1
                ),
            )),
            AppEvent::ChunkRetry {
                chapter,
                chunk,
                attempt,
                max,
                feedback,
            } => Some((
                "warn",
                format!(
                    "retry {attempt}/{max} · ch {chapter} chunk {}: {}",
                    chunk + 1,
                    preview(feedback)
                ),
            )),
            AppEvent::ChunkCommitted {
                chapter,
                chunk,
                bytes_written,
            } => Some((
                "info",
                format!(
                    "chunk {} committed · ch {chapter} · {bytes_written} B",
                    chunk + 1
                ),
            )),
            AppEvent::ChunkNeedsReview {
                chapter,
                chunk,
                attempts,
                reason,
                ..
            } => Some((
                "warn",
                format!(
                    "chunk {} needs review · ch {chapter} · {attempts} attempts: {}",
                    chunk + 1,
                    preview(reason)
                ),
            )),
            AppEvent::ToolInvoked {
                chapter,
                tool,
                summary,
            } => Some(("info", format!("TOOL {tool} · ch {chapter}: {summary}"))),
            AppEvent::CharacterUpserted {
                id,
                jp_name,
                translated_name,
            } => Some((
                "info",
                format!("character {id} · {jp_name} → {translated_name}"),
            )),
            AppEvent::GlossaryUpserted {
                jp_term,
                translated_term,
            } => Some(("info", format!("term {jp_term} → {translated_term}"))),
            AppEvent::VolumeRecapUpdated { chapter } => {
                Some(("info", format!("volume recap updated · ch {chapter}")))
            }
            AppEvent::ContinuityFlag {
                chapter,
                severity,
                kind,
                note,
            } => Some((
                severity.as_str(),
                format!("continuity [{kind}] · ch {chapter}: {note}"),
            )),
            AppEvent::PipelinePaused => Some(("warn", "pipeline paused".to_string())),
            AppEvent::PipelineResumed => Some(("info", "pipeline resumed".to_string())),
            AppEvent::PipelineFinished {
                chapters_done,
                chapters_failed,
                chapters_need_review,
                stopped,
                ..
            } => {
                self.set_run_active(false);
                self.set_presync_active(false);
                Some((
                    "info",
                    format!(
                        "run finished · {chapters_done} done, {chapters_failed} failed, {chapters_need_review} need review{}",
                        if *stopped { " (stopped)" } else { "" }
                    ),
                ))
            }
            AppEvent::RefineToolInvoked {
                id,
                tool,
                summary,
                args,
            } => {
                self.record_external_tool(
                    id,
                    tool,
                    "started",
                    true,
                    &format!("{summary} · {args}"),
                );
                None
            }
            AppEvent::RefineToolReturned { id, ok, detail, .. } => {
                // Name is re-attached by the monitor from the started record.
                self.record_external_tool(id, "", "finished", *ok, detail);
                None
            }
            AppEvent::RefineSubagentStarted {
                id,
                title,
                role,
                model,
                ..
            } => Some((
                "info",
                format!("sub-agent {role} started · {title} · {model} ({id})"),
            )),
            AppEvent::RefineSubagentFinished {
                id,
                status,
                summary,
            } => Some((
                "info",
                format!("sub-agent {id} {status:?}: {}", preview(summary)),
            )),
            AppEvent::RefineEditApplied { kind, summary } => {
                Some(("info", format!("refine edit [{kind}]: {summary}")))
            }
            AppEvent::RefineError { msg } => Some(("error", format!("refine: {msg}"))),
            AppEvent::RefineContextCompacted {
                dropped_messages,
                token_estimate,
                ..
            } => Some((
                "warn",
                format!(
                    "refine context compacted · dropped {dropped_messages} msgs (~{token_estimate} tok)"
                ),
            )),
            AppEvent::RefineUsage {
                prompt_tokens,
                completion_tokens,
            } => Some((
                "info",
                format!("refine turn usage · {prompt_tokens} in / {completion_tokens} out"),
            )),
            _ => None,
        };
        if let Some((level, msg)) = line {
            self.record_log(level, &msg);
        }
    }
    fn level_label(level: LogLevel) -> &'static str {
        match level {
            LogLevel::Trace => "trace",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_recorder(tag: &str) -> Recorder {
        let dir =
            std::env::temp_dir().join(format!("shoya-debugevents-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Recorder::with_paths(
            dir.join(crate::debug::bus::FEED_FILE),
            dir.join(crate::debug::bus::SNAPSHOT_FILE),
        )
    }

    #[test]
    fn curated_events_skip_high_frequency_deltas() {
        let recorder = test_recorder("events");
        recorder.record_app_event(&AppEvent::StreamDelta {
            chapter: 1,
            chunk: 0,
            role: crate::model::AgentRole::Translator,
            delta: "x".to_string(),
        });
        recorder.record_app_event(&AppEvent::Log {
            level: LogLevel::Info,
            msg: "hello".to_string(),
        });
        let lines = recorder.feed_lines();
        assert_eq!(
            lines.len(),
            1,
            "stream deltas stay out of the feed: {lines:?}"
        );
    }

    #[test]
    fn tm_suggestions_record_carries_scope_and_scores_only() {
        let recorder = test_recorder("tm-suggest");
        let scope = DebugScope::new("translator")
            .with_chapter(7)
            .with_chunk(2, 1);
        recorder.record_tm_suggestions(Some(&scope), 2, 987);
        let lines = recorder.feed_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("\"tm_suggestions\""), "{}", lines[0]);
        assert!(
            lines[0].contains("\"agent\":\"translator\""),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("\"chapter\":7"), "{}", lines[0]);
        assert!(lines[0].contains("\"candidates\":2"), "{}", lines[0]);
        assert!(lines[0].contains("\"best_permille\":987"), "{}", lines[0]);
    }

    #[test]
    fn presync_marks_snapshot_run_active_until_it_finishes() {
        let recorder = test_recorder("presync-active");
        assert!(!recorder.snapshot().run_active, "idle before any event");

        // Volume-first window scan: no chapter event exists yet, but
        // the snapshot must not read idle while scan calls are live.
        recorder.record_app_event(&AppEvent::PresyncStarted {
            vol: 1,
            chapter: None,
        });
        assert!(
            recorder.snapshot().run_active,
            "window scan in flight must read as an active run"
        );

        recorder.record_app_event(&AppEvent::PresyncFinished {
            vol: 1,
            chapter: None,
        });
        assert!(
            !recorder.snapshot().run_active,
            "a finished scan must not stick active"
        );
    }

    #[test]
    fn presync_finish_keeps_chapter_run_active_until_pipeline_finished() {
        let recorder = test_recorder("presync-chapter");
        recorder.record_app_event(&AppEvent::ChapterStarted { chapter: 17 });
        recorder.record_app_event(&AppEvent::PresyncStarted {
            vol: 1,
            chapter: Some(17),
        });
        recorder.record_app_event(&AppEvent::PresyncFinished {
            vol: 1,
            chapter: Some(17),
        });
        assert!(
            recorder.snapshot().run_active,
            "the chapter run outlives its presync"
        );

        // A scan flag left dangling by an aborted pass still clears at
        // the run boundary instead of sticking active forever.
        recorder.record_app_event(&AppEvent::PresyncStarted {
            vol: 1,
            chapter: Some(18),
        });
        recorder.record_app_event(&AppEvent::PipelineFinished {
            chapters_done: 0,
            chapters_failed: 0,
            chapters_need_review: 0,
            stopped: true,
            run: crate::model::UsageStats::default(),
        });
        assert!(
            !recorder.snapshot().run_active,
            "pipeline finish clears run + presync flags"
        );
    }

    #[test]
    fn prepass_started_marks_snapshot_run_active() {
        let recorder = test_recorder("prepass-active");
        recorder.record_app_event(&AppEvent::PrepassStarted { vol: 2 });
        assert!(
            recorder.snapshot().run_active,
            "the volume pre-scan is an active run phase, not idle"
        );
    }
}
