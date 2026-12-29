// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A conversation the server keeps, as an agent session the full-screen UI
//! can show: `sven rc attach --tui`.
//!
//! The UI talks to its agent through two channels, requests in and
//! [`AgentEvent`]s out. [`remote_agent_task`] is that agent for a
//! conversation that runs somewhere else: it keeps a replica of the
//! conversation's shared document, turns what changes in it into the same
//! events a local session emits ([`EventTranslator`]), and sends what the
//! person types through the server, which stores it and has the machine
//! the conversation runs on answer it. Nothing runs here.
//!
//! The document's messages carry their content as parts, a JSON array of
//! objects with a `type`: `text` (`text`), `reasoning` (`text`), `tool_call`
//! (`callId`, `name`, `arguments`), `tool_result` (`callId`, `result`,
//! `isError`), `approval` (`callId`, `name`, `arguments`, `status`), `goal`
//! (`note`, and `goal`: the session's goal as sven announced it) and `error`
//! (`message`). Any other type is not shown.
//!
//! A picture pasted here (the `[Image: <path>]` lines the UI puts first in
//! the message) is uploaded to the conversation's files and sent with the
//! message, so every other client of the conversation shows it. A user
//! message's files (`attachment` parts: `name`, `mediaType`) show the same
//! way, as `[Image: <name>]` or `[File: <name>]` before its text.
//!
//! A `/goal` command typed here is sent to the conversation as the line it
//! stands for (`slash_text`): the sven that runs the session carries it out,
//! and the goal it announces comes back in the document.
//!
//! A tool call that waits for permission is asked about in the UI the way a
//! local session asks (a yes/no question); the answer goes to the server,
//! which tells the machine. Decided elsewhere first, the question is
//! withdrawn.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use serde_json::Value;
use sven_frontend::agent::AgentRequest;
use sven_machines::AgentEvent;
use sven_tools_agent::{Question, QuestionRequest};
use sven_vocab::goal::{Goal, GoalCommand, GoalUpdate};
use sven_vocab::ToolCall;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::client::RemoteClient;
use crate::journal_follow::{Follower, ShownMessage};

/// How often the attached UI asks the server for what changed: often enough
/// that an answer reads as streaming.
pub const ATTACH_INTERVAL: Duration = Duration::from_millis(500);

/// How far one assistant message has been shown.
#[derive(Debug, Default)]
struct Shown {
    /// Parts shown in full.
    parts: usize,
    /// Bytes of the last part's text already streamed, while it grows.
    streamed: usize,
    /// A tool call's name, by call id, for its result.
    tools: HashMap<String, String>,
    ended: bool,
}

/// Turns a conversation, as it changes, into the events a local session
/// would have emitted for it.
#[derive(Debug, Default)]
pub struct EventTranslator {
    users: HashMap<String, ()>,
    answers: HashMap<String, Shown>,
    /// Messages this UI sent, not yet seen in the conversation: shown by the
    /// UI when sent, so never shown again when they arrive.
    own: VecDeque<String>,
    /// Tool calls waiting for permission, by call id.
    waiting: HashMap<String, ()>,
    /// What changed about waiting calls since [`Self::take_approvals`].
    approvals: Approvals,
}

/// A tool call that waits for the person's permission.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
}

/// Calls that started waiting, and calls no longer waiting (decided here or
/// elsewhere, or their answer ended).
#[derive(Debug, Default, PartialEq)]
pub struct Approvals {
    pub asked: Vec<Waiting>,
    pub settled: Vec<String>,
}

impl EventTranslator {
    /// `text` was sent from this UI.
    pub fn sent(&mut self, text: &str) {
        self.own.push_back(text.trim().to_string());
    }

    /// The calls that started or stopped waiting since the last time.
    pub fn take_approvals(&mut self) -> Approvals {
        std::mem::take(&mut self.approvals)
    }

    /// Notes which tool calls of `parts` wait for permission now.
    fn note_approvals(&mut self, parts: &[Value], streaming: bool) {
        for part in parts.iter().filter(|p| field(p, "type") == "approval") {
            let call_id = field(part, "callId").to_string();
            let pending = streaming && field(part, "status") == "pending";
            if pending && self.waiting.insert(call_id.clone(), ()).is_none() {
                self.approvals.asked.push(Waiting {
                    call_id,
                    name: field(part, "name").to_string(),
                    arguments: part.get("arguments").cloned().unwrap_or(Value::Null),
                });
            } else if !pending && self.waiting.remove(&call_id).is_some() {
                self.approvals.settled.push(call_id);
            }
        }
    }

    /// The events `messages` add to what was shown.
    pub fn events(&mut self, messages: &[ShownMessage]) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        for message in messages {
            let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(&message.parts) else {
                continue;
            };
            if message.role == "user" {
                if self.users.insert(message.id.clone(), ()).is_some() {
                    continue;
                }
                let text = texts(&parts);
                if self.own.front().is_some_and(|own| *own == text.trim()) {
                    self.own.pop_front();
                } else {
                    let files = files(&parts);
                    events.push(AgentEvent::UserMessage(if files.is_empty() {
                        text
                    } else {
                        format!("{files}\n{text}")
                    }));
                }
                continue;
            }
            if message.role != "assistant" {
                continue;
            }
            let streaming = message.state == "streaming";
            self.note_approvals(&parts, streaming);
            let shown = self.answers.entry(message.id.clone()).or_default();
            show_parts(shown, &parts, streaming, &mut events);
            if !streaming && !shown.ended {
                shown.ended = true;
                events.push(AgentEvent::TurnComplete);
            }
        }
        events
    }
}

fn texts(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A message's files, one line each, as this terminal marks its own.
fn files(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("attachment"))
        .map(|part| {
            let kind = if field(part, "mediaType").starts_with("image/") {
                "Image"
            } else {
                "File"
            };
            format!("[{kind}: {}]", field(part, "name"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The pictures a message typed here carries (the `[Image: <path>]` lines
/// the UI puts first, each naming a file) and the rest of its text.
fn pictures(content: &str) -> (Vec<std::path::PathBuf>, String) {
    let mut paths = Vec::new();
    let mut rest = content;
    while let Some(line) = rest.lines().next() {
        let Some(path) = line
            .strip_prefix("[Image: ")
            .and_then(|l| l.strip_suffix(']'))
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_file())
        else {
            break;
        };
        paths.push(path);
        rest = rest[line.len()..].strip_prefix('\n').unwrap_or_default();
    }
    (paths, rest.trim().to_string())
}

/// Sends `content` to `conversation` as the person's message, its pictures
/// uploaded first and carried with it.
async fn send(
    client: &RemoteClient,
    conversation: Uuid,
    translator: &mut EventTranslator,
    content: &str,
) -> anyhow::Result<()> {
    let (paths, text) = pictures(content);
    let mut attachments = Vec::with_capacity(paths.len());
    for path in &paths {
        let source =
            crate::client::UploadSource::open(path, sven_tool_api::files::media_type_of(path))?;
        attachments.push(client.upload_to_conversation(conversation, source).await?);
    }
    translator.sent(&text);
    if let Err(e) = client
        .send_to_conversation(conversation, &text, &attachments, uuid::Uuid::new_v4())
        .await
    {
        translator.own.pop_back();
        return Err(e);
    }
    Ok(())
}

fn field<'a>(part: &'a Value, name: &str) -> &'a str {
    part.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// Shows what of `parts` was not shown yet. The last part of a message still
/// being written may grow, so its text is streamed and it is finished only
/// once a part follows it or the message ends.
fn show_parts(shown: &mut Shown, parts: &[Value], streaming: bool, events: &mut Vec<AgentEvent>) {
    while shown.parts < parts.len() {
        let part = &parts[shown.parts];
        let open = streaming && shown.parts + 1 == parts.len();
        match field(part, "type") {
            "text" => {
                let text = field(part, "text");
                if let Some(rest) = text.get(shown.streamed..).filter(|rest| !rest.is_empty()) {
                    events.push(AgentEvent::TextDelta(rest.to_string()));
                    shown.streamed = text.len();
                }
                if open {
                    return;
                }
                events.push(AgentEvent::TextComplete(text.to_string()));
            }
            "reasoning" => {
                if open {
                    return;
                }
                events.push(AgentEvent::ThinkingComplete(
                    field(part, "text").to_string(),
                ));
            }
            "tool_call" => {
                let id = field(part, "callId").to_string();
                let name = field(part, "name").to_string();
                shown.tools.insert(id.clone(), name.clone());
                let args = part.get("arguments").cloned().unwrap_or(Value::Null);
                events.push(AgentEvent::ToolCallStarted(ToolCall { id, name, args }));
            }
            "tool_result" => {
                let call_id = field(part, "callId").to_string();
                let output = match part.get("result") {
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                events.push(AgentEvent::ToolCallFinished {
                    tool_name: shown.tools.get(&call_id).cloned().unwrap_or_default(),
                    call_id,
                    output,
                    is_error: part
                        .get("isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    // The server's stored form of a tool result is text, without handles.
                    images: Vec::new(),
                    artifacts: Vec::new(),
                });
            }
            "goal" => {
                let goal = part.get("goal").cloned().unwrap_or(Value::Null);
                // A goal this build cannot read is not shown, never guessed.
                if let Ok(goal) = serde_json::from_value::<Option<Goal>>(goal) {
                    events.push(AgentEvent::GoalUpdated(Box::new(GoalUpdate {
                        goal,
                        note: field(part, "note").to_string(),
                    })));
                }
            }
            "error" => events.push(AgentEvent::Error(field(part, "message").to_string())),
            _ => {}
        }
        shown.parts += 1;
        shown.streamed = 0;
    }
}

/// The agent of an attached UI: shows conversation `conversation` as it
/// changes and sends what the person types, until the UI hangs up.
///
/// A message the server will not take now (an answer is being written) is
/// reported as an error and ends the UI's turn; a sync that fails is
/// reported once and retried.
pub async fn remote_agent_task(
    client: RemoteClient,
    conversation: Uuid,
    mut requests: mpsc::Receiver<AgentRequest>,
    events: mpsc::Sender<AgentEvent>,
    questions: mpsc::Sender<QuestionRequest>,
) {
    let mut follower = Follower::new(conversation);
    let mut translator = EventTranslator::default();
    // One question per waiting call; aborting it withdraws it from the UI.
    let mut asking: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    // The journal stream while it is open; a tick opens it again after it
    // ended or failed, from the last entry taken.
    let mut stream: Option<JournalStream> = None;
    let mut tick = tokio::time::interval(ATTACH_INTERVAL);
    let mut failing: Option<String> = None;
    let mut model: Option<String> = None;
    loop {
        let mut out = Vec::new();
        let mut changed = false;
        tokio::select! {
            _ = tick.tick(), if stream.is_none() => {
                let opened = async {
                    follower.catch_up(&client).await?;
                    client.person_journal_stream(conversation, follower.after()).await
                };
                match opened.await {
                    Ok(opened) => {
                        failing = None;
                        stream = Some(Box::pin(opened));
                        changed = true;
                    }
                    Err(e) => note_failure(&mut failing, &mut out, &e),
                }
            }
            item = next_event(&mut stream) => match item {
                Some(Ok(event)) => match follower.take(&client, event).await {
                    Ok(()) => changed = true,
                    Err(e) => {
                        note_failure(&mut failing, &mut out, &e);
                        stream = None;
                    }
                },
                Some(Err(e)) => {
                    note_failure(&mut failing, &mut out, &e);
                    stream = None;
                }
                None => stream = None,
            },
            request = requests.recv() => match request {
                None => return,
                Some(
                    AgentRequest::Submit { content: text, .. }
                    | AgentRequest::Resubmit { new_user_content: text, .. },
                ) => {
                    if let Err(e) = send(&client, conversation, &mut translator, &text).await {
                        out.push(AgentEvent::Error(format!("{e:#}")));
                        out.push(AgentEvent::TurnComplete);
                    }
                }
                Some(AgentRequest::Goal { command, .. }) => {
                    let Some(line) = goal_line(&command) else { continue };
                    if let Err(e) = send(&client, conversation, &mut translator, &line).await {
                        out.push(AgentEvent::Error(format!("{e:#}")));
                        out.push(AgentEvent::TurnComplete);
                    }
                }
                // History is the conversation's own; titles, tools and
                // models belong to the machine it runs on.
                Some(_) => {}
            },
        }
        if changed {
            // The status bar shows the model the conversation answers with,
            // not this machine's default.
            let now = follower.snapshot().settings.model.clone();
            if let Some(now) = now.filter(|now| model.as_ref() != Some(now)) {
                out.push(AgentEvent::ModelChanged(now.clone()));
                model = Some(now);
            }
            out.extend(translator.events(&follower.shown()));
            let approvals = translator.take_approvals();
            for call_id in approvals.settled {
                if let Some(question) = asking.remove(&call_id) {
                    question.abort();
                }
            }
            for waiting in approvals.asked {
                let call_id = waiting.call_id.clone();
                let question = tokio::spawn(ask(
                    client.clone(),
                    conversation,
                    waiting,
                    questions.clone(),
                    events.clone(),
                ));
                asking.insert(call_id, question);
            }
        }
        for event in out {
            if events.send(event).await.is_err() {
                return;
            }
        }
    }
}

/// The journal stream of the attached conversation.
type JournalStream = std::pin::Pin<
    Box<dyn futures::Stream<Item = anyhow::Result<crate::client::JournalEvent>> + Send>,
>;

/// The next event of `stream`, or never while none is open.
async fn next_event(
    stream: &mut Option<JournalStream>,
) -> Option<anyhow::Result<crate::client::JournalEvent>> {
    use futures::StreamExt as _;
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

/// Says once that the conversation cannot be reached, until it can again.
fn note_failure(failing: &mut Option<String>, out: &mut Vec<AgentEvent>, error: &anyhow::Error) {
    let message = format!("{error:#}");
    if failing.as_deref() != Some(message.as_str()) {
        out.push(AgentEvent::Warning(format!(
            "cannot reach the conversation: {message}"
        )));
        *failing = Some(message);
    }
}

/// The line a goal command stands for; none for a goal put back from
/// storage, which is the running session's own business.
fn goal_line(command: &GoalCommand) -> Option<String> {
    sven_frontend::commands::builtin::goal::slash_text(command)
}

/// Asks the person whether `waiting` may run and tells the server. A
/// question the UI drops unanswered decides nothing.
async fn ask(
    client: RemoteClient,
    conversation: Uuid,
    waiting: Waiting,
    questions: mpsc::Sender<QuestionRequest>,
    events: mpsc::Sender<AgentEvent>,
) {
    let (answer_tx, answer_rx) = oneshot::channel();
    let request = QuestionRequest {
        id: waiting.call_id.clone(),
        questions: vec![Question {
            prompt: format!(
                "Allow {}?\n\nArguments: {}",
                waiting.name, waiting.arguments
            ),
            options: vec!["yes".to_string(), "no".to_string()],
            allow_multiple: false,
        }],
        link: None,
        answer_tx,
    };
    if questions.send(request).await.is_err() {
        return;
    }
    let Ok(answer) = answer_rx.await else { return };
    let approve = answer.trim().eq_ignore_ascii_case("yes");
    let report = match client
        .decide_approval(conversation, &waiting.call_id, approve)
        .await
    {
        Ok(true) => return,
        Ok(false) => AgentEvent::Warning(format!(
            "{} was already decided, or its answer ended",
            waiting.name
        )),
        Err(e) => AgentEvent::Error(format!("could not decide {}: {e:#}", waiting.name)),
    };
    let _ = events.send(report).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::goal::TurnBudget;

    fn message(id: &str, role: &str, state: &str, parts: Value) -> ShownMessage {
        ShownMessage {
            id: id.into(),
            role: role.into(),
            state: state.into(),
            parts: parts.to_string(),
        }
    }

    #[test]
    fn an_answer_streams_its_text_shows_its_tools_and_ends_once() {
        let mut translator = EventTranslator::default();
        let ask = message(
            "m1",
            "user",
            "complete",
            serde_json::json!([{"type": "text", "text": "list files"}]),
        );
        let writing = |state: &str, parts: Value| message("m2", "assistant", state, parts);

        assert_eq!(
            translator.events(&[
                ask.clone(),
                writing(
                    "streaming",
                    serde_json::json!([{"type": "text", "text": "Look"}])
                )
            ]),
            vec![
                AgentEvent::UserMessage("list files".into()),
                AgentEvent::TextDelta("Look".into())
            ]
        );
        let tools = serde_json::json!([
            {"type": "text", "text": "Looking."},
            {"type": "tool_call", "callId": "c1", "name": "list_dir", "arguments": {"path": "."}},
            {"type": "tool_result", "callId": "c1", "result": "README.md"},
        ]);
        assert_eq!(
            translator.events(&[ask.clone(), writing("streaming", tools.clone())]),
            vec![
                AgentEvent::TextDelta("ing.".into()),
                AgentEvent::TextComplete("Looking.".into()),
                AgentEvent::ToolCallStarted(ToolCall {
                    id: "c1".into(),
                    name: "list_dir".into(),
                    args: serde_json::json!({"path": "."})
                }),
                AgentEvent::ToolCallFinished {
                    call_id: "c1".into(),
                    tool_name: "list_dir".into(),
                    output: "README.md".into(),
                    is_error: false,
                    images: Vec::new(),
                    artifacts: Vec::new(),
                },
            ]
        );
        let mut done = tools.as_array().unwrap().clone();
        done.push(serde_json::json!({"type": "text", "text": "One file."}));
        let finished = writing("complete", Value::Array(done));
        assert_eq!(
            translator.events(&[ask.clone(), finished.clone()]),
            vec![
                AgentEvent::TextDelta("One file.".into()),
                AgentEvent::TextComplete("One file.".into()),
                AgentEvent::TurnComplete,
            ]
        );
        assert!(
            translator.events(&[ask, finished]).is_empty(),
            "nothing new, nothing shown"
        );
    }

    #[test]
    fn a_message_sent_from_here_is_not_shown_twice_but_one_from_elsewhere_is() {
        let mut translator = EventTranslator::default();
        translator.sent("run the tests ");
        let mine = message(
            "m1",
            "user",
            "complete",
            serde_json::json!([{"type": "text", "text": "run the tests"}]),
        );
        let theirs = message(
            "m2",
            "user",
            "complete",
            serde_json::json!([{"type": "text", "text": "and lint"}]),
        );
        assert_eq!(
            translator.events(&[mine, theirs]),
            vec![AgentEvent::UserMessage("and lint".into())]
        );
    }

    #[test]
    fn a_failed_answer_reports_its_error() {
        let mut translator = EventTranslator::default();
        let failed = message(
            "m1",
            "assistant",
            "failed",
            serde_json::json!([
                {"type": "approval", "callId": "c1", "name": "shell", "status": "pending"},
                {"type": "error", "code": "workspace_offline", "message": "the machine went offline"},
            ]),
        );
        let events = translator.events(&[failed]);
        assert_eq!(
            events,
            vec![
                AgentEvent::Error("the machine went offline".into()),
                AgentEvent::TurnComplete
            ]
        );
        assert_eq!(
            translator.take_approvals(),
            Approvals::default(),
            "an ended answer waits for nothing"
        );
    }

    #[tokio::test]
    async fn the_task_turns_the_servers_journal_into_the_uis_events() {
        use sven_journal::{Body, Role};
        let id = Uuid::new_v4();
        let journal = crate::journal_follow::over_http::Journal::default();
        journal.add(
            id,
            None,
            Body::SettingsChanged {
                model: Some("some/model".into()),
                mode: None,
                by: None,
            },
        );
        journal.add(id, Some("a1"), Body::message(Role::User, "hi"));
        journal.add(id, Some("a1"), Body::message(Role::Assistant, "Hello."));
        journal.add(
            id,
            Some("a1"),
            Body::TurnEnded {
                stopped: false,
                partial: None,
                context: None,
            },
        );
        let (control, _) = crate::journal_follow::over_http::serve(id, journal).await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let (_requests, requests_rx) = mpsc::channel(4);
        let (events_tx, mut events) = mpsc::channel(16);
        let (questions, _questions_rx) = mpsc::channel(4);
        let task = tokio::spawn(remote_agent_task(
            client,
            id,
            requests_rx,
            events_tx,
            questions,
        ));
        let mut seen = Vec::new();
        while seen.last() != Some(&AgentEvent::TurnComplete) {
            seen.push(
                tokio::time::timeout(Duration::from_secs(15), events.recv())
                    .await
                    .expect("the task reports the conversation")
                    .expect("the task is running"),
            );
        }
        task.abort();
        assert_eq!(
            seen,
            vec![
                AgentEvent::ModelChanged("some/model".into()),
                AgentEvent::UserMessage("hi".into()),
                AgentEvent::TextDelta("Hello.".into()),
                AgentEvent::TextComplete("Hello.".into()),
                AgentEvent::TurnComplete,
            ]
        );
    }

    #[test]
    fn a_call_is_asked_about_once_while_it_waits_and_settled_when_it_stops() {
        let mut translator = EventTranslator::default();
        let approval = |status: &str| {
            serde_json::json!([{"type": "approval", "callId": "c1", "name": "shell",
                                "arguments": {"command": "make deploy"}, "status": status}])
        };
        translator.events(&[message("m1", "assistant", "streaming", approval("pending"))]);
        assert_eq!(
            translator.take_approvals(),
            Approvals {
                asked: vec![Waiting {
                    call_id: "c1".into(),
                    name: "shell".into(),
                    arguments: serde_json::json!({"command": "make deploy"})
                }],
                settled: vec![]
            }
        );
        translator.events(&[message("m1", "assistant", "streaming", approval("pending"))]);
        assert_eq!(
            translator.take_approvals(),
            Approvals::default(),
            "asked once"
        );
        translator.events(&[message(
            "m1",
            "assistant",
            "streaming",
            approval("approved"),
        )]);
        assert_eq!(
            translator.take_approvals(),
            Approvals {
                asked: vec![],
                settled: vec!["c1".into()]
            }
        );
    }

    #[tokio::test]
    async fn a_waiting_call_is_asked_in_the_ui_and_the_answer_reaches_the_server() {
        use sven_journal::{Body, Content};
        let id = Uuid::new_v4();
        let journal = crate::journal_follow::over_http::Journal::default();
        journal.add(
            id,
            Some("a1"),
            Body::ToolCall {
                call_id: "c1".into(),
                tool: "shell".into(),
                arguments: Content::text("{\"command\":\"make deploy\"}"),
            },
        );
        journal.add(
            id,
            Some("a1"),
            Body::ApprovalAsked {
                call_id: "c1".into(),
                tool: "shell".into(),
                capability: "execute_shell".into(),
            },
        );
        let (control, decisions) = crate::journal_follow::over_http::serve(id, journal).await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let (_requests, requests_rx) = mpsc::channel(4);
        let (events_tx, _events) = mpsc::channel(64);
        let (questions_tx, mut questions) = mpsc::channel(4);
        let task = tokio::spawn(remote_agent_task(
            client,
            id,
            requests_rx,
            events_tx,
            questions_tx,
        ));

        let question = tokio::time::timeout(Duration::from_secs(15), questions.recv())
            .await
            .expect("the UI is asked")
            .expect("the task is running");
        assert!(question.questions[0].prompt.contains("shell"));
        assert!(question.questions[0].prompt.contains("make deploy"));
        assert_eq!(question.questions[0].options, vec!["yes", "no"]);
        question.answer_tx.send("yes".into()).unwrap();
        for _ in 0..1200 {
            if !decisions.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        task.abort();
        let decided: Vec<Value> = decisions
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                let body = request
                    .strip_prefix(&format!(
                        "POST /api/workspace/conversations/{id}/approvals "
                    ))
                    .expect("only a decision was sent");
                serde_json::from_str(body).unwrap()
            })
            .collect();
        assert_eq!(
            decided,
            vec![serde_json::json!({"callId": "c1", "approve": true})]
        );
    }

    /// A picture pasted here goes up to the conversation's files and out with
    /// the message, without the line the terminal marks it with; the store
    /// never sees the machine's key.
    #[tokio::test]
    async fn a_pasted_picture_is_uploaded_and_sent_with_the_message() {
        use sha2::Digest as _;
        let id = Uuid::new_v4();
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("shot.png");
        std::fs::write(&picture, b"PNGDATA").unwrap();
        let (control, sent) = crate::journal_follow::over_http::serve(
            id,
            crate::journal_follow::over_http::Journal::default(),
        )
        .await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let (requests, requests_rx) = mpsc::channel(4);
        let (events_tx, _events) = mpsc::channel(64);
        let (questions, _questions_rx) = mpsc::channel(4);
        let task = tokio::spawn(remote_agent_task(
            client,
            id,
            requests_rx,
            events_tx,
            questions,
        ));
        requests
            .send(AgentRequest::Submit {
                content: format!("[Image: {}]\nWhat is in it?", picture.display()),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();
        for _ in 0..1200 {
            if sent
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.contains("/messages "))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        task.abort();
        let sent = sent.lock().unwrap().clone();
        let conversation = format!("/api/workspace/conversations/{id}");
        let uploaded = crate::journal_follow::over_http::UPLOADED;
        assert_eq!(sent.len(), 4, "{sent:#?}");
        let declared: Value = serde_json::from_str(
            sent[0]
                .strip_prefix(&format!("POST {conversation}/files "))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            declared,
            serde_json::json!({
                "name": "shot.png",
                "mimeType": "image/png",
                "size": 7,
                "sha256": format!("{:x}", sha2::Sha256::digest(b"PNGDATA")),
            })
        );
        assert_eq!(sent[1], "PUT /store/upload PNGDATA");
        assert_eq!(
            sent[2],
            format!("POST {conversation}/files/{uploaded}/complete {{}}")
        );
        let message: Value = serde_json::from_str(
            sent[3]
                .strip_prefix(&format!("POST {conversation}/messages "))
                .unwrap(),
        )
        .unwrap();
        // Each sending names itself, so a retry starts no second answer.
        assert!(message["request_id"]
            .as_str()
            .is_some_and(|id| id.parse::<uuid::Uuid>().is_ok()));
        let mut message = message;
        message.as_object_mut().unwrap().remove("request_id");
        assert_eq!(
            message,
            serde_json::json!({"text": "What is in it?", "attachments": [uploaded]})
        );
    }

    /// What another client attached shows here the way this terminal marks
    /// its own: a picture as `[Image: …]`, any other file as `[File: …]`.
    #[test]
    fn files_attached_elsewhere_show_with_the_message() {
        let mut translator = EventTranslator::default();
        let events = translator.events(&[message(
            "u1",
            "user",
            "complete",
            serde_json::json!([
                {"type": "text", "text": "Sum these."},
                {"type": "attachment", "fileId": "f1", "name": "chart.webp", "mediaType": "image/webp", "size": 9},
                {"type": "attachment", "fileId": "f2", "name": "q3.csv", "mediaType": "text/csv", "size": 9},
            ]),
        )]);
        assert_eq!(
            events,
            vec![AgentEvent::UserMessage(
                "[Image: chart.webp]\n[File: q3.csv]\nSum these.".into()
            )]
        );
    }

    /// A goal set from here travels as the line it stands for, and the goal
    /// the conversation's sven announces shows here as it does locally.
    #[test]
    fn a_goal_goes_out_as_its_line_and_comes_back_as_the_goal() {
        let line = goal_line(&GoalCommand::Set {
            objective: "port the parser".into(),
            max_turns: Some(TurnBudget::Limited(10)),
            check: None,
        });
        assert_eq!(line.as_deref(), Some("/goal --turns 10 port the parser"));
        let unlimited = goal_line(&GoalCommand::Set {
            objective: "port the parser".into(),
            max_turns: Some(TurnBudget::Unlimited),
            check: None,
        });
        assert_eq!(
            unlimited.as_deref(),
            Some("/goal --turns unlimited port the parser")
        );

        let goal = serde_json::json!({
            "id": "goal-1", "objective": "port the parser", "status": "active",
            "turns_used": 1, "max_turns": 10, "verified": false,
        });
        let mut translator = EventTranslator::default();
        let events = translator.events(&[message(
            "a1",
            "assistant",
            "streaming",
            serde_json::json!([{ "type": "goal", "note": "Goal set (10 turns).", "goal": goal }]),
        )]);
        let update = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::GoalUpdated(update) => Some(update.clone()),
                _ => None,
            })
            .expect("the goal is shown");
        assert_eq!(update.goal.unwrap().objective, "port the parser");
    }
}
