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
        let key = format!("refine-{id}");
        let rec = match phase {
            "started" => {
                self.note_external_tool_start(&key);
                DebugRecord::ToolStarted {
                    id: key,
                    ts_ms: now_ms(),
                    name: name.to_string(),
                    context: "refine".to_string(),
                    args_preview: preview(detail),
                }
            }
            _ => DebugRecord::ToolFinished {
                id: key.clone(),
                ts_ms: now_ms(),
                name: name.to_string(),
                context: "refine".to_string(),
                ok,
                duration_ms: self.take_external_tool_elapsed_ms(&key),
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
    // NOTE: no duplicate suppression here on purpose. Callers such as
    // `SourceLanguage::resolve_for_text` warn per resolution and tests pin
    // that visibility; a global consecutive-dedupe broke that contract
    // (and polluted across tests sharing the global recorder). The
    // measured per-chunk warning spam is a caller-side warn-once fix,
    // not a bus-side filter.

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
            vol: self.current_vol(),
            chapter: scope.and_then(|s| s.chapter),
            chunk: scope.and_then(|s| s.chunk),
            attempt: scope.and_then(|s| s.attempt),
            candidates,
            best_permille,
        });
    }

    /// Record one chunk served by an exact TM replay (no LLM call ran).
    /// Ids/counts only, same rule as [`Self::record_tm_suggestions`].
    pub fn record_tm_hit(&self, scope: Option<&DebugScope>) {
        self.emit(&DebugRecord::TmHit {
            ts_ms: now_ms(),
            agent: scope.map(|s| s.agent.clone()).unwrap_or_default(),
            vol: self.current_vol(),
            chapter: scope.and_then(|s| s.chapter),
            chunk: scope.and_then(|s| s.chunk),
            attempt: scope.and_then(|s| s.attempt),
        });
    }

    /// Record one deterministic guard assessment (blocking + advisory
    /// findings) as per-class counts. Raw finding strings are classified
    /// by their stable prefixes here and never emitted — they can quote
    /// source/translation spans. A clean pass emits an empty `classes`
    /// list, so coverage (every chunk assessed) stays countable.
    pub fn record_guard(
        &self,
        chapter: u32,
        chunk: usize,
        attempt: u32,
        blocking: &[String],
        advisory: &[String],
    ) {
        use std::collections::BTreeMap;
        let mut by_class: BTreeMap<&'static str, (u32, u32)> = BTreeMap::new();
        for finding in blocking {
            by_class.entry(guard_class(finding)).or_default().0 += 1;
        }
        for finding in advisory {
            by_class.entry(guard_class(finding)).or_default().1 += 1;
        }
        self.emit(&DebugRecord::Guard {
            ts_ms: now_ms(),
            vol: self.current_vol(),
            chapter: Some(chapter),
            chunk: Some(chunk),
            attempt: Some(attempt),
            classes: by_class
                .into_iter()
                .map(
                    |(class, (blocking, advisory))| crate::debug::bus::GuardClassView {
                        class: class.to_string(),
                        blocking,
                        advisory,
                    },
                )
                .collect(),
        });
    }

    /// Record one background-presync join outcome (see
    /// [`DebugRecord::PresyncCoverage`]).
    pub fn record_presync_coverage(
        &self,
        vol: Option<u32>,
        chapter: u32,
        covered: bool,
        outcome: &str,
    ) {
        self.emit(&DebugRecord::PresyncCoverage {
            ts_ms: now_ms(),
            vol,
            chapter,
            covered,
            outcome: outcome.to_string(),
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
                self.record_phase_start("chapter", self.current_vol(), Some(*chapter), None);
                Some(("info", format!("chapter {chapter} started")))
            }
            AppEvent::ChapterCompleted { chapter } => {
                self.record_phase_finish(
                    "chapter",
                    self.current_vol(),
                    Some(*chapter),
                    None,
                    true,
                    "",
                );
                Some(("info", format!("chapter {chapter} done")))
            }
            AppEvent::ChapterFailed { chapter, reason } => {
                self.record_phase_finish(
                    "chapter",
                    self.current_vol(),
                    Some(*chapter),
                    None,
                    false,
                    reason,
                );
                Some(("error", format!("chapter {chapter} failed: {reason}")))
            }
            AppEvent::ChapterLooping {
                chapter,
                reason,
                attempt,
                max,
            } => {
                // The watchdog tripped: close this attempt's chapter phase
                // (and forget its open chunk phases), then open the
                // re-translation attempt so durations never span the trip.
                // The pipeline sends its own warn Log right after this.
                self.record_phase_finish(
                    "chapter",
                    self.current_vol(),
                    Some(*chapter),
                    None,
                    false,
                    &format!("looping {attempt}/{max}: {reason}"),
                );
                self.clear_chunk_phases(*chapter);
                self.record_phase_start("chapter", self.current_vol(), Some(*chapter), None);
                None
            }
            AppEvent::ChapterChunked {
                chapter,
                total_chunks,
                est_tokens_total,
            } => Some((
                "info",
                format!(
                    "chapter {chapter} chunked · {total_chunks} chunks · ~{est_tokens_total} tok"
                ),
            )),
            AppEvent::ChapterStateChanged { chapter, state } => {
                let label = Self::state_label(state);
                // Terminal states close the chapter phase when the
                // authoritative ChapterCompleted/Failed event is not
                // (also) sent — bench-verified on the appended path.
                // Tracked-only: a duplicated completion must not emit a
                // synthetic 0-duration finish.
                let terminal_ok = match label.as_str() {
                    "done" | "needs_review" => Some(true),
                    "failed" => Some(false),
                    _ => None,
                };
                if let Some(ok) = terminal_ok {
                    self.record_phase_finish_if_tracked(
                        "chapter",
                        self.current_vol(),
                        Some(*chapter),
                        None,
                        ok,
                        &label,
                    );
                }
                Some(("info", format!("chapter {chapter} → {label}")))
            }
            AppEvent::ChapterUsage { chapter, delta } => {
                if delta.is_zero() {
                    None
                } else {
                    Some((
                        "info",
                        format!(
                            "chapter {chapter} usage · {} tok · ${:.6}",
                            delta.tokens.total, delta.cost_usd
                        ),
                    ))
                }
            }
            // Payload-free queue-mirror signal: the chunk Queued states
            // below carry the actual wait/queue information.
            AppEvent::QueueChanged => None,
            AppEvent::VolumeStarted { vol, label } => {
                self.set_current_vol(Some(*vol));
                Some((
                    "info",
                    format!("volume {vol:02}{}", label.as_deref().unwrap_or_default()),
                ))
            }
            AppEvent::PrepassStarted { vol } => {
                self.set_run_active(true);
                self.set_current_vol(Some(*vol));
                self.record_phase_start("prepass", Some(*vol), None, None);
                Some(("info", format!("vol {vol:02} pre-scan started")))
            }
            AppEvent::PresyncStarted { vol, chapter } => {
                self.set_presync_active(true);
                self.set_current_vol(Some(*vol));
                self.record_phase_start("presync", Some(*vol), *chapter, None);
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
                self.record_phase_finish("presync", Some(*vol), *chapter, None, true, "");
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
            } => {
                self.record_phase_finish(
                    "prepass",
                    Some(*vol),
                    None,
                    None,
                    true,
                    &format!("{characters} chars, {terms} terms, {examples} examples"),
                );
                Some((
                    "info",
                    format!(
                        "vol {vol:02} pre-scan done · {characters} chars, {terms} terms, {examples} examples"
                    ),
                ))
            }
            AppEvent::PrepassFailed { vol, reason } => {
                self.record_phase_finish("prepass", Some(*vol), None, None, false, reason);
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
            } => {
                self.record_phase_start("review", self.current_vol(), Some(*chapter), Some(*chunk));
                Some((
                    "info",
                    format!(
                        "API reviewer requested · ch {chapter} chunk {} (attempt {attempt})",
                        chunk + 1,
                    ),
                ))
            }
            AppEvent::ReviewerReturned {
                chapter,
                chunk,
                attempt,
                verdict,
                ..
            } => {
                self.record_phase_finish(
                    "review",
                    self.current_vol(),
                    Some(*chapter),
                    Some(*chunk),
                    matches!(verdict, crate::model::ReviewVerdict::Approve),
                    match verdict {
                        crate::model::ReviewVerdict::Approve => "approve",
                        crate::model::ReviewVerdict::Reject => "reject",
                    },
                );
                Some((
                    "info",
                    format!(
                        "API reviewer {verdict:?} · ch {chapter} chunk {} (attempt {attempt})",
                        chunk + 1
                    ),
                ))
            }
            AppEvent::ChunkStarted { chapter, chunk, .. } => {
                self.record_phase_start("chunk", self.current_vol(), Some(*chapter), Some(*chunk));
                None
            }
            AppEvent::ChunkStateChanged {
                chapter,
                chunk,
                state,
            } => match Self::state_label(state).as_str() {
                // Queued opens the chunk phase (pool path never sends
                // ChunkStarted); Translating closes the queue wait and
                // Rejected marks a guard/reviewer bounce. Approved /
                // Committed / NeedsReview ride the commit events below.
                "queued" => {
                    self.record_phase_start(
                        "chunk",
                        self.current_vol(),
                        Some(*chapter),
                        Some(*chunk),
                    );
                    None
                }
                "translating" => {
                    // Pool path sends Translating without Queued/
                    // ChunkStarted (bench-verified): open the phase here
                    // too — record_phase_start dedupes when Queued won.
                    self.record_phase_start(
                        "chunk",
                        self.current_vol(),
                        Some(*chapter),
                        Some(*chunk),
                    );
                    Some((
                        "info",
                        format!("chunk {} translating · ch {chapter}", chunk + 1),
                    ))
                }
                "rejected" => Some((
                    "warn",
                    format!("chunk {} rejected · ch {chapter}", chunk + 1),
                )),
                _ => None,
            },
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
            } => {
                self.record_phase_finish(
                    "chunk",
                    self.current_vol(),
                    Some(*chapter),
                    Some(*chunk),
                    true,
                    &format!("{bytes_written} B"),
                );
                Some((
                    "info",
                    format!(
                        "chunk {} committed · ch {chapter} · {bytes_written} B",
                        chunk + 1
                    ),
                ))
            }
            AppEvent::ChunkNeedsReview {
                chapter,
                chunk,
                attempts,
                reason,
                salvaged,
            } => {
                self.record_phase_finish(
                    "chunk",
                    self.current_vol(),
                    Some(*chapter),
                    Some(*chunk),
                    false,
                    reason,
                );
                Some((
                    "warn",
                    format!(
                        "chunk {} needs review · ch {chapter} · {attempts} attempts{}: {}",
                        chunk + 1,
                        if *salvaged { " (salvaged)" } else { " (empty)" },
                        preview(reason)
                    ),
                ))
            }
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
                self.clear_phases();
                self.set_current_vol(None);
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
            AppEvent::ImportFinished { project_id, vol } => Some((
                "info",
                format!("import finished · {project_id} · vol {vol:02}"),
            )),
            AppEvent::ExportFinished {
                paths, warnings, ..
            } => Some((
                "info",
                format!(
                    "export finished · {} file(s) · {} warning(s)",
                    paths.len(),
                    warnings.len()
                ),
            )),
            AppEvent::SynopsisFailed { msg } => {
                Some(("error", format!("synopsis failed: {}", preview(msg))))
            }
            AppEvent::SynopsisTranslated { .. } => None,
            AppEvent::ModelsRefreshFailed { provider, reason } => Some((
                "warn",
                format!("models refresh failed · {provider:?}: {}", preview(reason)),
            )),
            AppEvent::UpdateInstalled { version } => {
                Some(("info", format!("update installed · {version}")))
            }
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

    /// Snake-case wire label of a lifecycle enum (`ChunkState` /
    /// `ChapterStatus` both serialize snake_case already).
    fn state_label<T: serde::Serialize>(state: &T) -> String {
        serde_json::to_value(state)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

/// Classify one guard finding string into its rule class by the stable
/// prefix the producing check emits. Order is specific-before-general;
/// anything unrecognized lands in `other` (still countable, never raw —
/// the finding text itself never enters the feed).
fn guard_class(finding: &str) -> &'static str {
    if finding.starts_with("missing glossary stem(s)") {
        "missing_stem"
    } else if finding.starts_with("hard-locked glossary term") {
        "hard_locked_term"
    } else if finding.starts_with("context-dependent glossary term") {
        "context_dependent_term"
    } else if finding.starts_with("forbidden glossary rendering") {
        "forbidden_term"
    } else if finding.starts_with("character/name canonical surface") {
        "character_name"
    } else if finding.starts_with("paragraph count ") {
        "paragraph_shape"
    } else if finding.starts_with("remove leftover") {
        "leftover_marker"
    } else if finding.starts_with("mixed formal/informal address") {
        "address_mix"
    } else if finding.starts_with("length ratio ") {
        "length_ratio"
    } else if finding.starts_with("dialogue register (") {
        "dialogue_register"
    } else if finding.starts_with("remove reading/original gloss") {
        "semantic_gloss"
    } else if finding.contains("appears to restate prior continuity context") {
        "semantic_echo"
    } else if finding.contains("register") {
        "register_rules"
    } else if finding.contains("bold") {
        "marker_parity"
    } else {
        "other"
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

    #[test]
    fn chapter_lifecycle_emits_phase_pair_and_looping_resets_it() {
        let recorder = test_recorder("chapter-phase");
        recorder.record_app_event(&AppEvent::VolumeStarted {
            vol: 2,
            label: None,
        });
        recorder.record_app_event(&AppEvent::ChapterStarted { chapter: 9 });
        recorder.record_app_event(&AppEvent::ChapterChunked {
            chapter: 9,
            total_chunks: 3,
            est_tokens_total: 1200,
        });
        recorder.record_app_event(&AppEvent::ChunkStarted {
            chapter: 9,
            chunk: 0,
            total: 3,
            est_tokens: 400,
        });
        recorder.record_app_event(&AppEvent::ChunkCommitted {
            chapter: 9,
            chunk: 0,
            bytes_written: 321,
        });
        recorder.record_app_event(&AppEvent::ChapterLooping {
            chapter: 9,
            reason: "stall: no feed".to_string(),
            attempt: 1,
            max: 3,
        });
        recorder.record_app_event(&AppEvent::ChapterCompleted { chapter: 9 });
        let types: Vec<String> = recorder
            .feed_lines()
            .iter()
            .filter_map(|l| {
                serde_json::from_str::<serde_json::Value>(l)
                    .ok()
                    .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
            })
            .collect();
        assert_eq!(
            types,
            vec![
                "log",
                "phase_started",
                "log",
                "log",
                "phase_started",
                "phase_finished",
                "log",
                "phase_finished",
                "phase_started",
                "phase_finished",
                "log",
            ],
            "volume log, chapter phase, chunked log, chunk phase pair, \
             looping finish+restart, final finish: {types:?}"
        );
        let looping = &recorder.feed_lines()[7];
        assert!(looping.contains("\"ok\":false"), "{looping}");
        assert!(looping.contains("looping 1/3"), "{looping}");
        assert!(looping.contains("\"vol\":2"), "{looping}");
    }

    #[test]
    fn chunk_translating_state_opens_phase_without_queued() {
        let recorder = test_recorder("chunk-translating");
        recorder.record_app_event(&AppEvent::ChapterStarted { chapter: 3 });
        recorder.record_app_event(&AppEvent::ChunkStateChanged {
            chapter: 3,
            chunk: 0,
            state: crate::model::ChunkState::Translating,
        });
        recorder.record_app_event(&AppEvent::ChunkCommitted {
            chapter: 3,
            chunk: 0,
            bytes_written: 42,
        });
        let lines = recorder.feed_lines();
        let starts: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("\"phase_started\"") && l.contains("\"kind\":\"chunk\""))
            .collect();
        assert_eq!(starts.len(), 1, "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("\"phase_finished\"") && l.contains("\"chunk\"")),
            "{lines:?}"
        );
    }

    #[test]
    fn chapter_terminal_state_closes_tracked_phase_once() {
        let recorder = test_recorder("chapter-terminal-state");
        recorder.record_app_event(&AppEvent::ChapterStarted { chapter: 3 });
        recorder.record_app_event(&AppEvent::ChapterStateChanged {
            chapter: 3,
            state: crate::model::ChapterStatus::Done,
        });
        // Duplicated authoritative completion after the state-close must
        // not emit a synthetic 0-duration chapter finish on top.
        recorder.record_app_event(&AppEvent::ChapterCompleted { chapter: 3 });
        let lines = recorder.feed_lines();
        let chapter_finishes: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("\"phase_finished\"") && l.contains("\"kind\":\"chapter\""))
            .collect();
        assert_eq!(chapter_finishes.len(), 1, "{lines:?}");
        assert!(
            chapter_finishes[0].contains("\"detail\":\"done\""),
            "{}",
            chapter_finishes[0]
        );
    }

    #[test]
    fn tm_hit_record_carries_scope() {
        let recorder = test_recorder("tm-hit");
        let scope = DebugScope::new("translator")
            .with_chapter(4)
            .with_chunk(1, 1);
        recorder.record_tm_hit(Some(&scope));
        recorder.record_log("warn", "warning stays visible per call");
        recorder.record_log("warn", "warning stays visible per call");
        let lines = recorder.feed_lines();
        assert_eq!(
            lines.len(),
            3,
            "log lines are never deduped (pinned warning visibility): {lines:?}"
        );
        assert!(lines[0].contains("\"tm_hit\""), "{}", lines[0]);
        assert!(lines[0].contains("\"chapter\":4"), "{}", lines[0]);
    }

    #[test]
    fn guard_record_classifies_counts_without_finding_text() {
        let recorder = test_recorder("guard");
        recorder.record_guard(
            7,
            2,
            1,
            &[
                "missing glossary stem(s) in translated_text (inflected forms are fine): SECRETTERM".to_string(),
                "missing glossary stem(s) in translated_text (inflected forms are fine): OTHERSECRET".to_string(),
                "mixed formal/informal address (Sie vs du): pick one".to_string(),
            ],
            &["preferred glossary term drifted (register advisory)".to_string()],
        );
        let lines = recorder.feed_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert!(line.contains("\"guard\""), "{line}");
        assert!(line.contains("\"class\":\"missing_stem\""), "{line}");
        assert!(line.contains("\"blocking\":2"), "{line}");
        assert!(line.contains("\"class\":\"address_mix\""), "{line}");
        assert!(line.contains("\"class\":\"register_rules\""), "{line}");
        assert!(line.contains("\"advisory\":1"), "{line}");
        assert!(
            !line.contains("SECRETTERM") && !line.contains("OTHERSECRET"),
            "finding text must never enter the feed: {line}"
        );
        // A clean pass still records (empty classes) so coverage counts.
        recorder.record_guard(7, 3, 1, &[], &[]);
        let clean = recorder.feed_lines()[1].clone();
        assert!(clean.contains("\"classes\":[]"), "{clean}");
    }
}
