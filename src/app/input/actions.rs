//! `App::apply`: the single mutation funnel for `Action` (moved verbatim
//! from `app/mod.rs`; behavior unchanged).

use crate::app::import_flow;
use crate::app::overlay::Overlay;
use crate::app::progress::working_root;
use crate::app::{Action, Screen, Toast};
use crate::model::AppEvent;

impl crate::app::App {
    /// Apply an `Action` through the single mutation funnel. Used by the TUI
    /// key/mouse router and by tests.
    pub(crate) fn apply(&mut self, a: Action) {
        match a {
            Action::None => {}
            Action::Quit => {
                self.running = false;
            }
            #[cfg(test)]
            Action::RescanShelf => {
                let root = working_root();
                self.shelf.rescan(&root);
                self.projects = crate::workspace::scan::scan_projects(&root);
                // Nothing downstream folds an event for this, and the snapshot
                // reads `projects`, so a watching dashboard would otherwise
                // stay on the old shelf until some unrelated event moved it.
                self.push_remote_snapshot();
            }
            Action::DismissToast => {
                self.toast = None;
            }
            Action::FocusNext => {
                self.focus.next(&self.zones);
            }
            Action::FocusPrev => {
                self.focus.prev(&self.zones);
            }
            Action::ClearFocus => {
                self.focus.clear();
            }
            Action::Notify { level, msg } => {
                self.toast = Some(Toast { level, msg });
            }
            Action::LexiconSaved { msg } => {
                self.toast = Some(Toast::info(msg));
                self.lexicon_dirty = true;
            }
            Action::CancelLexiconEdit => {
                self.lexicon.discard_edit();
            }
            Action::ActivateFocused => {
                // The focused control means the same thing however it is
                // reached, so this routes through the click handler rather
                // than restating what each zone does.
                if let Some(id) = self.focus.get() {
                    if let Some(action) = self.chrome_action(id) {
                        self.apply(action);
                    } else if let Some(action) = self.focused_action(id) {
                        self.apply(action);
                    }
                }
            }
            Action::OpenMenu(menu) => {
                // The menu takes the keyboard; leaving focus on the control
                // behind it would let Space fire that control instead.
                self.focus.clear();
                self.menu = Some(*menu);
            }
            Action::CloseMenu => {
                self.menu = None;
            }
            Action::Goto(s) => {
                self.screen = s;
                self.toast = None;
                // A menu belongs to the screen it was opened on.
                self.menu = None;
            }
            Action::ShowOverlay(ov) => {
                self.menu = None;
                // Palette placeholders carry no config; rebuild from live config.
                self.overlay = match *ov {
                    // Welcome placeholders carry no status; rebuild from live state.
                    Overlay::Welcome(_) => {
                        let key = crate::config::resolve_api_key(&self.cfg).is_some();
                        let sample = crate::workspace::sample::sample_exists(&working_root());
                        Overlay::welcome(key, sample)
                    }
                    Overlay::Settings(ph) => Overlay::settings_with_field(&self.cfg, ph.field),
                    Overlay::Theme(_) => Overlay::theme(self.cfg.theme),
                    // QA placeholders (palette / screen `Q`) carry no data; rebuild
                    // the report from the live active project on show.
                    Overlay::Qa(_) => self.build_qa_overlay(),
                    // Reader jump placeholders carry no targets; rebuild the
                    // chapter/section/bookmark list from live state on show.
                    Overlay::ReaderJump(_) => self.build_jump_overlay(),
                    // The palette's fixed entries are navigation; what you
                    // actually want to reach is named by the project.
                    Overlay::Palette(_) => self.build_palette_overlay(),
                    other => other,
                };
                self.sync_settings_remote();
            }
            Action::CloseOverlay => {
                // Appearance recolours as it is cycled, so closing without
                // saving has a preview to undo.
                if matches!(self.overlay, Overlay::Settings(_)) {
                    self.theme = self.cfg.theme.build_adaptive();
                    crate::ui::glyphs::set_glyph_set(crate::ui::glyphs::GlyphSet::from_choice(
                        self.cfg.glyph_set,
                    ));
                }
                self.overlay = Overlay::None;
            }
            Action::RefineSubmit { text } => {
                self.refine_submit(text);
            }
            Action::RefineCancel => {
                self.refine_cancel();
            }
            Action::RefineClear => {
                self.refine_clear();
            }
            Action::RefineOpenSessions => {
                self.refresh_refine_sessions();
                self.refine
                    .open_picker(self.refine_sessions.clone(), self.refine_session_id.clone());
            }
            Action::RefineNewSession => {
                self.refine_new_session();
            }
            Action::RefineSwitchSession { id } => {
                self.refine_switch_session(id);
            }
            Action::RefineDeleteSession { id } => {
                self.refine_delete_session(id);
            }
            Action::RefineRenameSession { title } => {
                self.refine_rename_session(title);
            }
            Action::RefineSetModel { model } => {
                self.refine_set_model(model);
            }
            Action::RefineUndo => {
                self.refine_undo();
            }
            Action::RefineOpenDiff => {
                self.refine_open_diff();
            }
            Action::RefineCompact => {
                if let Some(tx) = &self.refine_tx {
                    let _ = tx.send(crate::agents::refine::RefineControl::Compact);
                    self.toast = Some(Toast::info("compacting refine conversation…".to_string()));
                } else {
                    self.toast = Some(Toast::warn("no active refine session".to_string()));
                }
            }
            Action::RefineExport => {
                self.refine_export();
            }
            Action::RefineCycleApprovalMode => {
                let mode = self.refine_interact.cycle_mode();
                self.refine.set_approval_mode(mode);
                let detail = match mode {
                    crate::agents::refine::ApprovalMode::Auto => {
                        "auto — the model asks before edits you might not want"
                    }
                    crate::agents::refine::ApprovalMode::Ask => {
                        "ask — every edit pauses for your accept/reject"
                    }
                    crate::agents::refine::ApprovalMode::Always => {
                        "always-approve — edits apply directly"
                    }
                };
                self.toast = Some(Toast::info(format!("approval mode: {detail}")));
            }
            Action::RefineRespondInteraction { id, answer } => {
                self.refine_interact.resolve(id, answer);
            }
            Action::OpenProject(id) => {
                self.open_project(id);
            }
            Action::SetActiveVolume { vol } => {
                self.set_active_volume(vol);
            }
            Action::AddVolume => {
                self.open_add_volume();
            }
            Action::AddChapters { vol } => {
                self.open_add_chapters(vol);
            }
            Action::RefreshVolumeImages { vol } => {
                self.refresh_volume_images(vol);
            }
            Action::RefreshVolumeImagesFromFile { vol, source } => {
                self.start_volume_image_refresh(vol, source);
            }
            Action::RescanImageSources { vol } => {
                let files = import_flow::epub_source_files();
                self.overlay.set_image_source_files(files.clone());
                if !matches!(self.overlay, Overlay::ImageSource(_)) {
                    self.overlay = Overlay::image_source(files.clone(), vol);
                }
                self.toast = Some(Toast::info(format!(
                    "{} source EPUB file(s) found",
                    files.len()
                )));
            }
            Action::DeleteChapters { vol, chapters } => {
                self.delete_chapters(vol, &chapters);
            }
            Action::RescanImports => {
                let files = crate::workspace::scan::find_importable_files(&working_root());
                self.shelf.rescan(&working_root());
                if let Overlay::Import(st) = &mut self.overlay {
                    st.set_files(files.clone());
                }
                self.toast = Some(Toast::info(format!(
                    "{} importable file(s) found",
                    files.len()
                )));
            }
            Action::ExportVolume { vol, formats } => {
                self.start_export(vol, formats);
            }
            Action::RelinkVolume { vol } => {
                self.relink_volume(vol);
            }
            Action::DeleteProject { id } => {
                self.delete_project(id);
            }
            Action::OpenChapter { chapter } => {
                self.open_chapter(chapter);
            }
            Action::OpenChapterAt { chapter, line } => {
                self.open_chapter(chapter);
                // open_chapter only navigates on success; scroll only when it landed.
                if matches!(self.screen, Screen::Reader) && self.reader.current_chapter() == chapter
                {
                    self.reader.scroll_to_line(line);
                }
            }
            Action::OpenChapterAtChunk { chapter, chunk } => {
                self.open_chapter(chapter);
                if matches!(self.screen, Screen::Reader) && self.reader.current_chapter() == chapter
                {
                    self.reader.scroll_to_chunk(chunk);
                }
            }
            Action::ReaderStepChapter { forward } => {
                self.step_reader_chapter(forward);
            }
            Action::ReaderSearch { query } => {
                let count = self.reader.run_search(&query);
                self.toast = Some(if count == 0 {
                    Toast::info(format!("no matches for “{}”", query.trim()))
                } else {
                    Toast::info(format!("{count} match(es) · > next · < prev"))
                });
            }
            Action::ToggleReaderBookmark {
                chapter,
                line,
                label,
            } => {
                self.toggle_reader_bookmark(chapter, line, label);
            }
            Action::ImportFile {
                source,
                title,
                translated_title,
                vol,
                synopsis_raw,
                translated_synopsis,
                target_language,
                append,
            } => {
                self.start_import(
                    source,
                    title,
                    translated_title,
                    vol,
                    synopsis_raw,
                    translated_synopsis,
                    target_language,
                    append,
                );
            }
            Action::TranslateSynopsis {
                raw,
                attempt,
                target_language,
            } => {
                self.translate_synopsis(raw, attempt, target_language);
            }
            Action::SaveSynopsis {
                raw,
                translated_synopsis,
            } => {
                self.save_synopsis(raw, translated_synopsis);
            }
            Action::TranslateProjectTitle {
                raw,
                attempt,
                target_language,
            } => {
                self.translate_project_title(raw, attempt, target_language);
            }
            Action::SaveProjectTitle {
                id,
                raw,
                translated_title,
            } => {
                self.save_project_title(id, raw, translated_title);
            }
            Action::SaveReaderNote {
                chapter,
                line,
                note,
            } => {
                self.save_reader_note(chapter, line, note);
            }
            Action::OpenReaderEdit { chapter, chunk } => {
                self.open_reader_edit(chapter, chunk);
            }
            Action::SaveReaderEdit {
                chapter,
                chunk,
                text,
            } => {
                self.save_reader_edit(chapter, chunk, text);
            }
            Action::StartTranslation { chapters } => {
                self.request_translation(chapters);
            }
            Action::EnqueueChapters { chapters } => {
                if self.is_live_run() {
                    self.enqueue_live(chapters);
                } else {
                    self.request_translation_ids(chapters);
                }
            }
            Action::QueueMoveUp { vol, ch } => {
                if let Some(q) = self.run_queue.as_ref() {
                    q.move_item_up(vol, ch);
                    self.refresh_queue_panel();
                    self.tx.send(AppEvent::QueueChanged);
                }
            }
            Action::QueueMoveDown { vol, ch } => {
                if let Some(q) = self.run_queue.as_ref() {
                    q.move_item_down(vol, ch);
                    self.refresh_queue_panel();
                    self.tx.send(AppEvent::QueueChanged);
                }
            }
            Action::SortQueue => {
                if let Some(q) = self.run_queue.as_ref() {
                    q.sort_by_number();
                    self.refresh_queue_panel();
                    self.tx.send(AppEvent::QueueChanged);
                }
            }
            Action::DequeueChapter { vol, ch } => {
                if let Some(q) = self.run_queue.as_ref() {
                    if q.remove_item(vol, ch) {
                        self.toast = Some(Toast::info(format!("removed ch {ch} from the queue")));
                    }
                    self.resync_run_checkpoint();
                    self.refresh_queue_panel();
                    self.tx.send(AppEvent::QueueChanged);
                }
            }
            Action::ContinueTranslation { chapters } => {
                self.begin_translation(chapters, false);
            }
            Action::RestartTranslation { chapters } => {
                self.begin_translation(chapters, true);
            }
            Action::ContinueTranslationMulti { chapters } => {
                self.begin_multi_volume_translation(chapters, false, None);
            }
            Action::RestartTranslationMulti { chapters } => {
                self.begin_multi_volume_translation(chapters, true, None);
            }
            Action::StartVolumeTranslation { vol } => {
                self.request_volume_translation(vol);
            }
            Action::StartProjectTranslation => {
                self.request_project_translation();
            }
            Action::BeginProjectTranslation => {
                self.begin_project_translation(None);
            }
            Action::PauseRun => match &self.run_ctl {
                Some(ctl) => {
                    ctl.toggle_pause();
                    self.toast = Some(Toast::info("pause toggled (resumes on p)"));
                }
                None => self.toast = Some(Toast::warn("no run in progress")),
            },
            Action::StopRun => match &self.run_ctl {
                Some(ctl) => {
                    ctl.stop();
                    self.toast = Some(Toast::warn("stopping after current chunk …"));
                }
                None => self.toast = Some(Toast::warn("no run in progress")),
            },
            Action::ResumeSession => {
                self.resume_session();
            }
            Action::DiscardSession => {
                if let Some(cp) = self.pending_recovery.take() {
                    self.mark_recovery_discarded(&cp);
                    crate::workspace::session::clear_for(&cp.project_dir);
                }
                self.overlay = Overlay::None;
                self.toast = Some(Toast::info("interrupted run discarded"));
            }
            Action::DeleteGlossary { jp_term } => {
                if let Some(active) = self.active.as_ref() {
                    match crate::workspace::glossary::remove(&active.workspace, &jp_term) {
                        Ok(()) => self.toast = Some(Toast::info(format!("removed {jp_term}"))),
                        Err(e) => self.toast = Some(Toast::error(format!("delete failed: {e}"))),
                    }
                }
                self.overlay = Overlay::None;
            }
            Action::DeleteCharacter { id } => {
                if let Some(active) = self.active.as_ref() {
                    match crate::workspace::characters::remove(&active.workspace, &id) {
                        Ok(()) => self.toast = Some(Toast::info("character removed")),
                        Err(e) => self.toast = Some(Toast::error(format!("delete failed: {e}"))),
                    }
                }
                self.overlay = Overlay::None;
            }
            Action::SaveSettings {
                models,
                openrouter_key,
                tokenrouter_key,
                opencodego_key,
                google_key,
                cloudflare_account_id,
                cloudflare_api_token,
                theme,
                glyph_set,
                update_mode,
                release_channel,
                service_tier,
                preferred_language,
                max_attempts,
                retry_attempts,
                retry_cooldown_secs,
                continuity_sentences,
                loop_stall_secs,
                max_chapter_retranslates,
                parallel_lookahead,
                parallel_workers,
                worker_stagger_ms,
                review_mode,
                orchestrator_mode,
                chunk_target_tokens,
                chunk_hard_cap_tokens,
                prepass_extract,
                coherence_check,
                bilingual_epub,
                fallback_models,
                extra_lanes,
                system_one,
                typesafe_key,
            } => {
                self.save_settings(
                    *models,
                    openrouter_key,
                    tokenrouter_key,
                    opencodego_key,
                    google_key,
                    cloudflare_account_id,
                    cloudflare_api_token,
                    theme,
                    glyph_set,
                    update_mode,
                    release_channel,
                    service_tier,
                    preferred_language,
                    max_attempts,
                    retry_attempts,
                    retry_cooldown_secs,
                    continuity_sentences,
                    loop_stall_secs,
                    max_chapter_retranslates,
                    parallel_lookahead,
                    parallel_workers,
                    worker_stagger_ms,
                    review_mode,
                    orchestrator_mode,
                    chunk_target_tokens,
                    chunk_hard_cap_tokens,
                    prepass_extract,
                    coherence_check,
                    bilingual_epub,
                    fallback_models,
                    extra_lanes,
                    *system_one,
                    typesafe_key,
                );
            }
            Action::CreateSample => {
                self.create_sample_project();
            }
            Action::OpenImport => {
                let files = crate::workspace::scan::find_importable_files(&working_root());
                self.overlay = Overlay::import(files, &self.projects, self.cfg.preferred_language);
            }
            Action::DismissWelcome => {
                self.mark_onboarded();
                self.overlay = Overlay::None;
            }
            Action::PreviewTheme(id) => {
                // Live recolor only; picker stays open, config untouched.
                self.theme = id.build_adaptive();
            }
            Action::PreviewGlyphs(id) => {
                // Live repertoire switch only; saving is `SaveSettings`' job.
                crate::ui::glyphs::set_glyph_set(crate::ui::glyphs::GlyphSet::from_choice(id));
            }
            Action::CycleGlyphs => {
                self.cfg.glyph_set = self.cfg.glyph_set.cycled(true);
                crate::ui::glyphs::set_glyph_set(crate::ui::glyphs::GlyphSet::from_choice(
                    self.cfg.glyph_set,
                ));
                match crate::config::save(&self.cfg) {
                    Ok(()) => {
                        self.toast = Some(Toast::info(format!(
                            "glyphs → {}",
                            self.cfg.glyph_set.label()
                        )))
                    }
                    Err(e) => self.toast = Some(Toast::error(format!("save failed: {e}"))),
                }
            }
            Action::SaveTheme(id) => {
                self.cfg.theme = id;
                self.theme = id.build_adaptive();
                match crate::config::save(&self.cfg) {
                    Ok(()) => self.toast = Some(Toast::info(format!("theme → {}", id.label()))),
                    Err(e) => self.toast = Some(Toast::error(format!("save failed: {e}"))),
                }
                // Close the picker; other overlays (GUI Settings saves the theme
                // from its Appearance tab) stay open.
                if matches!(self.overlay, Overlay::Theme(_)) {
                    self.overlay = Overlay::None;
                }
            }
            Action::CancelTheme => {
                // Revert any preview to the saved theme and close.
                self.theme = self.cfg.theme.build_adaptive();
                self.overlay = Overlay::None;
            }
            Action::StartRemoteLogin => self.start_remote_login(),
            Action::EnableRemote => self.enable_remote(),
            Action::DisableRemote => self.disable_remote(),
            Action::RemoteLogout => self.remote_logout(),
            Action::OpenAuthUrl => self.open_auth_url(),
            Action::CopyAuthCode => self.copy_auth_code(),
            Action::RefreshModels { provider, forced } => self.refresh_models(provider, forced),
            Action::OpenLexiconEntry { jp } => {
                self.lexicon.set_filter(jp);
                self.screen = Screen::Lexicon;
            }
            Action::RunScreenCommand { id } => {
                let next = self.run_screen_action(id);
                self.apply(next);
            }
            Action::RefineCancelSubagent { id } => {
                if self.refine_subagents.cancel(&id) {
                    self.toast = Some(Toast::info(format!("stopping sub-agent · {id}")));
                } else {
                    self.toast = Some(Toast::warn("that sub-agent is not running"));
                }
            }
            Action::RefineCopyBlock { text } => {
                self.request_copy(text, "copied block".to_string());
            }
            Action::ReaderCopy { text, lines } => {
                self.request_copy(text, format!("copied {lines} translated lines"));
            }
        }
    }
}
