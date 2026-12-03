//! Multi-volume/batch translation methods on `App` (moved verbatim
//! from `app/mod.rs`; behavior unchanged).

use crate::app::*;

impl crate::app::App {
    pub(crate) fn volume_plan_from_ids(&self, ids: &[(u32, u32)]) -> Vec<crate::agents::VolumePlan> {
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut by_vol: std::collections::BTreeMap<u32, Vec<u32>> =
            std::collections::BTreeMap::new();
        for (vol, ch) in ids {
            by_vol.entry(*vol).or_default().push(*ch);
        }
        by_vol
            .into_iter()
            .map(|(vol, mut chapters)| {
                chapters.sort_unstable();
                chapters.dedup();
                let label = active
                    .project
                    .volumes
                    .iter()
                    .find(|v| v.number == vol)
                    .and_then(|v| v.label.clone());
                crate::agents::VolumePlan {
                    vol,
                    label,
                    chapters,
                }
            })
            .collect()
    }

    pub(crate) fn begin_multi_volume_translation(
        &mut self,
        ids: Vec<(u32, u32)>,
        restart: bool,
        checkpoint: Option<crate::workspace::session::SessionCheckpoint>,
    ) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let plan = self.volume_plan_from_ids(&ids);
        if plan.is_empty() {
            self.toast = Some(Toast::warn("nothing selected"));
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
            let history_vol = ids.iter().map(|(v, _)| *v).min().unwrap_or(active.vol);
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

        if restart {
            for (vol, chapter) in &ids {
                let ws = Workspace::new(project_dir.clone(), *vol);
                self.archive_for_rerun(&ws, *chapter);
                if let Err(e) = crate::workspace::translation::reset_chapter(&ws, *chapter) {
                    self.toast = Some(Toast::error(format!(
                        "restart failed for Vol.{vol:02} ch {chapter}: {e}"
                    )));
                    return;
                }
            }
            self.reset_in_memory_translation_progress_ids(&ids);
        }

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

        let mut queue_seed = ids;
        queue_seed.sort_unstable();
        queue_seed.dedup();
        let ctl = crate::agents::pipeline::RunControl::new();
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
            "translating {total} chapter(s) across {vols} volume(s)"
        )));
    }

    pub(crate) fn chapters_with_translation_progress(&self, chapters: &[u32]) -> Vec<u32> {
        // Scope to the target volume: at request time there's no run yet, so this
        // resolves to the active (cursor-followed) volume, which is where the marked
        // chapters live. Without scoping, a same-numbered chapter in another volume
        // would mis-trigger the continue/restart prompt.
        let Some(vol) = self.event_vol() else {
            return Vec::new();
        };
        let Some(volume) = self
            .active
            .as_ref()
            .and_then(|a| a.project.volumes.iter().find(|v| v.number == vol))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for chapter in chapters {
            if let Some(ch) = volume.chapters.iter().find(|ch| ch.number == *chapter)
                && (ch.committed_chunks > 0
                    || matches!(ch.status, ChapterStatus::Failed | ChapterStatus::Paused))
            {
                out.push(*chapter);
            }
        }
        out
    }

    pub(crate) fn chapters_with_translation_progress_ids(&self, ids: &[(u32, u32)]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for (vol, chapter) in ids {
            if let Some(ch) = self.chapter_in_vol(*vol, *chapter)
                && (ch.committed_chunks > 0
                    || matches!(ch.status, ChapterStatus::Failed | ChapterStatus::Paused))
            {
                out.push((*vol, *chapter));
            }
        }
        out
    }

    pub(crate) fn reset_in_memory_translation_progress(&mut self, chapters: &[u32]) {
        if let Some(active) = self.active.as_mut() {
            for ch in active
                .project
                .volumes
                .iter_mut()
                .flat_map(|v| v.chapters.iter_mut())
            {
                if chapters.contains(&ch.number) {
                    ch.status = ChapterStatus::Pending;
                    ch.total_chunks = 0;
                    ch.committed_chunks = 0;
                    ch.skipped_chunks = 0;
                    ch.last_run = None;
                }
            }
        }
    }

    pub(crate) fn reset_in_memory_translation_progress_ids(&mut self, ids: &[(u32, u32)]) {
        if let Some(active) = self.active.as_mut() {
            for (vol, chapter) in ids {
                if let Some(ch) = active
                    .project
                    .volumes
                    .iter_mut()
                    .find(|v| v.number == *vol)
                    .and_then(|v| v.chapters.iter_mut().find(|c| c.number == *chapter))
                {
                    ch.status = ChapterStatus::Pending;
                    ch.total_chunks = 0;
                    ch.committed_chunks = 0;
                    ch.skipped_chunks = 0;
                    ch.last_run = None;
                }
            }
        }
    }
}
