// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A session's journal, written where its events and gates pass: between
//! the kernel and the surface. Every surface that opens its session through
//! the [`SessionController`](crate::SessionController) and gives it a journal
//! gets the same record, written the same way: the event stream's completed
//! parts, and each question and approval as it is asked and answered,
//! whoever answers it (a person, an editor, nobody).

use std::sync::{Arc, OnceLock};

use sven_bootstrap::KernelChannels;
use sven_executors::{ApprovalRequest, UserQuestion};
use sven_hsm::ToolCapability;
use sven_journal::{Body, Content, Journal, Writer};
use sven_machines::AgentEvent;
use sven_tool_api::{Permission, PermissionRequester, ToolCall};
use sven_tools_agent::QuestionRequest;
use tokio::sync::{mpsc, oneshot};

use crate::diagnostics::Diagnostician;

/// How many events wait between the kernel and the journal before the
/// kernel is held up: the same backpressure the surface's own channel gives.
const TEE_CAPACITY: usize = 256;

/// How many gates wait between the kernel and whoever answers them.
const GATE_CAPACITY: usize = 16;

/// This process's run: fresh each time it starts. Its journals are written
/// as it ([`host_writer`]), and a terminal that records them on a server
/// attaches with it, so every entry names the run that fences its upload.
#[must_use]
pub fn host_run() -> uuid::Uuid {
    static RUN: OnceLock<uuid::Uuid> = OnceLock::new();
    *RUN.get_or_init(uuid::Uuid::new_v4)
}

/// Who this process is as a journal's writer: [`host_run`].
#[must_use]
pub fn host_writer() -> Writer {
    Writer::host(host_run().to_string())
}

/// The journal of `conversation` (a terminal, headless or editor session's
/// id) under `root`, written as this process. A journal that cannot be
/// opened (another process writes it, the id cannot name one) is reported,
/// and the session runs without one.
#[must_use]
pub fn open_in(root: &std::path::Path, conversation: &str) -> Option<Journal> {
    Journal::open(root, conversation, host_writer())
        .map_err(|e| tracing::warn!("conversation {conversation}: no journal: {e}"))
        .ok()
}

/// Where the local surfaces (the terminal, headless runs, editor sessions)
/// keep their conversations' journals: the session store's journal
/// directory (`sven_session_store::journal_dir`).
#[must_use]
pub fn local_root() -> std::path::PathBuf {
    sven_session_store::journal_dir()
}

/// A sender for the kernel's events that records what each adds to
/// `journal`, then passes it on to `surface` in the same order. An entry is
/// written before the surface sees its event, so a surface that reads the
/// journal back after an event finds it there. When the surface has gone the
/// events are still journaled until the kernel stops sending. With
/// diagnostics on, each event after its entry also goes to the session's
/// diagnostic fork, which runs while the conversation is idle.
pub(crate) fn tee(
    journal: Journal,
    surface: mpsc::Sender<AgentEvent>,
    diagnostician: Option<Arc<Diagnostician>>,
) -> mpsc::Sender<AgentEvent> {
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(TEE_CAPACITY);
    tokio::spawn(async move {
        let mut forwarding = true;
        while let Some(event) = rx.recv().await {
            if Journal::journals(&event) {
                let journal = journal.clone();
                let observed = event.clone();
                record(move || journal.record_event(&observed).map(drop)).await;
            }
            if let Some(diagnostician) = &diagnostician {
                diagnostician.observe(&event);
            }
            if forwarding && surface.send(event).await.is_err() {
                forwarding = false;
            }
        }
    });
    tx
}

/// The kernel's gates, journaled: each question and approval is recorded
/// when it is asked, and its answer when it is given, before the kernel
/// hears it. `by` names who answers when it is not a person (`unattended`).
pub(crate) fn journal_gates(
    journal: Journal,
    channels: KernelChannels,
    by: Option<&'static str>,
) -> KernelChannels {
    let KernelChannels {
        mut question_rx,
        mut approval_rx,
    } = channels;
    let (question_tx, questions) = mpsc::channel::<UserQuestion>(GATE_CAPACITY);
    let (approval_tx, approvals) = mpsc::channel::<ApprovalRequest>(GATE_CAPACITY);
    tokio::spawn(async move {
        let (mut questions_open, mut approvals_open) = (true, true);
        while questions_open || approvals_open {
            tokio::select! {
                asked = question_rx.recv(), if questions_open => {
                    let Some(asked) = asked else {
                        questions_open = false;
                        continue;
                    };
                    let id = uuid::Uuid::new_v4().to_string();
                    let reply_tx = question(&journal, id, vec![asked.prompt.clone()], None, asked.reply_tx).await;
                    if question_tx.send(UserQuestion { prompt: asked.prompt, reply_tx }).await.is_err() {
                        questions_open = false;
                    }
                }
                asked = approval_rx.recv(), if approvals_open => {
                    let Some(asked) = asked else {
                        approvals_open = false;
                        continue;
                    };
                    let call_id = asked.approval_id.to_string();
                    let tool = asked.call.as_ref().map(|c| c.name.clone()).unwrap_or_default();
                    record_body(&journal, approval_asked(call_id.clone(), tool, asked.capability)).await;
                    let (reply_tx, reply_rx) = oneshot::channel::<bool>();
                    let kernel = asked.reply_tx;
                    let answers = journal.clone();
                    tokio::spawn(async move {
                        if let Ok(approved) = reply_rx.await {
                            let by = by.map(str::to_string);
                            record_body(&answers, Body::ApprovalAnswered { call_id, approved, by }).await;
                            let _ = kernel.send(approved);
                        }
                    });
                    let relayed = ApprovalRequest { reply_tx, ..asked };
                    if approval_tx.send(relayed).await.is_err() {
                        approvals_open = false;
                    }
                }
            }
        }
    });
    KernelChannels {
        question_rx: questions,
        approval_rx: approvals,
    }
}

/// The questions the session's tools put to the person (`ask_question`),
/// journaled as [`journal_gates`] journals the kernel's.
pub(crate) fn journal_questions(
    journal: Journal,
    person: mpsc::Sender<QuestionRequest>,
) -> mpsc::Sender<QuestionRequest> {
    let (tx, mut rx) = mpsc::channel::<QuestionRequest>(GATE_CAPACITY);
    tokio::spawn(async move {
        while let Some(asked) = rx.recv().await {
            let prompts = asked.questions.iter().map(|q| q.prompt.clone()).collect();
            let link = asked.link.as_ref().map(|l| l.url.clone());
            let answer_tx =
                question(&journal, asked.id.clone(), prompts, link, asked.answer_tx).await;
            if person
                .send(QuestionRequest { answer_tx, ..asked })
                .await
                .is_err()
            {
                break;
            }
        }
    });
    tx
}

/// Records a question asked and returns the sender its answer goes to: the
/// answer is recorded, then handed to `asker`. An answer never given (the
/// person's side went away) drops `asker` as it would have been dropped.
async fn question(
    journal: &Journal,
    id: String,
    questions: Vec<String>,
    link: Option<String>,
    asker: oneshot::Sender<String>,
) -> oneshot::Sender<String> {
    let asked = Body::QuestionAsked {
        id: id.clone(),
        questions,
        link,
    };
    record_body(journal, asked).await;
    let (answer_tx, answer_rx) = oneshot::channel::<String>();
    let journal = journal.clone();
    tokio::spawn(async move {
        if let Ok(answer) = answer_rx.await {
            let answered = Body::QuestionAnswered {
                id,
                answer: Content::text(answer.clone()),
            };
            record_body(&journal, answered).await;
            let _ = asker.send(answer);
        }
    });
    answer_tx
}

fn approval_asked(call_id: String, tool: String, capability: ToolCapability) -> Body {
    let capability = serde_json::to_value(capability)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{capability:?}"));
    Body::ApprovalAsked {
        call_id,
        tool,
        capability,
    }
}

/// `inner`, with its every question (a tool whose policy asks first) and its
/// answer journaled in `journal`, on the thread it writes: how a session
/// records its approvals, and a loop run its step agents'.
pub fn journaled_requester(
    inner: Arc<dyn PermissionRequester>,
    journal: Journal,
) -> Arc<dyn PermissionRequester> {
    Arc::new(JournaledRequester { inner, journal })
}

/// A [`PermissionRequester`] whose every question (a tool whose policy asks
/// first) and its answer are journaled.
struct JournaledRequester {
    inner: Arc<dyn PermissionRequester>,
    journal: Journal,
}

#[async_trait::async_trait]
impl PermissionRequester for JournaledRequester {
    async fn request_permission(&self, call: &ToolCall, capability: ToolCapability) -> bool {
        matches!(self.decide(call, capability).await, Permission::Allowed)
    }

    async fn decide(&self, call: &ToolCall, capability: ToolCapability) -> Permission {
        let asked = approval_asked(call.id.clone(), call.name.clone(), capability);
        record_body(&self.journal, asked).await;
        let answer = self.inner.decide(call, capability).await;
        // A decision the server made is its own fact, recorded by it.
        if self.journal.decided_elsewhere(&call.id) {
            return answer;
        }
        let answered = Body::ApprovalAnswered {
            call_id: call.id.clone(),
            approved: matches!(answer, Permission::Allowed),
            by: None,
        };
        record_body(&self.journal, answered).await;
        answer
    }

    fn asks_every_call(&self) -> bool {
        self.inner.asks_every_call()
    }
}

/// Appends `body` to `journal`, off the async workers; a failure is
/// reported and the caller goes on.
pub async fn record_body(journal: &Journal, body: Body) {
    let journal = journal.clone();
    record(move || journal.record(body).map(drop)).await;
}

/// Runs one append (blocking file I/O that ends in an `fsync`) off the
/// async workers. A failure is reported and the session goes on: the
/// journal is the record of the conversation, not a gate on it.
pub(crate) async fn record(append: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
    match tokio::task::spawn_blocking(append).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("the conversation journal could not be written: {e}"),
        Err(e) => tracing::warn!("the conversation journal writer stopped: {e}"),
    }
}
