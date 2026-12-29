// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for watching and correcting an
// autonomous agent while it works, for its clients. If your team needs
// expertise in supervising agent runs then you can procure our services by
// sending an email to info@swedishembedded.com.
//! `sven attach SOCKET`: a session served on a local control socket
//! (`--control-socket`), followed in this terminal.
//!
//! Plain, it prints the conversation and sends each line typed as the
//! person's message, steering the turn running; `--tui` shows it in the
//! full-screen UI; `--events` prints the session's control events as JSON
//! lines and sends nothing. A dropped connection is made again while the
//! socket is there and serves the same session; otherwise the reason is
//! said and the command ends.

use std::path::Path;

use sven_control::{ControlCommand, ControlEvent, HistoryRole, SessionState};
use sven_frontend::control_socket::{ControlClient, Detached, Reattach};
use sven_frontend::printable::printable;
use sven_vocab::SessionEvent as AgentEvent;
use uuid::Uuid;

/// The person's message, sent to steer the turn running (or, when none
/// runs, to be the next message).
fn message(session_id: Uuid, text: &str) -> ControlCommand {
    ControlCommand::SendInput {
        invoke: None,
        session_id,
        text: text.to_string(),
        answer_id: None,
        attachments: Vec::new(),
        steer: true,
        ask_every_tool: false,
        author: None,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        traceparent: None,
        tracestate: None,
    }
}

/// How a follower goes on after its connection dropped: on the same
/// session, following its events again, or not at all.
async fn reconnect(client: &ControlClient, history: bool) -> Result<ControlClient, Detached> {
    match client.reattach().await {
        Reattach::Same(mut again) => {
            let session_id = again.session_id();
            let follow = if history {
                ControlCommand::Attach { session_id }
            } else {
                ControlCommand::Subscribe { session_id }
            };
            match again.send(&follow).await {
                Ok(()) => Ok(again),
                Err(e) => Err(Detached {
                    ended: false,
                    reason: format!("the session's socket closed again: {e}"),
                }),
            }
        }
        Reattach::Lost(why) => Err(why),
    }
}

/// The command's end once it cannot follow the session: an ended session
/// is a normal end, anything else an error.
fn finish(why: Detached) -> anyhow::Result<()> {
    if why.ended {
        Ok(())
    } else {
        Err(why.into())
    }
}

/// `sven attach SOCKET`: prints the session as it changes and sends each
/// line typed, until Ctrl-C, end of input or the session's end.
pub(crate) async fn attach_session(socket: &Path) -> anyhow::Result<()> {
    use tokio::io::AsyncBufReadExt as _;

    let mut client = ControlClient::connect(socket).await?;
    let session_id = client.session_id();
    client.send(&ControlCommand::Attach { session_id }).await?;
    println!("attached to session {session_id}; type a message and press Enter, Ctrl-C to detach");
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut printer = Printer::default();
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        tokio::select! {
            next = client.next() => match next {
                Ok(Some((_, event))) => {
                    for line in printer.lines(&event) {
                        println!("{line}");
                    }
                    if ended(&event) {
                        println!("(the session ended)");
                        return Ok(());
                    }
                }
                Ok(None) | Err(_) => match reconnect(&client, false).await {
                    Ok(again) => {
                        client = again;
                        println!("(reattached to session {session_id})");
                    }
                    Err(why) => {
                        println!("({why})");
                        return finish(why);
                    }
                },
            },
            line = lines.next_line() => {
                let Some(text) = line? else { return Ok(()) };
                if !text.trim().is_empty() {
                    client.send(&message(session_id, &text)).await?;
                }
            }
            _ = &mut interrupted => return Ok(()),
        }
    }
}

/// `sven attach SOCKET --events`: the session's control events as JSON
/// lines, the conversation so far first, until Ctrl-C or the session's
/// end. Every connection starts with the `session_list` that names the
/// session and its `history`, so a reconnect shows as both again.
pub(crate) async fn follow_events(socket: &Path) -> anyhow::Result<()> {
    use std::io::Write as _;

    let mut client = ControlClient::connect(socket).await?;
    let session_id = client.session_id();
    let hello = |client: &ControlClient| ControlEvent::SessionList {
        sessions: vec![client.session().clone()],
    };
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(&hello(&client))?)?;
    out.flush()?;
    client.send(&ControlCommand::Attach { session_id }).await?;
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    loop {
        tokio::select! {
            next = client.next() => match next {
                Ok(Some((line, event))) => {
                    writeln!(out, "{line}")?;
                    out.flush()?;
                    if ended(&event) {
                        return Ok(());
                    }
                }
                Ok(None) | Err(_) => match reconnect(&client, true).await {
                    Ok(again) => {
                        client = again;
                        writeln!(out, "{}", serde_json::to_string(&hello(&client))?)?;
                        out.flush()?;
                    }
                    Err(why) => {
                        eprintln!("sven attach: {why}");
                        return finish(why);
                    }
                },
            },
            _ = &mut interrupted => return Ok(()),
        }
    }
}

/// The session takes no more input: the run is over.
fn ended(event: &ControlEvent) -> bool {
    matches!(
        event,
        ControlEvent::SessionState {
            state: SessionState::Completed | SessionState::Cancelled,
            ..
        }
    )
}

/// Turns the session's events into the lines a person reads: each message
/// once it is finished, each tool call and result by name, a note while the
/// agent starts answering. Every word is the session's or a model's, so
/// none is printed as it is ([`printable`]).
#[derive(Debug, Default)]
struct Printer {
    answering: bool,
}

impl Printer {
    fn lines(&mut self, event: &ControlEvent) -> Vec<String> {
        match event {
            ControlEvent::History { entries, .. } => entries
                .iter()
                .map(|entry| match entry.role {
                    HistoryRole::User => said("user", &entry.text),
                    HistoryRole::Assistant => said("assistant", &entry.text),
                    HistoryRole::Tool => said("tool", "[tool_result]"),
                    HistoryRole::System => said("system", &entry.text),
                })
                .collect(),
            ControlEvent::Session { event, .. } => self.session(event).into_iter().collect(),
            ControlEvent::NodeError { message, .. } => vec![format!("({})", printable(message))],
            _ => Vec::new(),
        }
    }

    fn session(&mut self, event: &AgentEvent) -> Option<String> {
        match event {
            AgentEvent::UserMessage(text) | AgentEvent::Steered { text } => {
                Some(said("user", text))
            }
            AgentEvent::TextDelta(_) if !self.answering => {
                self.answering = true;
                Some("(the agent is answering...)".into())
            }
            AgentEvent::TextComplete(text) => {
                self.answering = false;
                Some(said("assistant", text))
            }
            AgentEvent::ToolCallStarted(call) => {
                Some(said("assistant", &format!("[tool_call {}]", call.name)))
            }
            AgentEvent::ToolCallFinished {
                tool_name,
                is_error,
                ..
            } => {
                let failed = if *is_error { " (failed)" } else { "" };
                Some(said(
                    &format!("tool{failed}"),
                    &format!("[tool_result {tool_name}]"),
                ))
            }
            AgentEvent::Error(message) => Some(said("error", message)),
            AgentEvent::Aborted { .. } => {
                self.answering = false;
                Some("(the answer was stopped)".into())
            }
            AgentEvent::TurnComplete => {
                self.answering = false;
                None
            }
            AgentEvent::EventsDropped { count } => Some(format!("({count} events were missed)")),
            _ => None,
        }
    }
}

fn said(role: &str, text: &str) -> String {
    format!("{}: {}", printable(role), printable(text))
}

/// The agent the full-screen UI talks to for `sven attach SOCKET --tui`:
/// the session served on the socket. What the person types is sent as
/// their message; nothing runs here.
#[cfg(feature = "tui")]
pub(crate) async fn attached_agent(socket: &Path) -> anyhow::Result<sven_tui::AgentTask> {
    let client = ControlClient::connect(socket).await?;
    Ok(Box::new(move |requests, events, _questions| {
        Box::pin(socket_agent_task(client, requests, events))
    }))
}

#[cfg(feature = "tui")]
async fn socket_agent_task(
    mut client: ControlClient,
    mut requests: tokio::sync::mpsc::Receiver<sven_frontend::AgentRequest>,
    events: tokio::sync::mpsc::Sender<AgentEvent>,
) {
    use sven_frontend::AgentRequest;

    let session_id = client.session_id();
    let mut view = TuiView {
        running: client.session().state == SessionState::Running,
        own: std::collections::VecDeque::new(),
    };
    let mut connected = client
        .send(&ControlCommand::Attach { session_id })
        .await
        .is_ok();
    loop {
        let mut out = Vec::new();
        tokio::select! {
            next = client.next(), if connected => match next {
                Ok(Some((_, event))) => out = view.events(event),
                Ok(None) | Err(_) => match reconnect(&client, false).await {
                    Ok(again) => {
                        client = again;
                        out.push(AgentEvent::Warning("reattached to the session".into()));
                    }
                    Err(why) => {
                        connected = false;
                        out.push(AgentEvent::Warning(why.reason));
                    }
                },
            },
            request = requests.recv() => match request {
                None => return,
                Some(
                    AgentRequest::Submit { content: text, .. }
                    | AgentRequest::Resubmit { new_user_content: text, .. },
                ) => {
                    view.own.push_back(text.trim().to_string());
                    if !connected || client.send(&message(session_id, &text)).await.is_err() {
                        view.own.pop_back();
                        out.push(AgentEvent::Error("the session is not reachable".into()));
                        out.push(AgentEvent::TurnComplete);
                    }
                }
                Some(AgentRequest::Steer { content }) => {
                    if !connected || client.send(&message(session_id, &content)).await.is_err() {
                        out.push(AgentEvent::Error("the session is not reachable".into()));
                    }
                }
                // The session's history, model, tools and title are its own.
                Some(_) => {}
            },
        }
        for event in out {
            if events.send(event).await.is_err() {
                return;
            }
        }
    }
}

/// What the attached UI was shown: messages it sent itself are already in
/// its chat.
#[cfg(feature = "tui")]
struct TuiView {
    running: bool,
    own: std::collections::VecDeque<String>,
}

#[cfg(feature = "tui")]
impl TuiView {
    /// The events the UI is given for `event` of the session.
    fn events(&mut self, event: ControlEvent) -> Vec<AgentEvent> {
        match event {
            ControlEvent::History { entries, .. } => {
                let mut out = Vec::new();
                let mut answered = false;
                for entry in entries {
                    match entry.role {
                        HistoryRole::User => {
                            if answered {
                                out.push(AgentEvent::TurnComplete);
                            }
                            answered = false;
                            out.push(AgentEvent::UserMessage(entry.text));
                        }
                        HistoryRole::Assistant => {
                            answered = true;
                            out.push(AgentEvent::TextComplete(entry.text));
                        }
                        HistoryRole::Tool | HistoryRole::System => {}
                    }
                }
                if !self.running && !out.is_empty() {
                    out.push(AgentEvent::TurnComplete);
                }
                out
            }
            ControlEvent::Session { event, .. } => match event {
                AgentEvent::UserMessage(text) | AgentEvent::Steered { text }
                    if self.own.front().is_some_and(|own| *own == text.trim()) =>
                {
                    self.own.pop_front();
                    Vec::new()
                }
                event => vec![event],
            },
            ControlEvent::SessionState { state, .. } => {
                self.running = state == SessionState::Running;
                if state.is_terminal() {
                    vec![AgentEvent::Warning("the session ended".into())]
                } else {
                    Vec::new()
                }
            }
            ControlEvent::NodeError { message, .. } => vec![AgentEvent::Warning(message)],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the session and the model say is shown, never obeyed by the
    /// terminal; a turn's answer is announced once and shown when done.
    #[test]
    fn the_conversation_prints_one_safe_line_per_message() {
        let mut printer = Printer::default();
        let session = |event| ControlEvent::Session {
            session_id: Uuid::nil(),
            event,
            answer_id: None,
            part: None,
            offset: None,
        };
        let lines: Vec<String> = [
            session(AgentEvent::UserMessage("fix it\u{1b}[2A".into())),
            session(AgentEvent::TextDelta("Lo".into())),
            session(AgentEvent::TextDelta("oking".into())),
            session(AgentEvent::TextComplete("Looking.".into())),
            session(AgentEvent::Steered {
                text: "use main".into(),
            }),
        ]
        .iter()
        .flat_map(|event| printer.lines(event))
        .collect();
        assert_eq!(
            lines,
            [
                "user: fix it\\u{1b}[2A",
                "(the agent is answering...)",
                "assistant: Looking.",
                "user: use main",
            ]
        );
    }

    /// The attached UI is shown the conversation so far as messages, and a
    /// message it sent itself once, as it showed it when sent.
    #[cfg(feature = "tui")]
    #[test]
    fn the_attached_ui_shows_the_history_and_its_own_message_once() {
        use sven_control::HistoryEntry;
        let entry = |role, text: &str| HistoryEntry {
            role,
            text: text.into(),
            attachments: Vec::new(),
        };
        let mut view = TuiView {
            running: true,
            own: ["use main".to_string()].into(),
        };
        let shown = view.events(ControlEvent::History {
            session_id: Uuid::nil(),
            entries: vec![
                entry(HistoryRole::User, "fix it"),
                entry(HistoryRole::Assistant, "[tool_call shell]"),
                entry(HistoryRole::Tool, "ok"),
            ],
        });
        assert_eq!(
            shown,
            [
                AgentEvent::UserMessage("fix it".into()),
                AgentEvent::TextComplete("[tool_call shell]".into()),
            ]
        );
        let steered = |text: &str| ControlEvent::Session {
            session_id: Uuid::nil(),
            event: AgentEvent::Steered { text: text.into() },
            answer_id: None,
            part: None,
            offset: None,
        };
        assert!(view.events(steered("use main")).is_empty());
        assert_eq!(
            view.events(steered("from elsewhere")),
            [AgentEvent::Steered {
                text: "from elsewhere".into()
            }]
        );
    }
}
