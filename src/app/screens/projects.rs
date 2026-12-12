//! Project/volume management methods on `App` (moved verbatim
//! from `app/mod.rs`; behavior unchanged).

use crate::app::*;

impl crate::app::App {
    pub(crate) fn open_project(&mut self, id: String) {
        // Re-scan from disk first: `self.projects` is otherwise only populated at launch,
        // so without this, re-open would clone a stale snapshot and revert done chapters.
        self.refresh_projects();
        let Some(project) = self.projects.iter().find(|p| p.id == id).cloned() else {
            self.toast = Some(Toast::error(format!("project {id} not found")));
            return;
        };
        if self.foreign_run_blocks_project(&project.dir) {
            return;
        }
        let vol = project.volumes.first().map(|v| v.number).unwrap_or(1);
        self.activate_project(project, vol);
    }

    /// Switch active volume without resetting screens.
    pub(crate) fn set_active_volume(&mut self, vol: u32) {
        // Refine is cross-volume, so cursor-following must not wipe the chat.
        if let Some(active) = self.active.as_mut()
            && active.vol != vol
            && active.project.volumes.iter().any(|v| v.number == vol)
        {
            active.vol = vol;
            active.workspace = Workspace::new(active.project.dir.clone(), vol);
        }
    }

    /// Move the Project cursor onto `vol` and make it the active volume.
    pub(crate) fn focus_active_volume(&mut self, vol: u32) {
        if let Some(active) = self.active.as_ref() {
            self.project.focus_volume(active, vol);
        }
        self.set_active_volume(vol);
    }

    /// Open the import wizard for adding the open project's next volume.
    pub(crate) fn open_add_volume(&mut self) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let title = active.project.title.clone();
        let target_language = active.project.target_language;
        let next = active
            .project
            .volumes
            .iter()
            .map(|v| v.number)
            .max()
            .unwrap_or(0)
            + 1;
        let files = crate::workspace::scan::find_importable_files(&working_root());
        self.overlay = Overlay::import_into(files, &self.projects, title, next, target_language);
    }

    /// Open the import wizard in append mode: chapters land after `vol`'s last one.
    pub(crate) fn open_add_chapters(&mut self, vol: u32) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let title = active.project.title.clone();
        let target_language = active.project.target_language;
        let files = crate::workspace::scan::find_importable_files(&working_root());
        self.overlay = Overlay::import_append(files, &self.projects, title, vol, target_language);
    }

    pub(crate) fn refresh_volume_images(&mut self, vol: u32) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let ws = Workspace::new(active.project.dir.clone(), vol);
        let Some(source) = import_flow::volume_source_file(&ws) else {
            self.open_image_source_picker(vol);
            return;
        };
        self.start_volume_image_refresh(vol, source);
    }

    pub(crate) fn open_image_source_picker(&mut self, vol: u32) {
        let files = import_flow::epub_source_files();
        self.overlay = Overlay::image_source(files, vol);
        self.toast = Some(Toast::info(format!("choose source EPUB for Vol.{vol:02}")));
    }

    pub(crate) fn start_volume_image_refresh(&mut self, vol: u32, source: PathBuf) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let project_id = active.project.id.clone();
        let project_dir = active.project.dir.clone();
        if !source.exists() {
            self.open_image_source_picker(vol);
            self.toast = Some(Toast::warn(format!(
                "source EPUB not found; choose it again: {}",
                source.display()
            )));
            return;
        }
        if !crate::document_import::is_epub_path(&source) {
            self.toast = Some(Toast::warn(
                "image refresh currently supports EPUB sources only",
            ));
            return;
        }

        let tx = self.tx.clone();
        let system_one = crate::llm::client::system_one_from_config(&self.cfg);
        self.overlay = Overlay::None;
        self.run_active = true;
        self.toast = Some(Toast::info(format!("updating Vol.{vol:02} images …")));
        tokio::spawn(async move {
            match import_flow::run_volume_image_refresh(
                source,
                project_dir,
                vol,
                &tx,
                system_one.as_ref(),
            )
            .await
            {
                Ok(report) => tx.send(AppEvent::VolumeImagesUpdated {
                    project_id,
                    vol,
                    images: report.images,
                    raw_files: report.raw_files,
                    translated_files: report.translated_files,
                }),
                Err(e) => tx.send(AppEvent::Error {
                    context: "image refresh".to_string(),
                    msg: e.to_string(),
                }),
            }
        });
    }

    /// Remove chapters' raw/translated/reruns files from the active project's `vol`,
    /// then re-scan so the tree reflects the deletion. Scan tolerates the resulting
    /// gaps in chapter numbering, so no renumbering is needed.
    pub(crate) fn delete_chapters(&mut self, vol: u32, chapters: &[u32]) {
        if self.run_active {
            self.toast = Some(Toast::warn(
                "can't delete chapters while a run is in progress",
            ));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let ws = Workspace::new(active.project.dir.clone(), vol);
        let mut removed = 0;
        for &ch in chapters {
            match crate::workspace::translation::delete_chapter(&ws, ch) {
                Ok(()) => removed += 1,
                Err(e) => self.push_log(LogLevel::Error, format!("delete ch {ch:03}: {e}")),
            }
        }
        self.rescan_active();
        self.resync_run_checkpoint();
        self.toast = Some(Toast::info(format!(
            "deleted {removed} chapter(s) from Vol.{vol:02}"
        )));
    }

    /// Re-attach a loose shelf EPUB as `Vol_NN/original.epub` for legacy
    /// volumes. Sync and local; `translated/` is never written.
    pub(crate) fn relink_volume(&mut self, vol: u32) {
        if self.run_active {
            self.toast = Some(Toast::warn("a run is already in progress"));
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let ws = Workspace::new(active.project.dir.clone(), vol);
        match crate::epub::relink::relink_volume(&ws, &working_root()) {
            Ok(crate::epub::relink::RelinkOutcome::AlreadyLinked) => {
                self.toast = Some(Toast::info(format!(
                    "Vol.{vol:02} already has original.epub"
                )));
            }
            Ok(crate::epub::relink::RelinkOutcome::Relinked { source, chapters }) => {
                let name = source
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| source.to_string_lossy().into_owned());
                self.push_log(
                    LogLevel::Info,
                    format!("relinked Vol.{vol:02} to {name} ({chapters} chapters)"),
                );
                self.rescan_active();
                self.toast = Some(Toast::info(format!(
                    "Vol.{vol:02} relinked to {name} ({chapters} chapters)"
                )));
            }
            Ok(crate::epub::relink::RelinkOutcome::NoMatch) => {
                self.push_log(
                    LogLevel::Warn,
                    format!("relink Vol.{vol:02}: no shelf EPUB matches the chapters"),
                );
                self.toast = Some(Toast::warn("no shelf EPUB matches these chapters"));
            }
            Ok(crate::epub::relink::RelinkOutcome::Ambiguous { candidates }) => {
                self.push_log(
                    LogLevel::Warn,
                    format!(
                        "relink Vol.{vol:02}: {} shelf EPUBs match, keeping one copy in the shelf",
                        candidates.len()
                    ),
                );
                self.toast = Some(Toast::warn(format!(
                    "{} shelf EPUBs match — keep only one",
                    candidates.len()
                )));
            }
            Err(e) => {
                self.push_log(LogLevel::Warn, format!("relink Vol.{vol:02} failed: {e}"));
                self.toast = Some(Toast::warn(format!("relink failed: {e}")));
            }
        }
    }

    /// Re-scan the open project from disk and swap it into `self.active`, keeping
    /// the active volume and clients. Used after on-disk chapter edits.
    pub(crate) fn rescan_active(&mut self) {
        let Some(dir) = self.active.as_ref().map(|a| a.project.dir.clone()) else {
            return;
        };
        if let Some(fresh) = crate::workspace::scan::scan_one_project(&dir)
            && let Some(a) = self.active.as_mut()
        {
            a.project = fresh;
        }
        self.refresh_projects();
    }

    /// Delete a project directory from disk. The shelf is a live scan, so this is
    /// the only removal path; `remove_project_dir` guards the recursive delete.
    pub(crate) fn delete_project(&mut self, id: String) {
        if self.run_active {
            self.toast = Some(Toast::warn(
                "can't delete a project while a run is in progress",
            ));
            return;
        }
        // Resolve from the rendered shelf; stale entries still hit the disk guard.
        let Some(project) = self.projects.iter().find(|p| p.id == id).cloned() else {
            self.toast = Some(Toast::error(format!("project {id} not found")));
            return;
        };
        match remove_project_dir(&project.dir) {
            Ok(()) => {
                // Close the workspace if it pointed at the deleted directory.
                if self.active.as_ref().is_some_and(|a| a.project.id == id) {
                    self.active = None;
                    self.screen = Screen::Shelf;
                }
                let root = working_root();
                self.refresh_projects();
                self.shelf.rescan(&root);
                self.shelf.select_first();
                self.push_log(LogLevel::Info, format!("deleted project {id}"));
                self.toast = Some(Toast::info(format!("deleted {}", project.title)));
            }
            Err(e) => {
                self.toast = Some(Toast::error(format!("delete failed: {e}")));
            }
        }
    }

    /// Open `project` on `vol`, reset per-project screens, and land on Project.
    /// Missing keys disable translation only; browsing still works.
    pub(crate) fn activate_project(&mut self, project: Project, vol: u32) -> bool {
        // The refine agent is bound to the previous project root + volume.
        self.teardown_refine();
        let models = project
            .models
            .clone()
            .unwrap_or_else(|| self.cfg.models.clone());
        let workspace = Workspace::new(project.dir.clone(), vol);
        let clients = crate::build_clients(&self.cfg).ok();
        // Only the no-key case gets the Settings hint toast.
        let no_key = !crate::config::any_provider_key(&self.cfg);
        let id = project.id.clone();
        self.active = Some(ActiveProject {
            project,
            workspace,
            clients,
            models,
            vol,
        });
        self.lexicon.reset();
        self.project = ProjectScreen::new();
        self.load_refine_sessions();
        self.screen = Screen::Project;
        // Clear stale "draft" status from projects finished in another session.
        self.persist_project_status();
        self.toast = Some(if no_key {
            Toast::info(format!(
                "opened {id} · add an API key in Settings to translate"
            ))
        } else {
            Toast::info(format!("opened {id}"))
        });
        true
    }

    /// Resolve the active project's LLM client, building and caching it from config
    /// if it was opened without a key (the user may have since added one in
    /// Settings). `None` means no key is configured anywhere.
    pub(crate) fn ensure_active_clients(&mut self) -> Option<crate::llm::ClientSet> {
        let active = self.active.as_mut()?;
        if active.clients.is_none() {
            active.clients = crate::build_clients(&self.cfg).ok();
        }
        // Treat a key-less set (no provider configured) as "no client", matching
        // the old single-client gate so callers still surface the no-key toast.
        active.clients.clone().filter(|c| !c.is_empty())
    }

    /// Resume the interrupted run from the recovery checkpoint: reopen its project
    /// (by absolute path, so a different launch directory still works) and continue
    /// translating its chapter queue. The pipeline's own chunk-level resume then
    /// skips everything already committed to disk.
    pub(crate) fn resume_session(&mut self) {
        let Some(mut cp) = self.pending_recovery.take() else {
            self.toast = Some(Toast::warn("no run to resume"));
            return;
        };
        cp.ensure_run_id();
        self.overlay = Overlay::None;
        // Match on the project directory (symlink-aware) — never on the slug
        // alone, or launching from elsewhere could resume into a *different*
        // same-named project. The scan fallback covers an out-of-shelf project.
        self.refresh_projects();
        let project = self
            .projects
            .iter()
            .find(|p| crate::workspace::session::same_project_dir(&p.dir, &cp.project_dir))
            .cloned()
            .or_else(|| crate::workspace::scan::scan_one_project(&cp.project_dir));
        let Some(project) = project else {
            crate::workspace::session::clear_for(&cp.project_dir);
            self.toast = Some(Toast::error(format!(
                "could not reopen {} to resume",
                cp.project_id
            )));
            return;
        };
        if !self.activate_project(project, cp.vol) {
            return; // activate_project already toasted the reason
        }
        // Continue (not restart): keep committed chunks, fill the gaps, and keep
        // writing to the same durable run-history row.
        if cp.whole_project {
            // Whole-project run: the queue is recomputed from the freshly-scanned
            // project across all volumes (the checkpoint only recorded the segment
            // in flight at crash time), so resume is inherently gap-filling.
            self.begin_project_translation(Some(cp));
        } else {
            self.begin_translation_with_checkpoint(cp.chapters.clone(), false, Some(cp));
        }
    }

    pub(crate) fn open_chapter(&mut self, chapter: u32) {
        if let Some(active) = self.active.as_ref() {
            let vol = active.active_vol();
            let max = active
                .project
                .volumes
                .iter()
                .find(|v| v.number == vol)
                .map(|v| v.chapters.iter().map(|c| c.number).max().unwrap_or(0))
                .unwrap_or(0);
            if chapter < 1 || chapter > max {
                self.toast = Some(Toast::info("no more chapters"));
                return;
            }
            let __src = active.project.source_language;
            self.reader.load(&active.workspace, chapter, __src);
            self.screen = Screen::Reader;
        } else {
            self.toast = Some(Toast::warn("no project open"));
        }
    }

    /// Step the Reader one chapter, crossing volume boundaries when needed.
    pub(crate) fn step_reader_chapter(&mut self, forward: bool) {
        let cur = self.reader.current_chapter();
        let Some(active) = self.active.as_ref() else {
            self.toast = Some(Toast::warn("no project open"));
            return;
        };
        let vol = active.active_vol();
        let vol_max = active
            .project
            .volumes
            .iter()
            .find(|v| v.number == vol)
            .map(|v| v.chapters.iter().map(|c| c.number).max().unwrap_or(0))
            .unwrap_or(0);

        let next = if forward {
            cur + 1
        } else {
            cur.saturating_sub(1)
        };
        if next >= 1 && next <= vol_max {
            self.open_chapter(next);
            return;
        }

        let mut vols: Vec<u32> = active.project.volumes.iter().map(|v| v.number).collect();
        vols.sort_unstable();
        let adj = vols.iter().position(|&n| n == vol).and_then(|i| {
            if forward {
                vols.get(i + 1).copied()
            } else {
                i.checked_sub(1).and_then(|j| vols.get(j).copied())
            }
        });
        let target = adj.and_then(|adj_vol| {
            let vol = active
                .project
                .volumes
                .iter()
                .find(|v| v.number == adj_vol)?;
            let nums = vol.chapters.iter().map(|c| c.number);
            let ch = if forward { nums.min() } else { nums.max() }?;
            Some((adj_vol, ch))
        });

        match target {
            Some((adj_vol, ch)) => {
                self.set_active_volume(adj_vol);
                self.open_chapter(ch);
                self.toast = Some(Toast::info(format!("Vol.{adj_vol:02} · chapter {ch}")));
            }
            None => self.toast = Some(Toast::info("no more chapters")),
        }
    }

    /// A chapter's display title from the running/active volume (live Translate header).
    pub(crate) fn chapter_title(&self, chapter: u32) -> Option<String> {
        self.find_chapter(chapter).map(|c| c.title.clone())
    }

    /// A run is live and accepting enqueues (not idle and not already stopping).
    pub(crate) fn is_live_run(&self) -> bool {
        self.run_active
            && self.run_queue.is_some()
            && !self.run_ctl.as_ref().is_some_and(|c| c.is_stopped())
    }

    pub(crate) fn enqueue_live(&mut self, chapters: Vec<(u32, u32)>) {
        let Some(queue) = self.run_queue.clone() else {
            return;
        };
        if chapters.is_empty() {
            self.toast = Some(Toast::warn("nothing selected"));
            return;
        }
        let whole_project = self
            .active_run
            .as_ref()
            .map(|cp| cp.whole_project)
            .unwrap_or(false);
        let run_vol = self.active_run.as_ref().map(|cp| cp.vol);
        let mut added = 0u32;
        let mut skipped = 0u32;
        for (vol, ch) in chapters {
            if !whole_project && Some(vol) != run_vol {
                skipped += 1;
                continue;
            }
            let eligible = self
                .chapter_in_vol(vol, ch)
                .map(project::translatable)
                .unwrap_or(false);
            if eligible && queue.push_back(vol, ch) {
                added += 1;
            } else {
                skipped += 1;
            }
        }
        if !whole_project && skipped > 0 && added == 0 {
            self.toast = Some(Toast::warn(format!(
                "this run only translates Vol.{:02} — can't queue another volume",
                run_vol.unwrap_or(0)
            )));
            return;
        }
        self.toast = Some(Toast::info(if skipped > 0 {
            format!("queued {added} · skipped {skipped} (done / running / not prose)")
        } else {
            format!("queued {added} chapter(s)")
        }));
        if added > 0 {
            self.push_log(LogLevel::Info, format!("enqueued {added} chapter(s)"));
            self.resync_run_checkpoint();
        }
        self.refresh_queue_panel();
        self.tx.send(AppEvent::QueueChanged);
    }

    pub(crate) fn chapter_in_vol(&self, vol: u32, chapter: u32) -> Option<&crate::model::Chapter> {
        self.active
            .as_ref()?
            .project
            .volumes
            .iter()
            .find(|v| v.number == vol)?
            .chapters
            .iter()
            .find(|c| c.number == chapter)
    }

    pub(crate) fn refresh_queue_panel(&mut self) {
        let Some(queue) = self.run_queue.clone() else {
            self.translate.set_queue(Vec::new());
            return;
        };
        let (running, pending) = queue.snapshot();
        let mut rows = Vec::with_capacity(pending.len() + 1);
        let mut pos = 1usize;
        if let Some((vol, ch)) = running {
            rows.push(self.queue_row(vol, ch, true, pos));
            pos += 1;
        }
        for (vol, ch) in pending {
            rows.push(self.queue_row(vol, ch, false, pos));
            pos += 1;
        }
        self.translate.set_queue(rows);
    }

    pub(crate) fn queue_row(
        &self,
        vol: u32,
        chapter: u32,
        running: bool,
        est_pos: usize,
    ) -> QueueRow {
        let ch = self.chapter_in_vol(vol, chapter);
        QueueRow {
            vol,
            number: chapter,
            title: ch.map(|c| c.title.clone()).unwrap_or_default(),
            kind: ch
                .map(|c| c.kind)
                .unwrap_or(crate::model::ChapterKind::Prose),
            status: ch.map(|c| c.status).unwrap_or(ChapterStatus::Pending),
            source_segments: ch.map(|c| c.source_segments).unwrap_or(0),
            running,
            est_pos,
        }
    }

    pub(crate) fn resync_run_checkpoint(&mut self) {
        let Some(queue) = self.run_queue.as_ref() else {
            return;
        };
        let (running, pending) = queue.snapshot();
        let chapters: Vec<u32> = running.into_iter().chain(pending).map(|(_, c)| c).collect();
        if let Some(cp) = self.active_run.as_mut() {
            cp.chapters = chapters;
            cp.touch_heartbeat();
            self.last_heartbeat_frame = self.frame;
            if let Err(e) = crate::workspace::session::save(cp) {
                self.push_log(
                    LogLevel::Warn,
                    format!("could not update recovery checkpoint: {e}"),
                );
            }
        }
    }
}
