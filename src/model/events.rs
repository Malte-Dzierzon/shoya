//! Application events and the UI channel (from model.rs; unchanged).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use super::project::{ChapterStatus, ChunkState};
use super::types::{
    AgentRole, LogLevel, ReviewVerdict, ThoughtProcess, ThoughtProcessField, TokenUsage, UsageStats,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefineSubagentStatus {
    Running,
    Succeeded,
    Failed,
    Canceled,
}

/// The background -> UI channel payload, sent over `tokio::sync::mpsc`. Raw crossterm
/// input is NOT here (crossterm::Event isn't Serialize); it's matched in the select! arm.
#[derive(Debug, Clone)]
#[allow(dead_code)] // event payloads are consumed selectively across screens
pub enum AppEvent {
    ChapterQueued {
        chapter: u32,
    },
    /// Coalesced signal that the live queue mirror should refresh.
    QueueChanged,
    ChapterStarted {
        chapter: u32,
    },
    /// The auto project-translate run advanced to a new volume. The UI re-points
    /// its "running volume" here so subsequent per-chapter events (whose numbers
    /// repeat across volumes) land on the right volume.
    VolumeStarted {
        vol: u32,
        label: Option<String>,
    },
    /// A volume-level pre-extraction pass is running before chapter translation.
    PrepassStarted {
        vol: u32,
    },
    PrepassFinished {
        vol: u32,
        characters: usize,
        terms: usize,
        examples: usize,
    },
    PrepassFailed {
        vol: u32,
        reason: String,
    },
    /// The loop watchdog tripped on a chapter (degenerate repetition or a stall):
    /// the whole chapter is being re-translated from scratch. `attempt` is the
    /// 1-based re-translate count, `max` the configured ceiling.
    ChapterLooping {
        chapter: u32,
        reason: String,
        attempt: u32,
        max: u32,
    },
    ChapterChunked {
        chapter: u32,
        total_chunks: usize,
        est_tokens_total: usize,
    },
    ChapterStateChanged {
        chapter: u32,
        state: ChapterStatus,
    },
    ChapterCompleted {
        chapter: u32,
    },
    ChapterFailed {
        chapter: u32,
        reason: String,
    },

    ChunkStarted {
        chapter: u32,
        chunk: usize,
        total: usize,
        est_tokens: usize,
    },
    ChunkStateChanged {
        chapter: u32,
        chunk: usize,
        state: ChunkState,
    },
    TranslatorRequested {
        chapter: u32,
        chunk: usize,
        attempt: u32,
    },
    TranslatorReturned {
        chapter: u32,
        chunk: usize,
        attempt: u32,
        thought_process: ThoughtProcess,
        translated_preview: String,
        tokens: TokenUsage,
    },
    ReviewerRequested {
        chapter: u32,
        chunk: usize,
        attempt: u32,
    },
    ReviewerReturned {
        chapter: u32,
        chunk: usize,
        attempt: u32,
        verdict: ReviewVerdict,
        feedback: Option<String>,
    },
    ChunkRetry {
        chapter: u32,
        chunk: usize,
        attempt: u32,
        max: u32,
        feedback: String,
    },
    ChunkCommitted {
        chapter: u32,
        chunk: usize,
        bytes_written: usize,
    },
    /// A chunk exhausted its review attempts but was committed anyway (the last
    /// attempt's Thai, flagged in-file with a `[REVIEW NEEDED]` banner) so the
    /// chapter can still complete. `reason` is the reviewer's final objection.
    /// `salvaged` is false when no usable Thai existed and an empty chunk was
    /// committed — the chunk is skipped, leaving the chapter partially translated.
    ChunkNeedsReview {
        chapter: u32,
        chunk: usize,
        attempts: u32,
        reason: String,
        salvaged: bool,
    },

    ToolInvoked {
        chapter: u32,
        tool: String,
        summary: String,
    },
    CharacterUpserted {
        id: String,
        jp_name: String,
        translated_name: String,
    },
    GlossaryUpserted {
        jp_term: String,
        translated_term: String,
    },
    VolumeRecapUpdated {
        chapter: u32,
    },
    ContinuityFlag {
        chapter: u32,
        severity: String,
        kind: String,
        note: String,
    },

    StreamDelta {
        chapter: u32,
        chunk: usize,
        role: AgentRole,
        delta: String,
    },
    ThoughtProcessDelta {
        chapter: u32,
        chunk: usize,
        attempt: u32,
        field: ThoughtProcessField,
        delta: String,
    },
    UsageUpdate {
        /// Whole-run cumulative usage (drives the run meter).
        run: UsageStats,
        /// Current chapter's running sub-total (drives the chapter meter).
        chapter: UsageStats,
    },
    /// One chapter finished a run: fold `delta` (this run's spend on the chapter)
    /// into the in-memory chapter total. Mirrors the VOLUME.md persistence.
    ChapterUsage {
        chapter: u32,
        delta: UsageStats,
    },

    Log {
        level: LogLevel,
        msg: String,
    },
    PipelinePaused,
    PipelineResumed,
    PipelineFinished {
        chapters_done: u32,
        chapters_failed: u32,
        /// Of the `chapters_done`, how many completed with ≥1 chunk needing review.
        chapters_need_review: u32,
        /// True when the run ended because the user requested Stop.
        stopped: bool,
        /// Whole-run usage/cost total, used to finalize the durable run history.
        run: UsageStats,
    },
    Error {
        context: String,
        msg: String,
    },

    UpdateAvailable {
        version: String,
    },
    /// Auto-update finished: the new binary is installed and goes live on the
    /// next launch. Carries the version just installed.
    UpdateInstalled {
        version: String,
    },

    ImportProgress {
        done: usize,
        total: usize,
        label: String,
    },
    ImportFinished {
        project_id: String,
        /// The volume that was just imported, so the UI can land on it (a fresh
        /// import is Vol.01; an "add volume" lands on the new volume).
        vol: u32,
    },
    VolumeImagesUpdated {
        project_id: String,
        vol: u32,
        images: usize,
        raw_files: usize,
        translated_files: usize,
    },

    /// A volume-synopsis translation finished — folded into the open synopsis
    /// editor (import wizard step or standalone overlay).
    SynopsisTranslated {
        text: String,
    },
    SynopsisFailed {
        msg: String,
    },

    /// Per-format progress while exporting a volume to deliverable files.
    ExportProgress {
        done: usize,
        total: usize,
        /// The format currently being written (e.g. "EPUB").
        label: String,
    },
    /// A volume export finished: the files written and any non-fatal warnings
    /// (chapters still NeedsReview / missing a translation / dangling images).
    /// `epub_telemetry` carries the EPUB path + counts for the Activity Log line.
    ExportFinished {
        paths: Vec<PathBuf>,
        warnings: Vec<String>,
        epub_telemetry: Option<crate::export::EpubTelemetry>,
    },

    RemoteAuthCode {
        user_code: String,
        verification_uri: String,
        /// GitHub's code-prefilled URL, if provided.
        verification_uri_complete: String,
    },
    RemoteAuthPending,
    RemotePaired {
        login: String,
        device_id: String,
        device_token: String,
    },
    RemoteAuthError {
        msg: String,
    },
    /// Browser URL for Codex OAuth.
    CodexAuthUrl {
        url: String,
    },
    /// New Codex credentials to persist.
    CodexSignedIn {
        auth: Box<crate::codex::CodexAuth>,
    },
    CodexAuthError {
        msg: String,
    },
    /// Model ids fetched from the Codex backend for the Settings picker.
    CodexModels {
        models: Vec<String>,
    },
    RemoteStatus {
        state: crate::remote::protocol::RemoteState,
        watchers: u32,
    },
    RemoteCommand(crate::remote::protocol::RemoteCommand),

    // Refine chat agent (src/agents/refine.rs -> UI).
    RefineDelta {
        delta: String,
    },
    /// Streamed reasoning shown collapsibly.
    RefineReasoning {
        delta: String,
    },
    /// Per-round token usage for the live turn (accumulates input/output counts).
    RefineUsage {
        prompt_tokens: u32,
        completion_tokens: u32,
    },
    RefineContextCompacted {
        dropped_messages: usize,
        token_estimate: u32,
        context_max: u32,
    },
    RefineMessageDone,
    /// A tool call is starting. `args` is the whole argument JSON, capped —
    /// `summary` is the one-line form the collapsed block shows.
    RefineToolInvoked {
        id: String,
        tool: String,
        summary: String,
        args: String,
    },
    /// What that call returned, so expanding it shows something worth the key.
    RefineToolReturned {
        id: String,
        ok: bool,
        detail: String,
    },
    /// A sub-agent was spawned. Everything fixed about it arrives once, here.
    RefineSubagentStarted {
        id: String,
        depth: usize,
        title: String,
        role: String,
        model: String,
        /// Running past the turn that spawned it.
        background: bool,
    },
    /// What a running sub-agent is doing right now.
    RefineSubagentActivity {
        id: String,
        activity: String,
    },
    /// A line from a sub-agent's own conversation, so its block can be opened
    /// and read rather than only counted.
    RefineSubagentTurn {
        id: String,
        text: String,
    },
    /// How a sub-agent ended.
    RefineSubagentFinished {
        id: String,
        status: RefineSubagentStatus,
        summary: String,
    },
    RefineEditApplied {
        kind: String,
        summary: String,
    },
    /// Drives `/undo`, `/diff`, and one coalesced project re-scan.
    RefineChapterEdited {
        vol: u32,
        ch: u32,
    },
    RefineError {
        msg: String,
    },
    /// `session` lets App drop updates from a stale agent.
    RefineThreadUpdated {
        session: String,
        messages: Vec<crate::llm::Message>,
    },
    /// Current task checklist; replaces the prior plan.
    RefinePlanUpdated {
        steps: Vec<PlanStep>,
    },
    RefineSubagentPlanUpdated {
        id: String,
        steps: Vec<PlanStep>,
    },
    /// Edit approval prompt for a paused mutating tool.
    RefineApprovalRequest {
        id: u64,
        summary: String,
        diff: String,
    },
    /// Blocking `ask_user` prompt: one card, however many questions the agent
    /// put in the one call.
    RefineDecisionRequest {
        id: u64,
        questions: Vec<RefineQuestion>,
    },
    RefineRequest(RefineRequest),
}

/// One question on an `ask_user` card.
///
/// Declared here rather than beside the tool, because the tool's deserialiser
/// and the UI that answers it have to agree on the shape, and agreeing once is
/// the only way they stay agreed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct RefineQuestion {
    pub question: String,
    /// Offered choices. Empty means the answer is free text — but the box is
    /// there either way, so an offered option is never the only way to answer.
    #[serde(default)]
    pub options: Vec<String>,
    /// Several answers allowed. The agent opts in; the card toggles with Space.
    #[serde(default)]
    pub multiple: bool,
}

/// Heavier Refine operations routed back through `App`.
#[derive(Debug, Clone)]
pub enum RefineRequest {
    Retranslate { vol: u32, chapters: Vec<u32> },
    RefineChapter { vol: u32, ch: u32, feedback: String },
}

/// One Refine plan step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub step: String,
    #[serde(default)]
    pub status: PlanStepStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
}

/// Clonable sender handle background tasks use to talk to the UI.
#[derive(Clone)]
pub struct EventTx(pub tokio::sync::mpsc::UnboundedSender<AppEvent>);

impl EventTx {
    pub fn send(&self, e: AppEvent) {
        let _ = self.0.send(e);
    }
}
