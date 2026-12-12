//! Remote-control projection: the pure `App -> protocol` snapshot/delta
//! builders the relay task ships. Split out of `mod.rs` so the app core does
//! not carry the wire format; behavior unchanged.

use crate::model::{AppEvent, ChapterStatus};

use super::App;
use super::progress::{
    remote_agent_role, remote_chapter_status, remote_chunk_state, remote_log_level,
    remote_term_policy,
};

impl App {
    pub(super) fn push_remote_snapshot(&mut self) {
        if let Some(out) = self.remote_out.clone() {
            let _ = out.send(crate::remote::protocol::RemoteOutbound::Snapshot(Box::new(
                self.remote_snapshot(),
            )));
        }
    }

    fn remote_snapshot(&mut self) -> crate::remote::protocol::RemoteSnapshot {
        use crate::remote::protocol::{LogLine, RemoteSnapshot};
        let (running, pending) = self.remote_queue();
        let paused = self
            .run_ctl
            .as_ref()
            .map(|c| c.is_paused())
            .unwrap_or(false);
        let (run, chapter) = self.translate.usage_snapshots();
        let log_tail = self
            .log
            .iter()
            .rev()
            .take(40)
            .rev()
            .map(|(level, msg)| LogLine {
                level: remote_log_level(*level).into(),
                msg: msg.clone(),
            })
            .collect();
        RemoteSnapshot {
            app_version: crate::update::version_string(),
            project: self.active.as_ref().map(|a| a.project.title.clone()),
            vol: self.active.as_ref().map(|a| a.vol),
            run_active: self.run_active,
            paused,
            running,
            queue: pending.clone(),
            tally: self.remote_tally(),
            usage_run: run,
            usage_chapter: chapter,
            log_tail,
            chapters: self.remote_chapter_roster(),
            projects: self.remote_projects(),
            volumes: self.remote_volumes(),
            lexicon: self.remote_lexicon(),
        }
    }

    fn remote_projects(&self) -> Vec<crate::remote::protocol::RemoteProject> {
        use crate::remote::protocol::RemoteProject;
        let active_id = self.active.as_ref().map(|a| a.project.id.as_str());
        self.projects
            .iter()
            .map(|p| {
                let mut chapters = 0u32;
                let mut done = 0u32;
                for v in &p.volumes {
                    for ch in &v.chapters {
                        chapters += 1;
                        if ch.status == ChapterStatus::Done {
                            done += 1;
                        }
                    }
                }
                RemoteProject {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    translated_title: p.translated_title.clone(),
                    volumes: p.volumes.len() as u32,
                    chapters,
                    done,
                    active: active_id == Some(p.id.as_str()),
                }
            })
            .collect()
    }

    fn remote_volumes(&mut self) -> Vec<crate::remote::protocol::RemoteVolume> {
        use crate::remote::protocol::RemoteVolume;
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        // The active volume's recap/synopsis comes from the cache built by
        // `volume::load`, rebuilt only when the volume or project changed or
        // a recap/synopsis write marked it dirty; other volumes carry counts
        // + label only.
        let (root, vol) = (active.workspace.root.clone(), active.vol);
        let (synopsis, recap) = match self
            .remote_volume_cache
            .as_ref()
            .filter(|(r, v, _, _)| !self.volume_dirty && *r == root && *v == vol)
        {
            Some(c) => (c.2.clone(), c.3.clone()),
            None => {
                let vd = crate::workspace::volume::load(&active.workspace);
                self.remote_volume_cache = Some((
                    root,
                    vol,
                    vd.translated_synopsis.clone(),
                    vd.running_recap.clone(),
                ));
                self.volume_dirty = false;
                (vd.translated_synopsis, vd.running_recap)
            }
        };
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        active
            .project
            .volumes
            .iter()
            .map(|v| {
                let total = v.chapters.len() as u32;
                let done = v
                    .chapters
                    .iter()
                    .filter(|c| c.status == ChapterStatus::Done)
                    .count() as u32;
                let is_active = v.number == active.vol;
                RemoteVolume {
                    number: v.number,
                    label: v.label.clone(),
                    translated_synopsis: if is_active {
                        synopsis.clone()
                    } else {
                        String::new()
                    },
                    recap: if is_active {
                        recap.clone()
                    } else {
                        String::new()
                    },
                    done,
                    total,
                    active: is_active,
                }
            })
            .collect()
    }

    fn remote_lexicon(&mut self) -> crate::remote::protocol::RemoteLexicon {
        use crate::remote::protocol::{RemoteCharacter, RemoteLexicon, RemoteTerm};
        let Some(active) = self.active.as_ref() else {
            return RemoteLexicon::default();
        };
        let dir = active.project.dir.clone();
        if !self.lexicon_dirty
            && let Some((cached_dir, cached)) = &self.remote_lexicon_cache
            && *cached_dir == dir
        {
            return cached.clone();
        }
        let ws = &active.workspace;
        let characters = crate::workspace::characters::load(ws)
            .into_iter()
            .map(|c| RemoteCharacter {
                jp_name: c.jp_name,
                translated_name: c.translated_name,
                romaji: c.romaji,
                gender: c.gender,
                honorific: c.honorific,
                notes: c.notes,
                first_seen_chapter: c.first_seen_chapter,
            })
            .collect();
        let glossary = crate::workspace::glossary::load(ws)
            .into_iter()
            .map(|t| {
                let policy = remote_term_policy(crate::workspace::glossary::effective_policy(&t));
                RemoteTerm {
                    jp_term: t.jp_term,
                    translated_term: t.translated_term,
                    romaji: t.romaji,
                    category: t.category,
                    gloss: t.gloss,
                    policy: policy.into(),
                    first_seen_chapter: t.first_seen_chapter,
                }
            })
            .collect();
        let built = RemoteLexicon {
            characters,
            glossary,
        };
        self.remote_lexicon_cache = Some((dir, built.clone()));
        self.lexicon_dirty = false;
        built
    }

    fn remote_chapter_roster(&self) -> Vec<crate::remote::protocol::RemoteChapter> {
        use crate::model::ChapterKind;
        use crate::remote::protocol::RemoteChapter;
        let Some(active) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut roster = Vec::new();
        for vol in &active.project.volumes {
            for ch in &vol.chapters {
                let kind = match ch.kind {
                    ChapterKind::Prose => "prose",
                    ChapterKind::ImageOnly => "image",
                    ChapterKind::Empty => "empty",
                };
                roster.push(RemoteChapter {
                    vol: vol.number,
                    ch: ch.number,
                    title: ch.title.clone(),
                    kind: kind.into(),
                    status: remote_chapter_status(ch.status).into(),
                });
            }
        }
        roster
    }

    fn remote_queue(
        &self,
    ) -> (
        Option<crate::remote::protocol::ChapterId>,
        Vec<crate::remote::protocol::ChapterId>,
    ) {
        use crate::remote::protocol::ChapterId;
        match self.run_queue.as_ref() {
            Some(q) => {
                let (running, pending) = q.snapshot();
                let running = running.map(|(vol, ch)| ChapterId { vol, ch });
                let pending = pending
                    .into_iter()
                    .map(|(vol, ch)| ChapterId { vol, ch })
                    .collect();
                (running, pending)
            }
            None => (None, Vec::new()),
        }
    }

    fn remote_tally(&self) -> crate::remote::protocol::TallySnapshot {
        let t = self.tally();
        crate::remote::protocol::TallySnapshot {
            done: t.done,
            working: t.working,
            pending: t.pending,
            failed: t.failed,
            total: t.done + t.working + t.pending + t.failed,
        }
    }

    pub(super) fn project_and_send_remote(&mut self, ev: &AppEvent) {
        use crate::remote::protocol::{LogLine, RemoteDelta as D, RemoteOutbound as O};
        let Some(out) = self.remote_out.clone() else {
            return;
        };
        let send = |d: D| {
            let _ = out.send(O::Delta(d));
        };
        match ev {
            AppEvent::QueueChanged => {
                let (running, pending) = self.remote_queue();
                send(D::Queue { running, pending });
            }
            AppEvent::ChapterStarted { chapter } => {
                let (running, pending) = self.remote_queue();
                send(D::Queue { running, pending });
                send(D::Chapter {
                    chapter: *chapter,
                    status: "translating".into(),
                });
                send(D::Tally(self.remote_tally()));
            }
            AppEvent::ChapterStateChanged { chapter, state } => {
                send(D::Chapter {
                    chapter: *chapter,
                    status: remote_chapter_status(*state).into(),
                });
                send(D::Tally(self.remote_tally()));
            }
            AppEvent::ChapterCompleted { chapter } => {
                send(D::Chapter {
                    chapter: *chapter,
                    status: "done".into(),
                });
                send(D::Tally(self.remote_tally()));
            }
            AppEvent::ChapterFailed { chapter, .. } => {
                send(D::Chapter {
                    chapter: *chapter,
                    status: "failed".into(),
                });
                send(D::Tally(self.remote_tally()));
            }
            AppEvent::ChunkStarted {
                chapter,
                chunk,
                total,
                ..
            } => send(D::Chunk {
                chapter: *chapter,
                chunk: *chunk,
                total: *total,
                state: "translating".into(),
            }),
            AppEvent::ChunkStateChanged {
                chapter,
                chunk,
                state,
            } => send(D::Chunk {
                chapter: *chapter,
                chunk: *chunk,
                total: 0,
                state: remote_chunk_state(*state).into(),
            }),
            AppEvent::StreamDelta {
                chapter,
                chunk,
                role,
                delta,
            } => send(D::Stream {
                chapter: *chapter,
                chunk: *chunk,
                role: remote_agent_role(*role).into(),
                delta: delta.clone(),
            }),
            AppEvent::UsageUpdate { run, chapter } => send(D::Usage {
                run: run.into(),
                chapter: chapter.into(),
            }),
            AppEvent::Log { level, msg } => send(D::Log(LogLine {
                level: remote_log_level(*level).into(),
                msg: msg.clone(),
            })),
            AppEvent::Error { context, msg } => send(D::Log(LogLine {
                level: "error".into(),
                msg: format!("{context}: {msg}"),
            })),
            AppEvent::PipelineFinished {
                chapters_done,
                chapters_failed,
                chapters_need_review,
                stopped,
                ..
            } => {
                send(D::RunFinished {
                    done: *chapters_done,
                    failed: *chapters_failed,
                    need_review: *chapters_need_review,
                    stopped: *stopped,
                });
                send(D::Tally(self.remote_tally()));
            }
            // Cast/glossary changed — refresh the lexicon view wholesale. Fires
            // during the Orchestrator's metadata turn; cheap (small files).
            AppEvent::CharacterUpserted { .. } | AppEvent::GlossaryUpserted { .. } => {
                send(D::Lexicon(self.remote_lexicon()));
            }
            AppEvent::PipelinePaused
            | AppEvent::PipelineResumed
            | AppEvent::VolumeStarted { .. }
            | AppEvent::VolumeRecapUpdated { .. } => {
                let _ = out.send(O::Snapshot(Box::new(self.remote_snapshot())));
            }
            _ => {}
        }
    }
}
