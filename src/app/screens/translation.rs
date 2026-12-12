//! Single-volume and whole-project translation startup methods on `App` (moved verbatim
//! from `app/mod.rs`; behavior unchanged).

use crate::app::*;

impl crate::app::App {
    /// Toast for a run blocked by missing/unbuildable LLM clients, shared by
    /// the single/batch/project run starts so the three paths cannot drift.
    /// None means either no key (the common case) or a key that failed to
    /// build a client — surface the real error in the latter case rather than
    /// misleadingly telling the user to add a key they already have.
    pub(super) fn no_clients_toast(&self) -> Toast {
        if !crate::config::any_provider_key(&self.cfg) {
            Toast::warn("no API key — open Settings ( : → Settings ) to add one")
        } else {
            match crate::build_clients(&self.cfg) {
                Err(e) => Toast::error(format!("LLM client unavailable: {e}")),
                Ok(_) => Toast::warn("could not start translation"),
            }
        }
    }

    pub(crate) fn request_translation(&mut self, chapters: Vec<u32>) {
        if self.run_active {
            self.toast = Some(Toast::warn(
                "a run is in progress — press t to add chapters to the queue",
            ));
            return;
        }
        let Some(project_dir) = self.active.as_ref().map(|a| a.project.dir.clone()) else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        if self.foreign_run_blocks_start(&project_dir) {
            return;
        }
        if chapters.is_empty() {
            self.toast = Some(Toast::warn("nothing selected"));
            return;
        }

        let resumable = self.chapters_with_translation_progress(&chapters);
        if resumable.is_empty() {
            self.begin_translation(chapters, false);
            return;
        }

        let list = chapter_list_preview(&resumable);
        let body = format!(
            "{} chapter(s) already have translated chunks or a failed/paused state ({list}). Continue skips committed chunks and resumes at the next gap. Restart deletes translated output for the requested chapter(s) and starts over.",
            resumable.len()
        );
        self.overlay = Overlay::confirm_with_alternate(
            "Continue previous translation?",
            body,
            "continue",
            Action::ContinueTranslation {
                chapters: chapters.clone(),
            },
            'r',
            "restart",
            Action::RestartTranslation { chapters },
        );
    }

    pub(crate) fn request_translation_ids(&mut self, ids: Vec<(u32, u32)>) {
        if self.run_active {
            self.toast = Some(Toast::warn(
                "a run is in progress — press t to add chapters to the queue",
            ));
            return;
        }
        let Some(project_dir) = self.active.as_ref().map(|a| a.project.dir.clone()) else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        if self.foreign_run_blocks_start(&project_dir) {
            return;
        }
        if ids.is_empty() {
            self.toast = Some(Toast::warn("nothing selected"));
            return;
        }

        let vols: std::collections::HashSet<u32> = ids.iter().map(|(v, _)| *v).collect();
        if let Some(&vol) = vols.iter().next().filter(|_| vols.len() == 1) {
            let chapters: Vec<u32> = ids.into_iter().map(|(_, ch)| ch).collect();
            self.set_active_volume(vol);
            self.request_translation(chapters);
            return;
        }

        let resumable = self.chapters_with_translation_progress_ids(&ids);
        if resumable.is_empty() {
            self.begin_multi_volume_translation(ids, false, None);
            return;
        }

        let list = chapter_ids_list_preview(&resumable);
        let body = format!(
            "{} chapter(s) already have translated chunks or a failed/paused state ({list}). Continue skips committed chunks and resumes at the next gap. Restart deletes translated output for the requested chapter(s) and starts over.",
            resumable.len()
        );
        self.overlay = Overlay::confirm_with_alternate(
            "Continue previous translation?",
            body,
            "continue",
            Action::ContinueTranslationMulti {
                chapters: ids.clone(),
            },
            'r',
            "restart",
            Action::RestartTranslationMulti { chapters: ids },
        );
    }

    pub(crate) fn begin_translation(&mut self, chapters: Vec<u32>, restart: bool) {
        self.begin_translation_with_checkpoint(chapters, restart, None);
    }

    pub(crate) fn begin_translation_with_checkpoint(
        &mut self,
        chapters: Vec<u32>,
        restart: bool,
        checkpoint: Option<crate::workspace::session::SessionCheckpoint>,
    ) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some((
            vol,
            project_dir,
            project_id,
            project_title,
            models,
            target_language,
            source_language,
        )) = self.active.as_ref().map(|active| {
            (
                active.active_vol(),
                active.project.dir.clone(),
                active.project.id.clone(),
                active.project.title.clone(),
                active.models.clone(),
                active.project.target_language,
                active.project.source_language,
            )
        })
        else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        if checkpoint.is_none() && self.foreign_run_blocks_start(&project_dir) {
            return;
        }
        // Refuse when a live `--headless`/TUI run holds this project's
        // `.honya.lock`, and take the lock for this run (released on
        // `PipelineFinished`, or with the process on crash/quit).
        match crate::lockfile::RunLock::acquire(&project_dir, "tui") {
            Ok(guard) => self.run_lock = Some(guard),
            Err(e) => {
                self.toast = Some(Toast::warn(e));
                return;
            }
        }
        if chapters.is_empty() {
            self.toast = Some(Toast::warn("nothing selected"));
            return;
        }
        let Some(clients) = self.ensure_active_clients() else {
            self.toast = Some(self.no_clients_toast());
            return;
        };

        let ws = Workspace::new(project_dir.clone(), vol);
        if restart {
            for chapter in &chapters {
                // Snapshot the existing translation for rerun comparison before the
                // restart deletes it.
                self.archive_for_rerun(&ws, *chapter);
                if let Err(e) = crate::workspace::translation::reset_chapter(&ws, *chapter) {
                    self.toast = Some(Toast::error(format!(
                        "restart failed for ch {chapter}: {e}"
                    )));
                    return;
                }
            }
            self.reset_in_memory_translation_progress(&chapters);
        }

        // Record a recovery checkpoint *before* the run starts: from here until the
        // pipeline finishes, a crash/power-loss can be resumed on next launch.
        let mut checkpoint = checkpoint.unwrap_or_else(|| {
            crate::workspace::session::SessionCheckpoint::new(
                project_dir.clone(),
                project_id,
                project_title,
                vol,
                chapters.clone(),
            )
        });
        checkpoint.ensure_run_id();
        checkpoint.claim_owner();
        if let Err(e) = crate::workspace::session::save(&checkpoint) {
            self.push_log(
                LogLevel::Warn,
                format!("could not write recovery checkpoint: {e}"),
            );
        }
        let history_version = if checkpoint.honya_version.trim().is_empty() {
            crate::update::current_version().to_string()
        } else {
            checkpoint.honya_version.clone()
        };
        let history = RunHistoryEntry::started(
            checkpoint.run_id.clone(),
            checkpoint.started_at,
            checkpoint.chapters.clone(),
            history_version,
        );
        if let Err(e) = crate::workspace::volume::record_run_started(&ws, history) {
            self.push_log(LogLevel::Warn, format!("could not write run history: {e}"));
        }

        let ctl = crate::agents::pipeline::RunControl::new();
        let queue = crate::agents::pipeline::ChapterQueue::new(
            checkpoint.chapters.iter().map(|&c| (vol, c)).collect(),
        );
        let ctx = crate::agents::pipeline::PipelineCtx {
            clients,
            ws,
            models,
            cfg: self.cfg.clone(),
            target_language,
            source_language,
            tx: self.tx.clone(),
            ctl: ctl.clone(),
            queue: queue.clone(),
        };
        self.run_ctl = Some(ctl);
        self.run_queue = Some(queue);
        self.active_run = Some(checkpoint.clone());
        self.refresh_foreign_run();
        self.last_heartbeat_frame = self.frame;
        // Single-volume run: per-chapter events scope through active_run.vol.
        self.running_vol = None;
        self.refresh_queue_panel();
        let chapters_for_task = checkpoint.chapters.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::agents::run_pipeline(ctx, chapters_for_task).await {
                tx.send(AppEvent::Error {
                    context: "pipeline".to_string(),
                    msg: e.to_string(),
                });
            }
        });
        self.run_active = true;
        self.screen = Screen::Translate;
        self.toast = Some(Toast::info(format!(
            "{} {} chapter(s)",
            if restart { "restarting" } else { "translating" },
            chapters.len()
        )));
    }

    /// The auto project-translate queue: every volume's not-yet-done prose chapters
    /// (resume-aware), mirroring the per-chapter `translatable` rule the Project
    /// screen uses — Done / NeedsReview are skipped, Failed / Pending / interrupted
    /// are (re)queued. Volumes with nothing to do are dropped, so each `VolumePlan`
    /// has at least one chapter.
    pub(crate) fn project_translation_plan(&self) -> Vec<crate::agents::VolumePlan> {
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        active
            .project
            .volumes
            .iter()
            .filter_map(|v| {
                let ws = Workspace::new(active.project.dir.clone(), v.number);
                let chapters: Vec<u32> = v
                    .chapters
                    .iter()
                    .filter(|c| {
                        if !matches!(c.kind, crate::model::ChapterKind::Prose) {
                            return false;
                        }
                        // A non-empty translated file can still be missing chunks.
                        !c.status.is_terminal()
                            || c.status == ChapterStatus::Failed
                            || !chapter_complete_on_disk(&ws, c.number, &self.cfg)
                    })
                    .map(|c| c.number)
                    .collect();
                (!chapters.is_empty()).then(|| crate::agents::VolumePlan {
                    vol: v.number,
                    label: v.label.clone(),
                    chapters,
                })
            })
            .collect()
    }

    /// Whole-volume translate (Shift-T): queue the volume's not-yet-done prose
    /// chapters using the same disk-aware rule as the project plan, so a chapter
    /// whose translated file is partial (even one predating the chunks-total
    /// marker, which scans as Done) is re-queued and resumes at its first gap.
    pub(crate) fn request_volume_translation(&mut self, vol: u32) {
        if self.run_active {
            self.toast = Some(Toast::warn(
                "a run is in progress — press t to add chapters to the queue",
            ));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let ws = Workspace::new(active.project.dir.clone(), vol);
        let chapters: Vec<u32> = active
            .project
            .volumes
            .iter()
            .find(|v| v.number == vol)
            .map(|v| {
                v.chapters
                    .iter()
                    .filter(|c| {
                        project::translatable(c)
                            || (matches!(c.kind, crate::model::ChapterKind::Prose)
                                && !chapter_complete_on_disk(&ws, c.number, &self.cfg))
                    })
                    .map(|c| c.number)
                    .collect()
            })
            .unwrap_or_default();
        if chapters.is_empty() {
            self.toast = Some(Toast::info(format!(
                "Vol.{vol:02} already fully translated"
            )));
            return;
        }
        self.overlay = Overlay::confirm(
            "Translate whole volume?",
            format!("Queue {} chapter(s) in Vol.{:02}.", chapters.len(), vol),
            Action::StartTranslation { chapters },
        );
    }

    /// Entry point for the one-click whole-project translate: validate, then raise
    /// a confirm summarizing the queue before [`Self::begin_project_translation`].
    pub(crate) fn request_project_translation(&mut self) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(project_dir) = self.active.as_ref().map(|a| a.project.dir.clone()) else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        if self.foreign_run_blocks_start(&project_dir) {
            return;
        }
        let plan = self.project_translation_plan();
        if plan.is_empty() {
            self.toast = Some(Toast::info("project already fully translated"));
            return;
        }
        let vols = plan.len();
        let chapters: usize = plan.iter().map(|p| p.chapters.len()).sum();
        let body = format!(
            "Queue {chapters} not-yet-done chapter(s) across {vols} volume(s) and translate them one after another. Finished chapters are skipped (no tokens re-spent). If a chapter gets stuck in a loop it is re-translated whole, up to {} time(s); a chapter still looping past that aborts the run.",
            self.cfg.max_chapter_retranslates
        );
        self.overlay = Overlay::confirm(
            "Auto-translate the whole project?",
            body,
            Action::BeginProjectTranslation,
        );
    }

    /// Begin (or resume) the whole-project auto-translate: spawn
    /// [`crate::agents::run_project_pipeline`] over every volume's queue, under one
    /// recovery checkpoint flagged `whole_project`. The plan is recomputed from the
    /// freshly-scanned project each time, so it is inherently resume-aware.
    pub(crate) fn begin_project_translation(
        &mut self,
        checkpoint: Option<crate::workspace::session::SessionCheckpoint>,
    ) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let plan = self.project_translation_plan();
        if plan.is_empty() {
            self.toast = Some(Toast::info("project already fully translated"));
            return;
        }
        let Some((
            project_dir,
            project_id,
            project_title,
            models,
            target_language,
            source_language,
            history_vol,
        )) = self.active.as_ref().map(|active| {
            // Key the run-history row to the project's LOWEST volume number,
            // which is stable across resumes (earlier volumes finishing never
            // removes them). Keying to the first *plan* volume would strand a
            // "Running" row when a resume's recomputed plan starts on a later
            // volume.
            let history_vol = active
                .project
                .volumes
                .iter()
                .map(|v| v.number)
                .min()
                .unwrap_or(active.vol);
            (
                active.project.dir.clone(),
                active.project.id.clone(),
                active.project.title.clone(),
                active.models.clone(),
                active.project.target_language,
                active.project.source_language,
                history_vol,
            )
        })
        else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        if checkpoint.is_none() && self.foreign_run_blocks_start(&project_dir) {
            return;
        }
        // Same `.honya.lock` guard as single-chapter runs: one live run per
        // project across TUI windows and `--headless`.
        match crate::lockfile::RunLock::acquire(&project_dir, "tui") {
            Ok(guard) => self.run_lock = Some(guard),
            Err(e) => {
                self.toast = Some(Toast::warn(e));
                return;
            }
        }
        let Some(clients) = self.ensure_active_clients() else {
            self.toast = Some(if !crate::config::any_provider_key(&self.cfg) {
                Toast::warn("no API key — open Settings ( : → Settings ) to add one")
            } else {
                match crate::build_clients(&self.cfg) {
                    Err(e) => Toast::error(format!("LLM client unavailable: {e}")),
                    Ok(_) => Toast::warn("could not start translation"),
                }
            });
            return;
        };

        // Store project-run history on a stable volume even when the live volume moves.
        let ws = Workspace::new(project_dir.clone(), history_vol);
        let all_chapters: Vec<u32> = plan.iter().flat_map(|p| p.chapters.clone()).collect();

        let mut checkpoint = checkpoint.unwrap_or_else(|| {
            crate::workspace::session::SessionCheckpoint::new(
                project_dir.clone(),
                project_id,
                project_title,
                history_vol,
                all_chapters.clone(),
            )
        });
        checkpoint.whole_project = true;
        checkpoint.vol = history_vol;
        checkpoint.chapters = all_chapters;
        checkpoint.ensure_run_id();
        checkpoint.claim_owner();
        if let Err(e) = crate::workspace::session::save(&checkpoint) {
            self.push_log(
                LogLevel::Warn,
                format!("could not write recovery checkpoint: {e}"),
            );
        }
        let history_version = if checkpoint.honya_version.trim().is_empty() {
            crate::update::current_version().to_string()
        } else {
            checkpoint.honya_version.clone()
        };
        let history = RunHistoryEntry::started(
            checkpoint.run_id.clone(),
            checkpoint.started_at,
            checkpoint.chapters.clone(),
            history_version,
        );
        if let Err(e) = crate::workspace::volume::record_run_started(&ws, history) {
            self.push_log(LogLevel::Warn, format!("could not write run history: {e}"));
        }

        let ctl = crate::agents::pipeline::RunControl::new();
        let queue_seed: Vec<(u32, u32)> = plan
            .iter()
            .flat_map(|p| p.chapters.iter().map(|&c| (p.vol, c)))
            .collect();
        let queue = crate::agents::pipeline::ChapterQueue::new(queue_seed);
        let ctx = crate::agents::pipeline::PipelineCtx {
            clients,
            ws,
            models,
            cfg: self.cfg.clone(),
            target_language,
            source_language,
            tx: self.tx.clone(),
            ctl: ctl.clone(),
            queue: queue.clone(),
        };
        self.run_ctl = Some(ctl);
        self.run_queue = Some(queue);
        self.active_run = Some(checkpoint);
        self.refresh_foreign_run();
        self.last_heartbeat_frame = self.frame;
        self.running_vol = None;
        self.refresh_queue_panel();
        let vols = plan.len();
        let total: usize = plan.iter().map(|p| p.chapters.len()).sum();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::agents::run_project_pipeline(ctx, plan).await {
                tx.send(AppEvent::Error {
                    context: "pipeline".to_string(),
                    msg: e.to_string(),
                });
            }
        });
        self.run_active = true;
        self.screen = Screen::Translate;
        self.toast = Some(Toast::info(format!(
            "auto-translating {total} chapter(s) across {vols} volume(s)"
        )));
    }
}
