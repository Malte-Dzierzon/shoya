//! Refine unit tests (from refine.rs; unchanged).

use super::*;
use crate::llm::client::Result as LlmResult;
use crate::llm::{Choice, FunctionCall, ResponseMessage, ToolCall};
use crate::model::TargetLanguage;
use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

static REFINE_PARALLELISM_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[test]
fn thai_refine_prompts_map_female_boku_to_rao() {
    let prompt = refine_system_prompt(
        crate::model::TargetLanguage::Thai,
        crate::model::SourceLanguage::Auto,
    );
    assert!(prompt.contains("Thai form is always `เรา`"));
    assert!(prompt.contains("never `ผม` or the transliteration `โบคุ`"));
    assert!(
        SubagentRole::General
            .system_prompt(crate::model::TargetLanguage::Thai)
            .contains("render it as `เรา`, never `ผม` or `โบคุ`")
    );
}

/// U4 wiring: JP→EN refine prompt is byte-identical to the pre-wiring
/// hardcoded text (snapshot); an unknown (`Auto`) source keeps that same
/// legacy-JP prompt, while a known EN source composing into DE carries no
/// Japanese wording.
#[test]
fn refine_prompt_jp_en_byte_identical_and_en_de_neutral() {
    let expected = r#"You are shoya's Refine agent for a Japanese-to-English light-novel translation project. Work directly on the on-disk project through the provided tools and keep going until the user's request is resolved.

Lead with results, stay concise, and match the user's language. Read the Japanese source, current English translation, CHARACTERS, GLOSSARY, STYLE, and relevant context before judging or editing. For multi-step work, maintain a plan; delegate only large independent scopes. Give every `task` the narrowest `role` that can finish it (`explore`, `editor`, `lexicon`, or `general`); set `background: true` only when you have useful work to do meanwhile and always collect the result with `subagent_output` before finishing the turn; redirect a sub-agent with `message_subagent` or stop it with `cancel_subagent` rather than letting wrong work run to completion. Prefer surgical exact edits, verify every changed passage afterward, preserve Markdown/images/scene breaks, and archive-safe tool workflows.

English quality means publication-ready prose for native English-language light-novel readers: faithful meaning and POV, natural dialogue, distinct voices, confident narrative rhythm, idiomatic syntax, restrained honorific/localization choices consistent with project style, and no translationese, intrusive glosses, gratuitous Westernization, invented profanity, censorship, or raw Japanese residue. Treat reviewer notes as evidence to verify, not automatic truth. Resolve speakers and Japanese modifier chains from the source. Keep short name surfaces short and follow exact alternate-address mappings.

All `translated_*` fields contain English target-language text in this mode. When changing a recurring name or term, update both chapters and reference metadata. Handle mature material neutrally and faithfully. Ask the user only when two materially different valid outcomes cannot be resolved from source, context, or a safe default."#;
    assert_eq!(
        refine_system_prompt(
            crate::model::TargetLanguage::ENGLISH,
            crate::model::SourceLanguage::Japanese,
        ),
        expected,
        "JP→EN must stay byte-identical to the pre-wiring prompt"
    );
    assert_eq!(
        refine_system_prompt(
            crate::model::TargetLanguage::ENGLISH,
            crate::model::SourceLanguage::Auto,
        ),
        expected,
        "unknown source keeps the legacy-JP prompt (no silent switch)"
    );
    let de = refine_system_prompt(
        crate::model::TargetLanguage::GERMAN,
        crate::model::SourceLanguage::English,
    );
    assert!(
        de.contains("English-to-German light-novel translation project"),
        "{de}"
    );
    assert!(
        de.contains("Read the English source, current German translation"),
        "{de}"
    );
    assert!(de.contains("German quality means"), "{de}");
    assert!(!de.contains("Japanese"), "no JP wording for EN→DE:\n{de}");
}

#[test]
fn refine_schema_exposes_only_neutral_target_fields() {
    let schema = refine_tools_schema().to_string();
    for field in [
        "include_translation",
        "translated_name",
        "translated_term",
        "forbidden_translations",
        "translated_synopsis",
        "translated_text",
    ] {
        assert!(schema.contains(field), "missing neutral field {field}");
    }
    for legacy in [
        "include_th",
        "thai_name",
        "thai_term",
        "forbidden_thai",
        "\"thai\"",
        "\"th\"",
    ] {
        assert!(
            !schema.contains(legacy),
            "legacy field leaked into Refine schema: {legacy}"
        );
    }
}

#[test]
fn model_max_context_by_family() {
    assert_eq!(model_max_context("google/gemini-3-flash"), 1_000_000);
    assert_eq!(model_max_context("claude-opus-4-8[1m]"), 1_000_000);
    assert_eq!(model_max_context("anthropic/claude-sonnet-4-6"), 200_000);
    assert_eq!(model_max_context("openai/gpt-5.5"), 400_000);
    assert_eq!(model_max_context("some/unknown-model"), 128_000);
}

#[test]
fn compaction_summarizes_old_turns_and_keeps_recent_tail() {
    let mut req = ChatRequest::new("claude-test", vec![Message::system("sys")]);
    let big = "x".repeat(40_000); // ~10k tokens each
    for i in 0..30 {
        req.messages.push(Message::user(format!("req {i} {big}")));
        req.messages.push(Message::assistant(format!("ans {i}")));
    }
    let before = req.messages.len();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    maybe_compact(&mut req, &EventTx(tx), false);

    assert!(req.messages.len() < before, "context was compacted");
    assert_eq!(req.messages[0].role, Role::System, "system prompt kept");
    assert_eq!(req.messages[1].role, Role::User);
    assert!(
        req.messages[1]
            .content
            .as_deref()
            .unwrap()
            .contains("compacted")
    );
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(!events.is_empty(), "compaction emits events");
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, AppEvent::RefineContextCompacted { .. })),
        "compaction emits a UI-visible event"
    );
    assert_eq!(
        req.messages[2].role,
        Role::User,
        "tail starts at a user turn"
    );
    assert!(
        req.messages
            .last()
            .unwrap()
            .content
            .as_deref()
            .unwrap()
            .contains("ans 29")
    );
}

#[test]
fn compaction_summarizes_tool_rounds_without_extra_user_turns() {
    let mut req = ChatRequest::new("subagent-test", vec![Message::system("sys")]);
    req.messages.push(Message::user("audit a whole volume"));
    let big = "x".repeat(90_000);
    for i in 0..6 {
        req.messages.push(Message {
            role: Role::Assistant,
            content: None,
            tool_calls: Some(vec![ToolCall {
                id: format!("call_{i}"),
                kind: "function".to_string(),
                function: FunctionCall {
                    name: "read_chapter".to_string(),
                    arguments: format!(r#"{{"ch":{i}}}"#),
                },
            }]),
            tool_call_id: None,
            name: None,
        });
        req.messages
            .push(Message::tool_result(format!("call_{i}"), big.clone()));
    }
    let before = req.messages.len();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    maybe_compact(&mut req, &EventTx(tx), false);

    assert!(
        req.messages.len() < before,
        "old tool rounds were compacted"
    );
    assert_eq!(req.messages[0].role, Role::System);
    assert_eq!(req.messages[1].role, Role::User);
    assert!(
        req.messages[1]
            .content
            .as_deref()
            .is_some_and(|c| c.contains("compacted"))
    );
    assert_eq!(
        req.messages[2].role,
        Role::Assistant,
        "tail starts at a complete assistant/tool round"
    );
    assert!(
        rx.try_recv()
            .is_ok_and(|ev| matches!(ev, AppEvent::Log { .. }))
    );
}

#[test]
fn approval_mode_cycles_and_gates() {
    let i = RefineInteract::default();
    assert_eq!(i.mode(), ApprovalMode::Auto);
    assert_eq!(i.cycle_mode(), ApprovalMode::Always);
    assert_eq!(i.cycle_mode(), ApprovalMode::Ask);
    assert_eq!(i.cycle_mode(), ApprovalMode::Auto);
    assert_eq!(ApprovalMode::Always.cycled(), ApprovalMode::Ask);
}

#[tokio::test]
async fn interact_channel_round_trips() {
    let i = RefineInteract::default();
    let (id, rx) = i.open();
    assert_eq!(id, 0, "ids start at 0");
    let (id2, _rx2) = i.open();
    assert_eq!(id2, 1, "ids increment");
    i.resolve(id, "yes".to_string());
    assert_eq!(rx.await.unwrap(), "yes");
    i.resolve(999, "x".to_string());
}

#[test]
fn approval_preview_builds_diff_for_edits() {
    let (summary, diff) =
        approval_preview("edit_chapter", r#"{"ch":3,"old":"foo","new":"bar"}"#).unwrap();
    assert!(summary.contains("chapter 3"));
    assert!(diff.contains("- foo") && diff.contains("+ bar"));
    assert!(approval_preview("read_chapter", r#"{"ch":1}"#).is_none());
    assert!(
        approval_preview(
            "replace_across_project",
            r#"{"find":"a","replace":"b","dry_run":true}"#
        )
        .is_none()
    );
}

#[tokio::test]
async fn task_tool_blocked_without_agent_wiring() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tools = RefineTools::new(std::path::PathBuf::from("/tmp"), 1, EventTx(tx));
    let out = tools
        .execute("task", r#"{"description":"do something big"}"#)
        .await
        .unwrap();
    assert!(out.contains("\"ok\":false"));
    assert!(out.contains("sub-agent") || out.contains("nested"));
}

/// A client that parks before answering, so a test can watch a child while
/// it is genuinely mid-flight instead of racing its completion.
struct GatedClient {
    gate: Arc<tokio::sync::Semaphore>,
    responses: Mutex<VecDeque<crate::llm::ChatResponse>>,
}

impl GatedClient {
    fn new(responses: Vec<crate::llm::ChatResponse>) -> (Arc<Self>, Arc<tokio::sync::Semaphore>) {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        (
            Arc::new(Self {
                gate: gate.clone(),
                responses: Mutex::new(VecDeque::from(responses)),
            }),
            gate,
        )
    }
}

#[async_trait]
impl LlmClient for GatedClient {
    async fn chat(&self, _req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        let permit = self.gate.acquire().await.map_err(|_| LlmError::Canceled)?;
        permit.forget();
        let next = self.responses.lock().unwrap().pop_front();
        Ok(next.unwrap_or_else(|| stop_turn("done")))
    }
}

fn gated_tools(root: &std::path::Path, client: Arc<dyn LlmClient>) -> RefineTools {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    RefineTools::with_agent(
        root.to_path_buf(),
        1,
        EventTx(tx),
        client,
        crate::model::AgentModel::openrouter("m"),
        RefineInteract::default(),
    )
}

/// Give a spawned child a moment to reach its first await point.
async fn settle() {
    for _ in 0..40 {
        tokio::task::yield_now().await;
    }
}

/// Real time, not just yields: a cancel reaches a parked call through
/// `CANCEL_POLL`, which yielding alone never advances past.
async fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..300 {
        if done() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    done()
}

#[tokio::test]
async fn a_background_task_returns_before_the_child_finishes() {
    let root = temp_root("bgtask");
    let (client, gate) = GatedClient::new(vec![stop_turn("swept ch1")]);
    let tools = gated_tools(&root, client);

    let out = tools
        .execute("task", r#"{"description":"sweep ch1","background":true}"#)
        .await
        .unwrap();
    // The tool answered with an id while the child is still parked.
    assert!(out.contains(r#""status":"running""#), "{out}");
    assert!(out.contains(r#""background":true"#), "{out}");
    settle().await;
    assert_eq!(tools.registry.live(), 1);

    // A snapshot must not block, and must not claim a report it has not got.
    let snap = tools
        .execute("subagent_output", r#"{"ids":["direct"],"timeout_ms":0}"#)
        .await
        .unwrap();
    assert!(snap.contains(r#""status":"running""#), "{snap}");

    gate.add_permits(1);
    let done = tools
        .execute("subagent_output", r#"{"ids":["direct"],"timeout_ms":5000}"#)
        .await
        .unwrap();
    assert!(done.contains("swept ch1"), "{done}");
    assert_eq!(tools.registry.live(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// Records what each request carried, so a test can see what the child was
/// actually told rather than only that a tool returned true.
struct RecordingClient {
    gate: Arc<tokio::sync::Semaphore>,
    responses: Mutex<VecDeque<crate::llm::ChatResponse>>,
    seen: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl LlmClient for RecordingClient {
    async fn chat(&self, req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        let permit = self.gate.acquire().await.map_err(|_| LlmError::Canceled)?;
        permit.forget();
        self.seen.lock().unwrap().push(
            req.messages
                .iter()
                .filter(|m| m.role == Role::User)
                .filter_map(|m| m.content.clone())
                .collect(),
        );
        let next = self.responses.lock().unwrap().pop_front();
        Ok(next.unwrap_or_else(|| stop_turn("done")))
    }
}

#[tokio::test]
async fn a_steer_message_reaches_a_running_child() {
    let root = temp_root("bgsteer");
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let client = Arc::new(RecordingClient {
        gate: gate.clone(),
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn("read_chapter", r#"{"ch":1}"#),
            stop_turn("done"),
        ])),
        seen: Mutex::new(Vec::new()),
    });
    let tools = gated_tools(&root, client.clone());
    tools
        .execute("task", r#"{"description":"sweep","background":true}"#)
        .await
        .unwrap();
    settle().await;

    // Sent while the child is parked in its first call.
    let out = tools
        .execute(
            "message_subagent",
            r#"{"id":"direct","message":"also check chapter 4","delivery":"steer"}"#,
        )
        .await
        .unwrap();
    assert!(out.contains(r#""ok":true"#), "{out}");

    gate.add_permits(2);
    assert!(wait_until(|| tools.registry.live() == 0).await);

    let seen = client.seen.lock().unwrap().clone();
    assert!(
        seen.len() >= 2,
        "the child should have had a second round: {seen:?}"
    );
    assert!(
        !seen[0].iter().any(|m| m.contains("chapter 4")),
        "the first round was already in flight: {:?}",
        seen[0]
    );
    assert!(
        seen[1]
            .iter()
            .any(|m| m.contains("Message from the parent agent")
                && m.contains("also check chapter 4")),
        "the second round should carry it, labelled: {:?}",
        seen[1]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn switching_session_cancels_every_background_child() {
    let root = temp_root("bgswitch");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let registry = SubagentRegistry::default();
    // Two runs, as if two background children were already going.
    let a = registry.register("call_a");
    let b = registry.register("call_b");

    let (ctrl_tx, ctrl_rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = RefineCtx {
        client: Arc::new(ScriptedClient {
            responses: Mutex::new(VecDeque::new()),
        }),
        root: root.clone(),
        default_vol: 1,
        model: crate::model::AgentModel::openrouter("m"),
        target_language: crate::model::TargetLanguage::Thai,
        tx: EventTx(tx),
        cancel: Arc::new(AtomicBool::new(false)),
        session_id: "one".to_string(),
        interact: RefineInteract::default(),
        steering: empty_steering(),
        registry: registry.clone(),
    };
    let agent = tokio::spawn(run_refine_agent(ctx, ctrl_rx));

    ctrl_tx
        .send(RefineControl::SwitchSession("two".to_string()))
        .unwrap();
    assert!(
        wait_until(|| a.cancel.load(Ordering::Relaxed) && b.cancel.load(Ordering::Relaxed)).await,
        "leaving a session must not leave its children running"
    );

    ctrl_tx.send(RefineControl::Shutdown).unwrap();
    let _ = agent.await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn collecting_an_id_that_was_never_started_says_so() {
    let root = temp_root("bgunknown");
    let (client, _gate) = GatedClient::new(vec![]);
    let tools = gated_tools(&root, client);
    let out = tools
        .execute("subagent_output", r#"{"ids":["nope"],"timeout_ms":0}"#)
        .await
        .unwrap();
    assert!(out.contains(r#""status":"unknown""#), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn cancelling_one_child_leaves_its_sibling_running() {
    let root = temp_root("bgcancel");
    let (client, gate) = GatedClient::new(vec![]);
    let tools = gated_tools(&root, client);

    for (id, desc) in [("call_a", "sweep ch1"), ("call_b", "sweep ch2")] {
        let call = ToolCall {
            id: id.to_string(),
            kind: "function".to_string(),
            function: crate::llm::FunctionCall {
                name: "task".to_string(),
                arguments: format!(r#"{{"description":"{desc}","background":true}}"#),
            },
        };
        tools.execute_call(&call).await.unwrap();
    }
    settle().await;
    assert_eq!(tools.registry.live(), 2);

    let out = tools
        .execute("cancel_subagent", r#"{"id":"call_a"}"#)
        .await
        .unwrap();
    assert!(out.contains("resume_subagent"), "{out}");

    // Neither child is let past its gate: cancelling abandons the call in
    // flight, so the cancelled one stops and the sibling stays parked.
    assert!(
        wait_until(|| tools.registry.live() == 1).await,
        "the cancel never reached the child"
    );
    assert_eq!(tools.registry.live(), 1, "the sibling was cancelled too");
    drop(gate);

    let snap = tools
        .execute(
            "subagent_output",
            r#"{"ids":["call_a","call_b"],"timeout_ms":0}"#,
        )
        .await
        .unwrap();
    assert!(snap.contains("cancelled"), "{snap}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn cancelling_a_child_keeps_a_resumable_checkpoint() {
    let root = temp_root("bgckpt");
    let (client, gate) = GatedClient::new(vec![]);
    let tools = gated_tools(&root, client);
    tools
        .execute("task", r#"{"description":"long sweep","background":true}"#)
        .await
        .unwrap();
    settle().await;
    tools
        .execute("cancel_subagent", r#"{"id":"direct"}"#)
        .await
        .unwrap();
    assert!(wait_until(|| tools.registry.live() == 0).await);
    drop(gate);
    let saved = crate::workspace::refine_session::list_subagents(&root);
    assert!(
        saved.iter().any(|c| c.task == "long sweep"),
        "nothing left to resume: {saved:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn spawning_past_the_live_cap_is_refused_not_queued() {
    let root = temp_root("bgcap");
    let (client, _gate) = GatedClient::new(vec![]);
    let tools = gated_tools(&root, client);

    for n in 0..MAX_LIVE_SUBAGENTS {
        let call = ToolCall {
            id: format!("call_{n}"),
            kind: "function".to_string(),
            function: crate::llm::FunctionCall {
                name: "task".to_string(),
                arguments: r#"{"description":"work","background":true}"#.to_string(),
            },
        };
        let out = tools.execute_call(&call).await.unwrap();
        assert!(out.contains(r#""status":"running""#), "{n}: {out}");
    }
    settle().await;
    let out = tools
        .execute(
            "task",
            r#"{"description":"one too many","background":true}"#,
        )
        .await
        .unwrap();
    assert!(out.contains(r#""ok":false"#), "{out}");
    assert!(out.contains("subagent_output"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_message_to_a_running_child_is_taken_and_a_finished_one_is_not() {
    let root = temp_root("bgmsg");
    let (client, gate) = GatedClient::new(vec![stop_turn("done")]);
    let tools = gated_tools(&root, client);
    tools
        .execute("task", r#"{"description":"sweep","background":true}"#)
        .await
        .unwrap();
    settle().await;

    let out = tools
        .execute(
            "message_subagent",
            r#"{"id":"direct","message":"also check chapter 4","delivery":"steer"}"#,
        )
        .await
        .unwrap();
    assert!(out.contains(r#""ok":true"#), "{out}");

    gate.add_permits(4);
    assert!(wait_until(|| tools.registry.live() == 0).await);
    let out = tools
        .execute(
            "message_subagent",
            r#"{"id":"direct","message":"too late"}"#,
        )
        .await
        .unwrap();
    assert!(out.contains(r#""ok":false"#), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn the_top_level_agent_has_no_parent_to_message() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tools = RefineTools::new(std::path::PathBuf::from("/tmp"), 1, EventTx(tx));
    let out = tools
        .execute("message_subagent", r#"{"id":"parent","message":"hi"}"#)
        .await
        .unwrap();
    assert!(out.contains(r#""ok":false"#), "{out}");
    assert!(out.contains("top-level"), "{out}");
}

#[tokio::test]
async fn a_child_of_the_root_agent_reports_upward_through_steering() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let steering = empty_steering();
    let tools = RefineTools::with_agent(
        std::path::PathBuf::from("/tmp"),
        1,
        EventTx(tx),
        Arc::new(ScriptedClient {
            responses: Mutex::new(VecDeque::new()),
        }),
        crate::model::AgentModel::openrouter("m"),
        RefineInteract::default(),
    )
    .sharing(SubagentRegistry::default(), steering.clone())
    .child("call_1".to_string(), SubagentRole::Explore);

    let out = tools
        .execute(
            "message_subagent",
            r#"{"id":"parent","message":"chapter 3 is already clean"}"#,
        )
        .await
        .unwrap();
    assert!(out.contains(r#""ok":true"#), "{out}");
    let queued = steering.lock().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].from.as_deref(), Some("call_1"));
}

#[tokio::test]
async fn an_explore_subagent_cannot_edit_a_chapter() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let child = RefineTools::new(std::path::PathBuf::from("/tmp"), 1, EventTx(tx))
        .child("call_1".to_string(), SubagentRole::Explore);

    // Refused on the way in, not merely absent from the advertised list:
    // the gate has to hold for a name the model invented.
    for tool in [
        "edit_chapter",
        "multi_edit_chapter",
        "upsert_character",
        "task",
    ] {
        let out = child.execute(tool, "{}").await.unwrap();
        assert!(
            out.contains("\"ok\":false"),
            "{tool} was not refused: {out}"
        );
        assert!(
            out.contains("explore"),
            "{tool} refusal does not name the role: {out}"
        );
    }
    // And reading still works, or the role would be useless.
    let out = child.execute("list_volumes", "{}").await.unwrap();
    assert!(!out.contains("not available to a `explore`"), "{out}");
}

#[tokio::test]
async fn an_explore_subagent_cannot_delegate_its_way_around_the_gate() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let root = RefineTools::new(std::path::PathBuf::from("/tmp"), 1, EventTx(tx));
    assert!(!root.child("a".into(), SubagentRole::Explore).can_spawn);
    assert!(!root.child("a".into(), SubagentRole::Editor).can_spawn);
}

#[test]
fn no_compaction_when_under_budget() {
    let mut req = ChatRequest::new("claude-test", vec![Message::system("sys")]);
    req.messages.push(Message::user("hi"));
    req.messages.push(Message::assistant("hello"));
    let before = req.messages.clone();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    maybe_compact(&mut req, &EventTx(tx), false);
    assert_eq!(req.messages.len(), before.len(), "small chat untouched");
}

struct ScriptedClient {
    responses: Mutex<VecDeque<crate::llm::ChatResponse>>,
}

#[async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(&self, _req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        Ok(self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("script exhausted"))
    }
}

fn tool_call_turn(name: &str, args: &str) -> crate::llm::ChatResponse {
    tool_call_turn_many(&[(name, args)])
}

fn tool_call_turn_many(calls: &[(&str, &str)]) -> crate::llm::ChatResponse {
    crate::llm::ChatResponse {
        id: None,
        model: None,
        service_tier: None,
        usage: None,
        choices: vec![Choice {
            index: 0,
            finish_reason: Some("tool_calls".to_string()),
            message: ResponseMessage {
                role: Some("assistant".to_string()),
                content: None,
                tool_calls: Some(
                    calls
                        .iter()
                        .enumerate()
                        .map(|(idx, (name, args))| ToolCall {
                            id: format!("call_{}", idx + 1),
                            kind: "function".to_string(),
                            function: FunctionCall {
                                name: (*name).to_string(),
                                arguments: (*args).to_string(),
                            },
                        })
                        .collect(),
                ),
            },
        }],
    }
}

fn stop_turn(text: &str) -> crate::llm::ChatResponse {
    crate::llm::ChatResponse {
        id: None,
        model: None,
        service_tier: None,
        usage: None,
        choices: vec![Choice {
            index: 0,
            finish_reason: Some("stop".to_string()),
            message: ResponseMessage {
                role: Some("assistant".to_string()),
                content: Some(text.to_string()),
                tool_calls: None,
            },
        }],
    }
}

struct HugeExecutor {
    payload: String,
}

#[async_trait]
impl ToolExecutor for HugeExecutor {
    async fn execute(&self, _name: &str, _arguments_json: &str) -> anyhow::Result<String> {
        Ok(serde_json::to_string(&ToolResult::ok(
            self.payload.clone(),
        ))?)
    }
}

struct ConcurrentExecutor {
    active: AtomicUsize,
    max_seen: AtomicUsize,
}

impl ConcurrentExecutor {
    fn new() -> Self {
        Self {
            active: AtomicUsize::new(0),
            max_seen: AtomicUsize::new(0),
        }
    }

    fn max_seen(&self) -> usize {
        self.max_seen.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl ToolExecutor for ConcurrentExecutor {
    async fn execute_call(&self, call: &ToolCall) -> anyhow::Result<String> {
        let active = self.active.fetch_add(1, Ordering::Relaxed) + 1;
        self.max_seen.fetch_max(active, Ordering::Relaxed);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        self.active.fetch_sub(1, Ordering::Relaxed);
        Ok(serde_json::to_string(&ToolResult::ok(format!(
            "finished {}",
            call.id
        )))?)
    }

    async fn execute(&self, _name: &str, _arguments_json: &str) -> anyhow::Result<String> {
        unreachable!("tests call execute_call")
    }
}

struct RateLimitedAfterToolClient {
    calls: AtomicUsize,
    seen_lengths: Mutex<Vec<usize>>,
}

impl RateLimitedAfterToolClient {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            seen_lengths: Mutex::new(Vec::new()),
        }
    }

    fn seen_lengths(&self) -> Vec<usize> {
        self.seen_lengths.lock().unwrap().clone()
    }
}

#[async_trait]
impl LlmClient for RateLimitedAfterToolClient {
    async fn chat(&self, req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        self.seen_lengths.lock().unwrap().push(req.messages.len());
        match self.calls.fetch_add(1, Ordering::Relaxed) {
            0 => Ok(tool_call_turn("read_chapter", r#"{"ch":1}"#)),
            1 => Err(LlmError::RateLimited {
                retry_after: 0,
                message: "usage limit reached".to_string(),
                limit_source: None,
                reset_after_secs: None,
            }),
            _ => Ok(stop_turn("continued after retry")),
        }
    }
}

struct FailingAfterToolClient {
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for FailingAfterToolClient {
    async fn chat(&self, _req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        match self.calls.fetch_add(1, Ordering::Relaxed) {
            0 => Ok(tool_call_turn("read_chapter", r#"{"ch":1}"#)),
            _ => Err(LlmError::Api {
                status: 500,
                message: "provider unavailable".to_string(),
            }),
        }
    }
}

fn empty_steering() -> Arc<Mutex<VecDeque<UserTurn>>> {
    Arc::new(Mutex::new(VecDeque::new()))
}

fn test_runtime<'a>(
    tx: &'a EventTx,
    cancel: &'a AtomicBool,
    interact: &'a RefineInteract,
    steering: &'a Arc<Mutex<VecDeque<UserTurn>>>,
) -> RefineTurnRuntime<'a> {
    RefineTurnRuntime {
        tx,
        registry: test_registry(),
        cancel,
        default_vol: 1,
        interact,
        steering,
    }
}

/// Leaked deliberately: the runtime borrows it for the length of a test,
/// and one registry per test is cheaper than threading a lifetime through
/// every call site.
fn test_registry() -> &'static SubagentRegistry {
    Box::leak(Box::new(SubagentRegistry::default()))
}

#[tokio::test]
async fn refine_turn_streams_executes_tool_and_finishes() {
    let root = temp_root("turn");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn(
                "upsert_character",
                r#"{"jp_name":"勇","translated_name":"ยู"}"#,
            ),
            stop_turn("เพิ่มตัวละครเรียบร้อย"),
        ])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("add a character"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    let (mut saw_tool, mut saw_done, mut saw_delta) = (false, false, false);
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::RefineToolInvoked { tool, .. } => {
                saw_tool = true;
                assert_eq!(tool, "upsert_character");
            }
            AppEvent::RefineMessageDone => saw_done = true,
            AppEvent::RefineDelta { .. } => saw_delta = true,
            _ => {}
        }
    }
    assert!(saw_tool, "the tool call was surfaced");
    assert!(saw_delta, "the final assistant text streamed");
    assert!(saw_done, "the turn finished");

    let ws = Workspace::new(root.clone(), 1);
    assert!(
        characters::load(&ws)
            .iter()
            .any(|c| c.translated_name == "ยู"),
        "the tool mutated the workspace"
    );
    assert!(req.messages.len() >= 4);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_runs_batched_tasks_in_parallel() {
    let _env = REFINE_PARALLELISM_ENV_LOCK.lock().await;
    unsafe {
        std::env::set_var("HONYA_REFINE_PARALLELISM", "2");
    }

    let root = temp_root("paralleltasks");
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn_many(&[
                ("task", r#"{"description":"audit chapter 1"}"#),
                ("task", r#"{"description":"audit chapter 2"}"#),
            ]),
            stop_turn("done"),
        ])),
    };
    let tools = ConcurrentExecutor::new();
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("audit two chapters"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    assert!(
        tools.max_seen() >= 2,
        "batched task calls should execute concurrently"
    );
    let tool_ids: Vec<_> = req
        .messages
        .iter()
        .filter(|m| m.role == Role::Tool)
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    assert_eq!(tool_ids, vec!["call_1", "call_2"]);
    drop(rx);

    unsafe {
        std::env::remove_var("HONYA_REFINE_PARALLELISM");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn subagent_tool_loop_auto_compacts_large_tool_history() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn("read_chapter", r#"{"ch":1}"#),
            tool_call_turn("read_chapter", r#"{"ch":2}"#),
            tool_call_turn("read_chapter", r#"{"ch":3}"#),
            tool_call_turn("read_chapter", r#"{"ch":4}"#),
            stop_turn("done"),
        ])),
    };
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let executor = HugeExecutor {
        payload: "x".repeat(180_000),
    };

    let outcome = run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 0, ""),
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 4);
    let mut saw_compaction = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, AppEvent::RefineContextCompacted { .. }) {
            saw_compaction = true;
        }
    }
    assert!(
        saw_compaction,
        "sub-agent loop compacts growing tool history"
    );
}

#[tokio::test]
async fn subagent_tool_loop_finalizes_when_tool_budget_is_reached() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn("read_chapter", r#"{"ch":1}"#),
            tool_call_turn("read_chapter", r#"{"ch":1,"offset":400}"#),
            stop_turn("completed the inspected edits; remaining work should be split"),
        ])),
    };
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("fix a long review-needed chapter"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let executor = HugeExecutor {
        payload: "ok".to_string(),
    };

    let outcome = run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(2, 0, ""),
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 2);
    let report = outcome.response.choices[0]
        .message
        .content
        .as_deref()
        .unwrap_or_default();
    assert!(report.contains("completed the inspected edits"));
    let mut saw_budget_log = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::Log { level, msg } = ev
            && level == LogLevel::Warn
            && msg.contains("reached 2 tool rounds")
        {
            saw_budget_log = true;
        }
    }
    assert!(saw_budget_log, "budget finalization should be logged");
}

#[tokio::test]
async fn subagent_loop_emits_terminal_status_on_completion() {
    let root = temp_root("terminalstatus");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = Arc::new(ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![stop_turn("all done")])),
    });
    let tools = RefineTools::with_agent(
        root.clone(),
        1,
        etx,
        client,
        crate::model::AgentModel::openrouter("subagent-test"),
        RefineInteract::default(),
    );

    let out = tools
        .execute_call(&ToolCall {
            id: "call_1".to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: "task".to_string(),
                arguments: r#"{"description":"quick audit"}"#.to_string(),
            },
        })
        .await
        .unwrap();
    let result: ToolResult = serde_json::from_str(&out).unwrap();
    assert!(result.ok, "{result:?}");

    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|ev| match ev {
            AppEvent::RefineSubagentFinished { id, status, .. } => Some((id, status)),
            _ => None,
        })
        .collect();
    assert!(
        events
            .iter()
            .any(|(id, status)| id == "call_1" && *status == RefineSubagentStatus::Succeeded),
        "sub-agent should report Succeeded when its loop finishes: {events:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn subagent_tool_loop_retries_empty_final_report() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            stop_turn(""),
            stop_turn("completed the audit"),
        ])),
    };
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let executor = HugeExecutor {
        payload: "ok".to_string(),
    };

    let outcome = run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 0, ""),
    )
    .await
    .unwrap();

    let report = outcome.response.choices[0]
        .message
        .content
        .as_deref()
        .unwrap_or_default();
    assert!(report.contains("completed the audit"));
}

#[tokio::test]
async fn parallel_subagents_mark_done_without_waiting_for_siblings() {
    let _env = REFINE_PARALLELISM_ENV_LOCK.lock().await;
    unsafe {
        std::env::set_var("HONYA_REFINE_PARALLELISM", "2");
    }

    struct TaskScriptedClient {
        slow_rounds: AtomicUsize,
    }

    fn task_text(req: &ChatRequest) -> &str {
        req.messages
            .iter()
            .filter(|m| m.role == Role::User)
            .filter_map(|m| m.content.as_deref())
            .next_back()
            .unwrap_or("")
    }

    #[async_trait]
    impl LlmClient for TaskScriptedClient {
        async fn chat(&self, req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
            let task = task_text(req);
            if task.contains("fast audit") {
                return Ok(stop_turn("fast done"));
            }
            if task.contains("slow audit") {
                match self.slow_rounds.fetch_add(1, Ordering::Relaxed) {
                    0 => Ok(tool_call_turn("read_chapter", r#"{"ch":1}"#)),
                    _ => Ok(stop_turn("slow done")),
                }
            } else {
                panic!("unexpected sub-agent task: {task}");
            }
        }
    }

    let root = temp_root("parallelsubagents");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = Arc::new(TaskScriptedClient {
        slow_rounds: AtomicUsize::new(0),
    });
    let tools = RefineTools::with_agent(
        root.clone(),
        1,
        etx,
        client,
        crate::model::AgentModel::openrouter("subagent-test"),
        RefineInteract::default(),
    );
    let calls = [
        ToolCall {
            id: "call_1".to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: "task".to_string(),
                arguments: r#"{"description":"fast audit"}"#.to_string(),
            },
        },
        ToolCall {
            id: "call_2".to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: "task".to_string(),
                arguments: r#"{"description":"slow audit"}"#.to_string(),
            },
        },
    ];

    execute_tool_calls_parallel(&tools, &calls).await;

    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|ev| match ev {
            AppEvent::RefineSubagentFinished {
                id,
                status,
                summary,
            } => Some((id, status, summary)),
            _ => None,
        })
        .collect();
    let call_1_done = events
        .iter()
        .position(|(id, status, _)| id == "call_1" && *status == RefineSubagentStatus::Succeeded);
    let call_2_done = events
        .iter()
        .position(|(id, status, _)| id == "call_2" && *status == RefineSubagentStatus::Succeeded);
    assert!(
        call_1_done.is_some() && call_2_done.is_some(),
        "both sub-agents should finish: {events:?}"
    );
    assert!(
        call_1_done.unwrap() < call_2_done.unwrap(),
        "the fast sub-agent should report done before its slower sibling: {events:?}"
    );

    unsafe {
        std::env::remove_var("HONYA_REFINE_PARALLELISM");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn subagent_tool_loop_retries_rate_limit_without_losing_context() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = RateLimitedAfterToolClient::new();
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let executor = HugeExecutor {
        payload: "ok".to_string(),
    };

    let outcome = run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 1, "call_1"),
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 1);
    assert_eq!(
        client.seen_lengths(),
        vec![2, 4, 4],
        "rate-limit retry must resend the same sub-agent context, including tool results"
    );
    let mut saw_rate_limit_activity = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefineSubagentActivity { activity, .. } = ev
            && activity.contains("rate limited")
        {
            saw_rate_limit_activity = true;
        }
    }
    assert!(
        saw_rate_limit_activity,
        "sub-agent panel reports the retry instead of showing a hard failure"
    );
}

#[tokio::test]
async fn subagent_checkpoint_resumes_after_interrupted_tool_loop() {
    let root = temp_root("resumecheckpoint");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = FailingAfterToolClient {
        calls: AtomicUsize::new(0),
    };
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let checkpoint = SubagentCheckpointState::for_request(
        root.clone(),
        "call_1".to_string(),
        SubagentSpec {
            task: "audit the volume".to_string(),
            scope: None,
            role: SubagentRole::General,
            depth: 1,
        },
        &req,
        SUBAGENT_MAX_TOOL_ROUNDS,
    );
    let executor = HugeExecutor {
        payload: "ok".to_string(),
    };

    let err = match run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 1, "call_1").checkpoint(checkpoint),
    )
    .await
    {
        Ok(_) => panic!("interrupted sub-agent should fail before resume"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("provider unavailable"));

    let saved = crate::workspace::refine_session::load_subagent(&root, "call_1")
        .expect("interrupted sub-agent checkpoint remains on disk");
    assert_eq!(saved.messages.len(), 4);
    assert_eq!(saved.tool_call_count, 1);

    let resume_client: Arc<dyn LlmClient> = Arc::new(ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![stop_turn("resumed and done")])),
    });
    let tools = RefineTools::with_agent(
        root.clone(),
        1,
        etx.clone(),
        resume_client,
        crate::model::AgentModel::openrouter("subagent-test"),
        RefineInteract::default(),
    );
    let out = tools
        .execute_call(&ToolCall {
            id: "resume_call".to_string(),
            kind: "function".to_string(),
            function: FunctionCall {
                name: "resume_subagent".to_string(),
                arguments: r#"{"id":"call_1"}"#.to_string(),
            },
        })
        .await
        .unwrap();
    let result: ToolResult = serde_json::from_str(&out).unwrap();
    assert!(result.ok, "{result:?}");
    assert!(
        result.message.contains("resumed and done"),
        "{}",
        result.message
    );
    assert!(
        crate::workspace::refine_session::load_subagent(&root, "call_1").is_none(),
        "completed resume removes the checkpoint"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn subagent_tool_loop_runs_batched_tasks_in_parallel() {
    let _env = REFINE_PARALLELISM_ENV_LOCK.lock().await;
    unsafe {
        std::env::set_var("HONYA_REFINE_PARALLELISM", "2");
    }

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn_many(&[
                ("task", r#"{"description":"nested audit 1"}"#),
                ("task", r#"{"description":"nested audit 2"}"#),
            ]),
            stop_turn("done"),
        ])),
    };
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let executor = ConcurrentExecutor::new();

    let outcome = run_compacting_tool_loop(
        &client,
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 1, "root_call"),
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 2);
    assert!(
        executor.max_seen() >= 2,
        "sub-agent task batches should execute concurrently"
    );

    unsafe {
        std::env::remove_var("HONYA_REFINE_PARALLELISM");
    }
}

#[tokio::test]
async fn subagent_tool_loop_namespaces_nested_task_events() {
    let root = temp_root("nestedtask");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client: Arc<dyn LlmClient> = Arc::new(ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn("task", r#"{"description":"nested audit"}"#),
            stop_turn("nested done"),
            stop_turn("parent done"),
        ])),
    });
    let mut req = ChatRequest::new(
        "subagent-test",
        vec![
            Message::system(
                SubagentRole::General.system_prompt(crate::model::TargetLanguage::Thai),
            ),
            Message::user("audit the volume"),
        ],
    );
    req.tools = Some(refine_tools_vec());
    let tools = RefineTools::with_agent(
        root.clone(),
        1,
        etx.clone(),
        client.clone(),
        crate::model::AgentModel::openrouter("m"),
        RefineInteract::default(),
    );
    let executor = tools.child("root_call".to_string(), SubagentRole::General);

    let outcome = run_compacting_tool_loop(
        client.as_ref(),
        req,
        &executor,
        &etx,
        SubagentLoopOptions::new(8, 1, "root_call"),
    )
    .await
    .unwrap();

    assert_eq!(outcome.tool_calls, 1);
    let mut started = Vec::new();
    let mut finished = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::RefineSubagentStarted {
                id, depth, title, ..
            } => started.push((id, depth, title)),
            AppEvent::RefineSubagentFinished {
                id,
                status,
                summary,
            } => finished.push((id, status, summary)),
            _ => {}
        }
    }
    assert!(
        started.iter().any(|(id, depth, title)| {
            id == "root_call/call_1" && *depth == 1 && title.contains("nested audit")
        }),
        "nested task start should be namespaced under the parent path: {started:?}"
    );
    assert!(
        finished.iter().any(|(id, status, summary)| {
            id == "root_call/call_1"
                && *status == RefineSubagentStatus::Succeeded
                && summary.contains("sub-agent finished")
        }),
        "nested task completion should close the same namespaced row: {finished:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_synthesizes_summary_after_tool_only_stop() {
    let root = temp_root("fallback");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn(
                "upsert_character",
                r#"{"jp_name":"勇","translated_name":"ยู"}"#,
            ),
            stop_turn(""),
        ])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("add a character"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    let mut summary = String::new();
    let mut saw_done = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::RefineDelta { delta } => summary.push_str(&delta),
            AppEvent::RefineMessageDone => saw_done = true,
            _ => {}
        }
    }
    assert!(summary.contains("Done. Summary"), "{summary}");
    assert!(summary.contains("upsert character"), "{summary}");
    assert!(saw_done, "fallback still finishes the turn");
    assert!(
        req.messages
            .last()
            .and_then(|m| m.content.as_deref())
            .is_some_and(|c| c.contains("Done. Summary")),
        "fallback summary is persisted in chat history"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_clears_fully_completed_plan_on_final_stop() {
    let root = temp_root("planclearturn");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn(
                "update_plan",
                r#"{"steps":[{"step":"read chapter","status":"completed"},{"step":"apply edit","status":"completed"}]}"#,
            ),
            stop_turn("done"),
        ])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("finish a task"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    let mut plan_lengths = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefinePlanUpdated { steps } = ev {
            plan_lengths.push(steps.len());
        }
    }
    assert_eq!(plan_lengths, vec![2, 0]);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_respects_cancel() {
    let root = temp_root("cancel");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![stop_turn("unused")])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    let cancel = AtomicBool::new(true); // pre-cancelled
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;
    let mut saw_done = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, AppEvent::RefineMessageDone) {
            saw_done = true;
        }
    }
    assert!(saw_done, "a cancelled turn still emits MessageDone");
    let _ = std::fs::remove_dir_all(&root);
}

struct BlockingTaskClient {
    calls: AtomicUsize,
    subagent_started: tokio::sync::Notify,
}

#[async_trait]
impl LlmClient for BlockingTaskClient {
    async fn chat(&self, _req: &ChatRequest) -> LlmResult<crate::llm::ChatResponse> {
        if self.calls.fetch_add(1, Ordering::Relaxed) == 0 {
            return Ok(tool_call_turn(
                "task",
                r#"{"description":"audit the whole volume"}"#,
            ));
        }
        self.subagent_started.notify_waiters();
        std::future::pending().await
    }
}

#[tokio::test]
async fn refine_turn_cancel_unblocks_long_running_task_tool() {
    let root = temp_root("canceltask");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = Arc::new(BlockingTaskClient {
        calls: AtomicUsize::new(0),
        subagent_started: tokio::sync::Notify::new(),
    });
    let tools = RefineTools::with_agent(
        root.clone(),
        1,
        etx.clone(),
        client.clone(),
        crate::model::AgentModel::openrouter("m"),
        RefineInteract::default(),
    );
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("do a long task"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = empty_steering();
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    {
        let turn = run_refine_turn(client.as_ref(), &mut req, &tools, &runtime);
        tokio::pin!(turn);
        tokio::select! {
            _ = client.subagent_started.notified() => {}
            _ = &mut turn => panic!("turn finished before sub-agent blocked"),
        }

        cancel.store(true, Ordering::Relaxed);
        tokio::time::timeout(std::time::Duration::from_millis(300), &mut turn)
            .await
            .expect("cancel must unblock a long-running task tool");
    }

    let mut saw_done = false;
    let mut saw_start = false;
    let mut activities = Vec::new();
    let mut finals = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AppEvent::RefineMessageDone => saw_done = true,
            AppEvent::RefineSubagentStarted { .. } => saw_start = true,
            AppEvent::RefineSubagentActivity { activity, .. } => activities.push(activity),
            AppEvent::RefineSubagentFinished { status, .. } => finals.push(status),
            _ => {}
        }
    }
    assert!(saw_done, "cancelled long task still emits MessageDone");
    assert!(saw_start, "UI is told the sub-agent started");
    assert!(
        activities.iter().any(|s| s == "thinking"),
        "UI sees the sub-agent's current activity: {activities:?}"
    );
    assert_eq!(
        finals,
        vec![RefineSubagentStatus::Canceled],
        "UI sees exactly one ending, and it is a cancellation"
    );
    let tool_result = req
        .messages
        .iter()
        .find(|m| m.role == Role::Tool)
        .expect("cancelled tool call is closed with a tool result");
    assert!(
        tool_result
            .content
            .as_deref()
            .is_some_and(|c| c.contains("was cancelled by the user")),
        "tool result records the cancellation"
    );
    let checkpoints = crate::workspace::refine_session::list_subagents(&root);
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0].id, "call_1");
    let saved = crate::workspace::refine_session::load_subagent(&root, "call_1").unwrap();
    assert_eq!(
        saved.messages.len(),
        2,
        "user cancellation leaves the sub-agent's current context resumable"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_adds_queued_steering_after_tool_batch() {
    let root = temp_root("steeraftertool");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            tool_call_turn("read_meta", r#"{"kind":"project"}"#),
            stop_turn("checked style too"),
        ])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("read project"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = Arc::new(Mutex::new(VecDeque::from(vec![UserTurn {
        text: "also check @style".to_string(),
        from: None,
    }])));
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    let tool_idx = req
        .messages
        .iter()
        .position(|m| m.role == Role::Tool)
        .expect("tool result persisted");
    let steering_idx = req
        .messages
        .iter()
        .position(|m| {
            m.role == Role::User
                && m.content
                    .as_deref()
                    .is_some_and(|c| c.contains("also check @style"))
        })
        .expect("queued steering persisted as a user message");
    assert!(
        steering_idx > tool_idx,
        "steering is injected after the current tool batch"
    );
    let steering_msg = req.messages[steering_idx].content.as_deref().unwrap();
    assert!(steering_msg.contains("[Mid-run steering:"));

    let mut saw_steering_event = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefineToolInvoked { tool, summary, .. } = ev
            && tool == "steering"
        {
            saw_steering_event = true;
            assert!(summary.contains("1 queued"));
        }
    }
    assert!(
        saw_steering_event,
        "the UI is told steering was queued into context"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refine_turn_continues_at_stop_when_steering_is_queued() {
    let root = temp_root("steeratstop");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let client = ScriptedClient {
        responses: Mutex::new(VecDeque::from(vec![
            stop_turn("initial answer"),
            stop_turn("after steering"),
        ])),
    };
    let tools = RefineTools::new(root.clone(), 1, etx.clone());
    let mut req = ChatRequest::new("m", vec![Message::system("sys")]);
    req.messages.push(Message::user("start"));
    let cancel = AtomicBool::new(false);
    let interact = RefineInteract::default();
    let steering = Arc::new(Mutex::new(VecDeque::from(vec![UserTurn {
        text: "one more thing".to_string(),
        from: None,
    }])));
    let runtime = test_runtime(&etx, &cancel, &interact, &steering);

    run_refine_turn(&client, &mut req, &tools, &runtime).await;

    let contents: Vec<&str> = req
        .messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .collect();
    assert!(contents.contains(&"initial answer"));
    assert!(
        contents
            .iter()
            .any(|c| c.contains("one more thing") && c.contains("[Mid-run steering:"))
    );
    assert!(contents.contains(&"after steering"));

    let done_count = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|ev| matches!(ev, AppEvent::RefineMessageDone))
        .count();
    assert_eq!(done_count, 1);

    let _ = std::fs::remove_dir_all(&root);
}

fn temp_root(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "shoya_refine_{tag}_{}_{}",
        std::process::id(),
        stamp
    ));
    std::fs::create_dir_all(&base).unwrap();
    base
}

#[tokio::test]
async fn refine_accepts_legacy_target_field_arguments() {
    let root = temp_root("legacy_target_args");
    let ws = Workspace::new(root.clone(), 1);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let character = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "upsert_character",
        r#"{"jp_name":"勇","thai_name":"ยู","also_called":[{"jp":"兄ちゃん","thai":"พี่"}]}"#,
    )
    .await;
    assert!(character.ok, "{}", character.message);
    let saved_character = characters::load(&ws).pop().unwrap();
    assert_eq!(saved_character.translated_name, "ยู");
    assert_eq!(saved_character.also_called[0].translated_name, "พี่");

    let term = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "upsert_glossary_term",
        r#"{"jp_term":"魔法","thai_term":"เวทมนตร์","forbidden_thai":["มายากล"]}"#,
    )
    .await;
    assert!(term.ok, "{}", term.message);
    let saved_term = glossary::load(&ws).pop().unwrap();
    assert_eq!(saved_term.translated_term, "เวทมนตร์");
    assert_eq!(saved_term.forbidden_translations, ["มายากล"]);

    let synopsis = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "set_synopsis",
        r#"{"raw":"粗筋","thai":"เรื่องย่อ"}"#,
    )
    .await;
    assert!(synopsis.ok, "{}", synopsis.message);

    let example = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "add_style_example",
        r#"{"jp":"彼は笑った。","th":"เขาหัวเราะ"}"#,
    )
    .await;
    assert!(example.ok, "{}", example.message);
    let volume = volume::load(&ws);
    assert_eq!(volume.translated_synopsis, "เรื่องย่อ");
    assert_eq!(volume.style_examples[0].translated_text, "เขาหัวเราะ");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn upsert_character_then_read_lexicon_round_trips() {
    let root = temp_root("char");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "upsert_character",
        r#"{"jp_name":"勇","translated_name":"ยู"}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);

    let r = dispatch_refine_tool(&root, 1, &tx, "read_lexicon", r#"{"kind":"characters"}"#).await;
    assert!(r.ok);
    let chars = r.data.unwrap();
    let arr = chars.get("characters").unwrap().as_array().unwrap();
    assert!(
        arr.iter()
            .any(|c| c.get("translated_name").and_then(|v| v.as_str()) == Some("ยู"))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn replace_chapter_text_archives_and_overwrites() {
    let root = temp_root("replace");
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    translation::append_chunk(&ws, 1, 0, "ข้อความเดิม")
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "replace_chapter_text",
        r#"{"ch":1,"new_text":"ข้อความใหม่"}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);

    let now = translation::read_translated(&ws, 1).await;
    assert!(now.contains("ข้อความใหม่"));
    assert!(!now.contains("ข้อความเดิม"));
    let runs = volume::chapter_runs(&ws, 1);
    assert!(
        runs.iter().any(|r| r.archived.is_some()),
        "prior version archived"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn retranslate_tool_emits_request() {
    let root = temp_root("retrans");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let r = dispatch_refine_tool(
        &root,
        2,
        &etx,
        "retranslate_chapter",
        r#"{"chapters":[3,4]}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    let mut req = None;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefineRequest(r) = ev {
            req = Some(r);
        }
    }
    match req {
        Some(RefineRequest::Retranslate { vol, chapters }) => {
            assert_eq!(vol, 2, "defaults to the active volume");
            assert_eq!(chapters, vec![3, 4]);
        }
        other => panic!("expected a Retranslate request, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn default_refine_model_is_gpt_5_5() {
    assert_eq!(
        crate::model::ModelSet::default().refine.model,
        "openai/gpt-5.5"
    );
}

#[tokio::test]
async fn edit_chapter_replaces_all_when_flagged() {
    let root = temp_root("editall");
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    translation::append_chunk(&ws, 1, 0, "แมวสีดำ และ แมวสีขาว")
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "edit_chapter",
        r#"{"ch":1,"old":"แมว","new":"สุนัข","replace_all":true}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    let now = translation::prose_only(&translation::read_translated(&ws, 1).await);
    assert_eq!(now, "สุนัขสีดำ และ สุนัขสีขาว");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn edit_chapter_clears_review_marker_for_touched_chunk_only() {
    let root = temp_root("editflag");
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    translation::append_chunk_needs_review(&ws, 1, 0, "ร่างเก่า", 3, TargetLanguage::Thai)
        .await
        .unwrap();
    translation::append_chunk_needs_review(&ws, 1, 1, "อีกจุด", 3, TargetLanguage::Thai)
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "edit_chapter",
        r#"{"ch":1,"old":"ร่างเก่า","new":"แก้แล้ว"}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    let now = translation::read_translated(&ws, 1).await;
    assert_eq!(
        translation::review_needed_chunk_indices_in(&now),
        std::collections::BTreeSet::from([1])
    );
    assert_eq!(
        translation::chunk_prose_in(&now, 0).as_deref(),
        Some("แก้แล้ว")
    );
    assert_eq!(
        crate::workspace::scan::derive_status(&ws.vol_dir, 1, crate::model::ChapterKind::Prose),
        crate::model::ChapterStatus::NeedsReview
    );

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "edit_chapter",
        r#"{"ch":1,"old":"อีกจุด","new":"แก้ครบแล้ว"}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    let now = translation::read_translated(&ws, 1).await;
    assert!(translation::review_needed_chunk_indices_in(&now).is_empty());
    assert_eq!(
        crate::workspace::scan::derive_status(&ws.vol_dir, 1, crate::model::ChapterKind::Prose),
        crate::model::ChapterStatus::Done
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn edit_chapter_rejects_ambiguous_match() {
    let root = temp_root("editambig");
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    translation::append_chunk(&ws, 1, 0, "แมว และ แมว")
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "edit_chapter",
        r#"{"ch":1,"old":"แมว","new":"สุนัข"}"#,
    )
    .await;
    assert!(!r.ok, "ambiguous match must be rejected: {}", r.message);
    let now = translation::prose_only(&translation::read_translated(&ws, 1).await);
    assert_eq!(now, "แมว และ แมว");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn update_plan_emits_plan_event() {
    let root = temp_root("plan");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let r = dispatch_refine_tool(
        &root,
        1,
        &etx,
        "update_plan",
        r#"{"steps":[{"step":"read ch1","status":"in_progress"},{"step":"fix term"}]}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    let mut steps = None;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefinePlanUpdated { steps: s } = ev {
            steps = Some(s);
        }
    }
    let steps = steps.expect("a plan event was emitted");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].status, crate::model::PlanStepStatus::InProgress);
    assert_eq!(steps[1].status, crate::model::PlanStepStatus::Pending);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn update_plan_accepts_empty_steps_to_clear() {
    let root = temp_root("planclear");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let etx = EventTx(tx);
    let r = dispatch_refine_tool(&root, 1, &etx, "update_plan", r#"{"steps":[]}"#).await;
    assert!(r.ok, "{}", r.message);
    assert_eq!(r.message, "plan cleared");
    let mut saw_empty = false;
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::RefinePlanUpdated { steps } = ev {
            saw_empty = steps.is_empty();
        }
    }
    assert!(saw_empty, "empty plan event clears the UI checklist");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn subagent_update_plan_does_not_replace_main_plan() {
    let root = temp_root("subagentplan");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let tools = RefineTools::new(root.clone(), 1, EventTx(tx))
        .child("call_1".to_string(), SubagentRole::General);

    let result = tools
        .execute(
            "update_plan",
            r#"{"steps":[{"step":"read chapter","status":"in_progress"}]}"#,
        )
        .await
        .unwrap();
    assert!(result.contains("plan updated"));

    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, AppEvent::RefinePlanUpdated { .. })),
        "a sub-agent plan must not be emitted as the main plan: {events:?}"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AppEvent::RefineSubagentPlanUpdated { id, steps }
            if id == "call_1"
                && steps.len() == 1
                && steps[0].step == "read chapter"
    )));

    let _ = std::fs::remove_dir_all(&root);
}

fn scannable_project(tag: &str) -> (PathBuf, Workspace) {
    let root = temp_root(tag);
    std::fs::write(root.join("PROJECT.md"), "# Test\n").unwrap();
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.raw(1).parent().unwrap()).unwrap();
    std::fs::write(ws.raw(1), "源文").unwrap();
    std::fs::write(ws.raw(2), "源文二").unwrap();
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    (root, ws)
}

#[tokio::test]
async fn multi_edit_applies_in_order_and_is_atomic() {
    let root = temp_root("multiedit");
    let ws = Workspace::new(root.clone(), 1);
    std::fs::create_dir_all(ws.translated(1).parent().unwrap()).unwrap();
    translation::append_chunk(&ws, 1, 0, "หนึ่ง สอง สาม")
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "multi_edit_chapter",
        r#"{"ch":1,"edits":[{"old":"หนึ่ง","new":"1"},{"old":"ไม่มี","new":"x"}]}"#,
    )
    .await;
    assert!(!r.ok, "a failing edit must abort the batch");
    assert_eq!(
        translation::prose_only(&translation::read_translated(&ws, 1).await),
        "หนึ่ง สอง สาม",
        "nothing was written on failure"
    );

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "multi_edit_chapter",
        r#"{"ch":1,"edits":[{"old":"หนึ่ง","new":"1"},{"old":"สอง","new":"2"}]}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    assert_eq!(
        translation::prose_only(&translation::read_translated(&ws, 1).await),
        "1 2 สาม"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn replace_across_project_dry_run_then_writes() {
    let (root, ws) = scannable_project("replall");
    translation::append_chunk(&ws, 1, 0, "ดาบเก่า")
        .await
        .unwrap();
    translation::append_chunk(&ws, 2, 0, "ดาบเก่า อีกครั้ง")
        .await
        .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "replace_across_project",
        r#"{"find":"ดาบเก่า","replace":"ดาบใหม่","dry_run":true}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    assert_eq!(r.data.unwrap()["total_matches"], 2);
    assert!(
        translation::read_translated(&ws, 1)
            .await
            .contains("ดาบเก่า"),
        "dry run must not write"
    );

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "replace_across_project",
        r#"{"find":"ดาบเก่า","replace":"ดาบใหม่"}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);
    assert!(
        translation::prose_only(&translation::read_translated(&ws, 1).await).contains("ดาบใหม่")
    );
    assert!(
        translation::prose_only(&translation::read_translated(&ws, 2).await).contains("ดาบใหม่")
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn list_flagged_chunks_reports_review_needed() {
    let (root, ws) = scannable_project("flagged");
    translation::append_chunk(&ws, 1, 0, "ผ่าน").await.unwrap();
    translation::append_chunk_needs_review(&ws, 1, 1, "ร่าง", 3, TargetLanguage::Thai)
        .await
        .unwrap();
    // The reviewer reason lives in the sidecar, never in the file.
    translation::write_review_reason(&ws, 1, 1, "meaning drift").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(&root, 1, &tx, "list_flagged_chunks", "{}").await;
    assert!(r.ok, "{}", r.message);
    let d = r.data.unwrap();
    let chapters = d["chapters"].as_array().unwrap();
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0]["ch"], 1);
    let flagged = chapters[0]["flagged"].as_array().unwrap();
    assert_eq!(flagged[0]["chunk"], 2, "0-based idx 1 surfaces as chunk 2");
    // The reviewer reason travels via the sidecar, never in the file.
    assert_eq!(flagged[0]["reason"].as_str().unwrap(), "meaning drift");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn add_continuity_note_round_trips_through_read_meta() {
    let root = temp_root("note");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let tx = EventTx(tx);

    let r = dispatch_refine_tool(
        &root,
        1,
        &tx,
        "add_continuity_note",
        r#"{"severity":"warning","note":"name drift on Yuu","kind":"name","chapter":3}"#,
    )
    .await;
    assert!(r.ok, "{}", r.message);

    let r = dispatch_refine_tool(&root, 1, &tx, "read_meta", r#"{"kind":"notes"}"#).await;
    assert!(r.ok, "{}", r.message);
    let notes = r.data.unwrap()["continuity_notes"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        notes
            .iter()
            .any(|n| n["note"].as_str() == Some("name drift on Yuu"))
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// Both wire shapes reach the same card, so a model that still sends the
/// one-question form keeps working while the batched form is the one the
/// tool description asks for.
#[test]
fn ask_user_accepts_the_batch_and_the_single_question_shorthand() {
    let batch = parse_ask_user(
        r#"{"questions":[
            {"question":"Which rendering?","options":["a","b"]},
            {"question":"Which chapters?","options":["1","2"],"multiple":true}
        ]}"#,
    )
    .unwrap();
    assert_eq!(batch.len(), 2);
    assert!(batch[1].multiple);
    assert!(!batch[0].multiple, "multiple is opt-in per question");

    let single = parse_ask_user(r#"{"question":"Which rendering?","options":["a"]}"#).unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].options, vec!["a".to_string()]);

    // `questions` wins, and a blank entry is not a question.
    let mixed = parse_ask_user(
        r#"{"question":"ignored","questions":[{"question":"real"},{"question":"  "}]}"#,
    )
    .unwrap();
    assert_eq!(mixed.len(), 1);
    assert_eq!(mixed[0].question, "real");

    assert!(parse_ask_user(r#"{"questions":[]}"#).is_err());
}

/// The card replies with an array; anything else is one free-text answer,
/// which is what a dismissal and an older reply both are.
#[test]
fn answers_decode_from_the_array_and_fall_back_to_one_string() {
    assert_eq!(decode_answers(r#"["a","b"]"#, 2), vec!["a", "b"]);
    assert_eq!(decode_answers("plain", 1), vec!["plain"]);
    assert_eq!(
        decode_answers("", 2),
        vec!["", ""],
        "a dismissal stays empty"
    );
    assert_eq!(
        decode_answers(r#"["only"]"#, 3),
        vec!["only", "", ""],
        "a short reply is padded, never panics"
    );
}
