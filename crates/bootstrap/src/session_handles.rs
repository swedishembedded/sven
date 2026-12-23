// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a caller gets back when a kernel session is built.
//!
//! [`KernelChannels`] is the inward half - the questions and approval gates a
//! session needs answered - and [`RuntimeHandle`] is the outward half: posting
//! events, subscribing to observations, and reading status. Kept together
//! because they are two ends of the same contract, and apart from the builder
//! because neither is involved in assembling anything.

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, watch};

use sven_executors::ThreadStore;
use sven_executors::{ApprovalRequest, UserQuestion};
use sven_hsm::ToolCapability;
use sven_hsm::{Event, RuntimeStatus};
use sven_kernel::{ErasedRuntime, EventSink};
use sven_mcp_client::{McpEvent, McpManager};
use sven_model::Message;
use sven_tool_registry::ToolRegistry;

// ── KernelChannels ────────────────────────────────────────────────────────────

/// Channel endpoints returned to the caller (TUI / node / CI) so they can
/// exchange user input and approval decisions with the running kernel.
pub struct KernelChannels {
    /// Receives questions the kernel's `UserExecutor` forwards from
    /// `Effect::AskUser`. The holder must display the prompt and send the
    /// answer through [`UserQuestion::reply_tx`].
    pub question_rx: mpsc::Receiver<UserQuestion>,
    /// Receives approval requests forwarded from
    /// `Effect::RequestHumanApproval`. The holder must approve or deny via
    /// [`ApprovalRequest::reply_tx`].
    pub approval_rx: mpsc::Receiver<ApprovalRequest>,
}

/// Puts a tool call to a session's own approval gate: the channel its
/// `UserExecutor` sends `Effect::RequestHumanApproval` down, so the person
/// sees the request exactly as they see the session's own approvals.
///
/// Used where something outside the kernel needs that person's consent - a
/// `task` sub-agent's permission request the session's policy does not allow
/// outright. A gate nobody holds any more (the channel closed) refuses.
pub struct GateApprover {
    approvals: mpsc::Sender<ApprovalRequest>,
    preapproved: Option<sven_executors::Preapproval>,
}

impl GateApprover {
    /// An approver that asks through `approvals`.
    #[must_use]
    pub fn new(approvals: mpsc::Sender<ApprovalRequest>) -> Self {
        Self {
            approvals,
            preapproved: None,
        }
    }

    /// Approves a call `preapproved` accepts without asking, as the
    /// session's own `UserExecutor` does.
    #[must_use]
    pub fn with_preapproval(mut self, preapproved: sven_executors::Preapproval) -> Self {
        self.preapproved = Some(preapproved);
        self
    }
}

#[async_trait::async_trait]
impl sven_tool_api::PermissionRequester for GateApprover {
    async fn request_permission(
        &self,
        call: &sven_tool_api::ToolCall,
        capability: sven_hsm::ToolCapability,
    ) -> bool {
        let gated = sven_hsm::GatedCall {
            name: call.name.clone(),
            args: call.args.clone(),
        };
        if self.preapproved.as_ref().is_some_and(|p| p(&gated)) {
            return true;
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        let request = ApprovalRequest {
            approval_id: sven_hsm::ApprovalId::new(),
            capability,
            description: format!("a sub-agent wants to run the tool `{}`", call.name),
            call: Some(gated),
            reply_tx,
        };
        if self.approvals.send(request).await.is_err() {
            return false;
        }
        reply_rx.await.unwrap_or(false)
    }
}

impl KernelChannels {
    /// Channels nobody sends on: what a bundle keeps once its live channels
    /// were handed to whoever answers them.
    #[must_use]
    pub fn closed() -> Self {
        Self {
            question_rx: mpsc::channel(1).1,
            approval_rx: mpsc::channel(1).1,
        }
    }

    /// Hands every kernel-level question and approval gate to `responder`,
    /// which owns replying to each.
    ///
    /// The alternative to [`Self::answer_unattended`] for a host that has a
    /// person (or its own policy) to answer. Returns once both channels
    /// close.
    pub async fn forward_to(mut self, responder: HumanGateResponder) {
        loop {
            tokio::select! {
                q = self.question_rx.recv() => match q {
                    Some(q) => responder(HumanGate::Question {
                        prompt: q.prompt,
                        reply_tx: q.reply_tx,
                    }),
                    None => break,
                },
                a = self.approval_rx.recv() => match a {
                    Some(a) => responder(HumanGate::Approval {
                        capability: a.capability,
                        prompt: a.description,
                        call: a.call,
                        reply_tx: a.reply_tx,
                    }),
                    None => break,
                },
            }
        }
    }

    /// Answers every kernel-level question and approval gate at once, so a
    /// session nobody is at never blocks: every `AskUser` gets
    /// [`NO_USER_ANSWER`](sven_tool_api::NO_USER_ANSWER), and every approval
    /// request is refused. Returns once both channels close.
    ///
    /// Only a session under manual approval puts anything on the approval
    /// channel (under auto the `UserExecutor` approves decisions itself and
    /// no tool call asks), and manual approval is never started without a
    /// person to answer - so a request here has nobody to approve it, and is
    /// not approved on their behalf.
    ///
    /// This is the unattended path - headless and CI runs, `acp serve`,
    /// dispatched steps. Typically driven with
    /// `tokio::spawn(channels.answer_unattended())`.
    ///
    /// **Prefer [`Self::forward_to`] whenever the host CAN answer.**
    pub async fn answer_unattended(mut self) {
        loop {
            tokio::select! {
                q = self.question_rx.recv() => match q {
                    Some(q) => { let _ = q.reply_tx.send(sven_tool_api::NO_USER_ANSWER.to_string()); }
                    None => break,
                },
                a = self.approval_rx.recv() => match a {
                    Some(a) => { let _ = a.reply_tx.send(false); }
                    None => break,
                },
            }
        }
    }
}

/// Records every question a session parks in the question ledger, where
/// `sven questions` finds it, and returns the channel the session's
/// `UserExecutor` sends them down.
pub(crate) fn spawn_parked_question_ledger() -> mpsc::Sender<sven_executors::user::ParkedQuestion> {
    let (parked_tx, mut parked_rx) = sven_executors::UserExecutor::parked_channel(16);
    tokio::spawn(async move {
        let ledger = sven_session_store::QuestionLedger::at_default_path();
        while let Some(q) = parked_rx.recv().await {
            let asked_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if let Err(err) = ledger.record_asked(&sven_session_store::QuestionAskedRecord {
                question_id: q.question_id,
                call_id: q.call_id,
                prompt: q.prompt,
                options: q.options,
                asked_at,
            }) {
                tracing::warn!(
                    error = %err,
                    "failed to record a parked question; it will not appear in `sven questions list`"
                );
            }
        }
    });
    parked_tx
}

// ── RuntimeHandle ─────────────────────────────────────────────────────────────

/// One kernel-level gate, handed to a host that wants to answer it itself.
///
/// Carries its own reply channel, so the responder OWNS answering: it may
/// reply now, or hold the channel while it asks someone and reply minutes
/// later. That is the whole point - a host that could only answer
/// synchronously could not ask a person, which is the one thing a human gate
/// is for.
///
/// Dropping a gate without replying is not a silent default and never leaves
/// the turn waiting: a question is answered with
/// [`NO_USER_ANSWER`](sven_tool_api::NO_USER_ANSWER), and an approval is
/// refused with the reason `handler_dropped`, which the model reads.
pub enum HumanGate {
    /// `Effect::AskUser` - free text.
    Question {
        /// What to show the person.
        prompt: String,
        /// Their answer.
        reply_tx: oneshot::Sender<String>,
    },
    /// `Effect::RequestHumanApproval` - yes or no.
    Approval {
        /// What capability is being asked for.
        capability: ToolCapability,
        /// What will happen if this is approved.
        prompt: String,
        /// The tool call it gates, with its arguments, when it gates one.
        call: Option<sven_hsm::GatedCall>,
        /// `true` to approve.
        reply_tx: oneshot::Sender<bool>,
    },
}

/// Where a host receives the gates it has chosen to answer itself.
///
/// A plain callback rather than yet another channel: the host already has
/// somewhere to put these (its own run state, its own UI), and handing it the
/// gate directly means it never has to keep a task alive just to move values
/// from one queue to another.
pub type HumanGateResponder = Arc<dyn Fn(HumanGate) + Send + Sync>;

/// A cheap-to-clone handle to a spawned [`sven_kernel::ErasedRuntime`].
///
/// Provides the event sink and status watch; the caller typically also holds
/// the [`KernelChannels`] returned alongside this handle.
#[derive(Clone)]
pub struct RuntimeHandle {
    pub(crate) sink: EventSink,
    pub(crate) obs: sven_hsm::ObservationSink,
    pub(crate) status_rx: watch::Receiver<RuntimeStatus>,
    /// The kernel's shared conversation store (thread → turns). Exposed so
    /// interactive frontends can seed / replace history mid-session for the
    /// edit-resubmit and resume flows.
    pub(crate) conv_store: Arc<std::sync::Mutex<ThreadStore>>,
    /// The live tool registry. Exposed so frontends can hot-swap MCP tools via
    /// [`ToolRegistry::replace_mcp_tools`] without rebuilding the session.
    pub(crate) tool_registry: Arc<ToolRegistry>,
    /// Where gate decisions made outside the session's executors are filed.
    pub(crate) gate_journal: sven_executors::GateJournal,
    /// The turn in flight, which [`cancel`](Self::cancel) stops.
    pub(crate) turn: sven_kernel::TurnScope,
}

impl RuntimeHandle {
    /// What the permission gate decided about each call the session has made,
    /// by the model's id for the call, with any argument violations a schema
    /// check found.
    #[must_use]
    pub fn gate_decisions(&self) -> Vec<atif::GateDecision> {
        read_store(&self.conv_store, ThreadStore::gate_decisions)
    }

    /// What each memory retrieval the session's tools made returned, oldest
    /// first.
    #[must_use]
    pub fn memory_retrievals(&self) -> Vec<atif::MemoryRetrieval> {
        read_store(&self.conv_store, |store| store.memory_retrievals().to_vec())
    }

    /// Which skill each `skill` load the session's calls made put into the
    /// model's context, oldest first.
    #[must_use]
    pub fn skill_loads(&self) -> Vec<atif::SkillLoad> {
        read_store(&self.conv_store, |store| store.skill_loads().to_vec())
    }

    /// How long each tool call the session ran took, ordered by call id.
    #[must_use]
    pub fn call_timings(&self) -> Vec<atif::CallTiming> {
        read_store(&self.conv_store, ThreadStore::call_timings)
    }

    /// What became of each call's result the session recorded, ordered by
    /// call id: what the model was shown, whether it failed, and the tool's
    /// own output where that differs.
    #[must_use]
    pub fn call_results(&self) -> Vec<atif::CallResult> {
        read_store(&self.conv_store, ThreadStore::call_results)
    }

    /// Notes in the conversation store that a person decided the approval
    /// `approval_id` for a call needing `capability`, from outside the run
    /// (a parked approval decided by whoever picked it up). A decision made
    /// through the session's own approval channel is recorded by the session.
    pub fn record_human_decision(
        &self,
        approval_id: sven_hsm::ApprovalId,
        capability: sven_hsm::ToolCapability,
        approved: bool,
        reason: Option<String>,
    ) {
        self.gate_journal.record(
            sven_hsm::ToolCallId::from_uuid(approval_id.as_uuid()),
            sven_executors::GateVerdict::human(capability, approved, reason),
        );
    }

    /// Returns a cloneable sink for posting events into the kernel.
    #[must_use]
    pub fn sink(&self) -> EventSink {
        self.sink.clone()
    }

    /// Returns a clone of the outward observation sink for this session.
    #[must_use]
    pub fn observations(&self) -> sven_hsm::ObservationSink {
        self.obs.clone()
    }

    /// Subscribes a fresh receiver to the outward observation plane
    /// (`UiEvent` stream: streamed text, tool progress, usage, transitions).
    #[must_use]
    pub fn subscribe_observations(&self) -> tokio::sync::broadcast::Receiver<sven_hsm::UiEvent> {
        self.obs.subscribe()
    }

    /// Posts `Event::UserMessage { text }` into the kernel queue.
    pub async fn send_user_message(&self, text: String) -> bool {
        self.sink.emit(Event::UserMessage { text }).await
    }

    /// Steers the turn in flight with what the person sent while it ran: the
    /// machine delivers `text` (and the files at `attachments`) as the user
    /// turn of its next model request, after the tool results in flight and
    /// before the model's next step, announced as `SessionEvent::Steered`. A
    /// turn that ends first, or a session at rest, drops it without a
    /// `Steered`: the caller sends it as a message instead. Returns `false`
    /// if the kernel queue is closed.
    pub async fn steer(&self, text: String, attachments: Vec<String>) -> bool {
        self.sink.emit(steer_signal(text, attachments)).await
    }

    /// [`Self::steer`] without waiting for room in the kernel queue: `false`
    /// when the queue is full or closed, and nothing was handed over.
    #[must_use]
    pub fn try_steer(&self, text: String) -> bool {
        self.sink.try_emit(steer_signal(text, Vec::new()))
    }

    /// Stops the turn in flight: what it started (a running tool, the model
    /// stream) ends at once, then `Event::UserCancelled` tells the machine.
    /// The session goes on; the next turn starts with nothing cancelled.
    pub async fn cancel(&self) -> bool {
        self.turn.cancel();
        self.sink.emit(Event::UserCancelled).await
    }

    /// Stops one tool call of the turn in flight, by the model's id for it:
    /// it ends at once, answered as cancelled, and the turn goes on. `false`
    /// when no such call is running.
    #[must_use]
    pub fn cancel_tool(&self, call_id: &str) -> bool {
        self.turn.cancel_call(call_id)
    }

    /// Asks the session to compact its conversation now: summarise it into
    /// notes the rest of the conversation stems from (announced as
    /// `ContextCompacted`, carrying the summary), whether or not the context
    /// is nearly full. The answer ends like a turn, with `TurnComplete`; a
    /// conversation too short to summarise, or a turn already running, is
    /// reported as a warning and nothing is queued. Returns `false` if the
    /// kernel queue is closed.
    pub async fn compact(&self) -> bool {
        self.sink.emit(Event::CompactRequested).await
    }

    /// Tells the conversation something the system hosting it says (see
    /// [`Notice`](sven_vocab::Notice)): recorded as the host's, shown as a
    /// notice, and answered by a turn only when `start_turn` is set. A turn
    /// already running leaves it unrecorded, so a caller posts it at rest.
    /// Returns `false` if the kernel queue is closed.
    pub async fn notify(&self, notice: sven_vocab::Notice, start_turn: bool) -> bool {
        self.sink.emit(Event::Notice { notice, start_turn }).await
    }

    /// The latest published status snapshot.
    #[must_use]
    pub fn status(&self) -> RuntimeStatus {
        self.status_rx.borrow().clone()
    }

    /// A fresh receiver for status updates (watch channel).
    #[must_use]
    pub fn status_watch(&self) -> watch::Receiver<RuntimeStatus> {
        self.status_rx.clone()
    }

    /// The kernel's shared conversation store (for history seeding / resume).
    #[must_use]
    pub fn conversation_store(&self) -> Arc<std::sync::Mutex<ThreadStore>> {
        Arc::clone(&self.conv_store)
    }

    /// Reads the kernel's conversation store. A store whose lock was poisoned
    /// by a panicking thread is reported and still read, as for
    /// [`gate_decisions`](Self::gate_decisions), because what it holds is
    /// append-only evidence.
    pub fn read_conversation<T>(&self, read: impl FnOnce(&ThreadStore) -> T) -> T {
        read_store(&self.conv_store, read)
    }

    /// A snapshot of the reactive-agent conversation thread.
    ///
    /// Used to carry accumulated context forward when a session is rebuilt
    /// (e.g. on a mid-session model switch) so the replacement kernel can be
    /// seeded with the same history. Empty if the store mutex is poisoned.
    #[must_use]
    pub fn history_snapshot(&self) -> Vec<Message> {
        self.conv_store
            .lock()
            .ok()
            .map(|store| store.snapshot(sven_machines::machines::reactive_agent::CHAT_THREAD))
            .unwrap_or_default()
    }

    /// Replace the reactive-agent conversation thread's turns with
    /// `messages`, keeping its system prompt.
    ///
    /// The history-seeding hook a rebuilt kernel uses so the next turn streams
    /// against exactly those turns, under this kernel's own system prompt. A
    /// no-op if the store mutex is poisoned.
    pub fn seed_history(&self, messages: Vec<Message>) {
        if let Ok(mut store) = self.conv_store.lock() {
            store.replace_history(
                sven_machines::machines::reactive_agent::CHAT_THREAD,
                messages,
            );
        }
    }

    /// The live tool registry (for MCP tool hot-swap).
    #[must_use]
    pub fn tool_registry(&self) -> Arc<ToolRegistry> {
        Arc::clone(&self.tool_registry)
    }
}

/// Reads the call records of a conversation store.
///
/// The records are append-only evidence of what the session's gate decided and
/// what its tools read. A thread that panicked while holding the lock leaves
/// them intact, so a poisoned lock is reported and the records are still
/// returned rather than replaced by an empty set.
fn read_store<T>(store: &std::sync::Mutex<ThreadStore>, read: impl FnOnce(&ThreadStore) -> T) -> T {
    let guard = store.lock().unwrap_or_else(|poisoned| {
        tracing::warn!("conversation store lock was poisoned; reading its call records anyway");
        poisoned.into_inner()
    });
    read(&guard)
}

// ── SessionBundle ─────────────────────────────────────────────────────────────

/// All the moving parts of one live kernel session.
///
/// Owns the [`ErasedRuntime`] (keeping the consumer task alive), the cheap
/// [`RuntimeHandle`] for posting events and subscribing to observations, and
/// the [`KernelChannels`] carrying user-question / approval requests.
pub struct SessionBundle {
    /// The running kernel. Dropping it shuts the session down.
    pub runtime: ErasedRuntime,
    /// Cheap, cloneable handle for posting events / subscribing to UiEvents.
    pub handle: RuntimeHandle,
    /// Question / approval request receivers for the frontend.
    pub channels: KernelChannels,
    /// MCP manager for the session. Frontends that display MCP slash-commands
    /// or toast notifications should call `McpManager::tools()` after startup
    /// and subscribe to `mcp_event_rx` for server events.
    pub mcp_manager: Arc<McpManager>,
    /// Receiver for MCP server events (tools changed, server health, etc.).
    /// Consume in the frontend or drop to silence.
    pub mcp_event_rx: mpsc::Receiver<McpEvent>,
}

/// The signal that hands a running turn what the person sent.
fn steer_signal(text: String, attachments: Vec<String>) -> Event {
    Event::Internal(sven_hsm::InternalEvent::Custom {
        name: sven_machines::machines::loop_core::STEER_SIGNAL.to_string(),
        payload: serde_json::json!({ "text": text, "attachments": attachments }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_hsm::ApprovalId;

    /// The records of what the gate decided are evidence of what an agent was
    /// allowed to do, so a store whose lock was poisoned by a panicking thread
    /// still hands over what it holds instead of reporting nothing.
    #[test]
    fn records_are_read_from_a_poisoned_store() {
        let store = Arc::new(std::sync::Mutex::new(ThreadStore::new()));
        store
            .lock()
            .unwrap()
            .record_memory_retrieval(atif::MemoryRetrieval {
                call_id: "call_a".into(),
                query: "q".into(),
                space_ids: Vec::new(),
                generation_id: "g".into(),
                snapshot_id: None,
                results: Vec::new(),
            });
        let poisoner = Arc::clone(&store);
        let _ = std::thread::spawn(move || {
            let _held = poisoner.lock().unwrap();
            panic!("poison the store");
        })
        .join();
        assert!(store.is_poisoned());

        let retrievals = read_store(&store, |store| store.memory_retrievals().to_vec());
        assert_eq!(retrievals.len(), 1);
        assert_eq!(retrievals[0].call_id, "call_a");
    }

    /// When the sub-agent's request is given up (the session that sent it
    /// ended), the gate sees its reply channel close and can withdraw the
    /// prompt; and the prompt shows the call it gates and what it does.
    #[tokio::test]
    async fn a_given_up_sub_agent_request_is_withdrawn_from_the_gate() {
        use sven_tool_api::PermissionRequester as _;
        let (approvals, mut gate) = mpsc::channel(4);
        let approver = GateApprover::new(approvals);
        let call = sven_tool_api::ToolCall {
            id: "c".into(),
            name: "shell".into(),
            args: serde_json::json!({"command": "make"}),
        };
        let mut asking =
            Box::pin(approver.request_permission(&call, sven_hsm::ToolCapability::ExecuteShell));
        let mut request = tokio::select! {
            request = gate.recv() => request.expect("the gate is asked"),
            _ = &mut asking => panic!("answered before anyone was asked"),
        };
        assert_eq!(request.capability, sven_hsm::ToolCapability::ExecuteShell);
        assert_eq!(
            request.call.as_ref().map(|c| c.args["command"].clone()),
            Some("make".into())
        );
        drop(asking);
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            request.reply_tx.closed(),
        )
        .await
        .expect("the prompt is withdrawn");
    }

    /// A session nobody is at never waits for a person: a question is
    /// answered at once, saying that no user is available.
    #[tokio::test]
    async fn an_unattended_question_is_answered_at_once_with_the_no_user_answer() {
        let (question_tx, question_rx) = mpsc::channel(4);
        let (approval_tx, approval_rx) = mpsc::channel(4);
        tokio::spawn(
            KernelChannels {
                question_rx,
                approval_rx,
            }
            .answer_unattended(),
        );
        let (reply_tx, reply_rx) = oneshot::channel();
        question_tx
            .send(UserQuestion {
                prompt: "which database?".into(),
                reply_tx,
            })
            .await
            .expect("queued");
        let answer = tokio::time::timeout(std::time::Duration::from_secs(15), reply_rx)
            .await
            .expect("answered without waiting for anyone")
            .expect("a reply");
        assert_eq!(answer, sven_tool_api::NO_USER_ANSWER);

        let (reply_tx, reply_rx) = oneshot::channel();
        approval_tx
            .send(ApprovalRequest {
                approval_id: sven_hsm::ApprovalId::new(),
                capability: ToolCapability::ExecuteShell,
                description: "rm -rf build".into(),
                call: None,
                reply_tx,
            })
            .await
            .expect("queued");
        let approved = tokio::time::timeout(std::time::Duration::from_secs(15), reply_rx)
            .await
            .expect("answered at once")
            .expect("a reply");
        assert!(!approved, "nobody approves on an absent person's behalf");
    }

    /// The seam's whole reason for existing: the host decides, and it may
    /// take as long as a person does. The responder here holds both reply
    /// channels and answers only after both gates have arrived, which a
    /// synchronous answerer could not do.
    #[tokio::test]
    async fn forward_to_hands_both_gate_kinds_over_and_the_host_answers_when_it_likes() {
        let (question_tx, question_rx) = mpsc::channel(4);
        let (approval_tx, approval_rx) = mpsc::channel(4);
        let channels = KernelChannels {
            question_rx,
            approval_rx,
        };

        let held: Arc<std::sync::Mutex<Vec<HumanGate>>> = Arc::new(std::sync::Mutex::new(vec![]));
        let sink = Arc::clone(&held);
        let forwarding = tokio::spawn(
            channels.forward_to(Arc::new(move |gate| sink.lock().unwrap().push(gate))),
        );

        let (q_reply_tx, q_reply_rx) = oneshot::channel();
        question_tx
            .send(UserQuestion {
                prompt: "which account?".into(),
                reply_tx: q_reply_tx,
            })
            .await
            .expect("queued");
        let (a_reply_tx, a_reply_rx) = oneshot::channel();
        approval_tx
            .send(ApprovalRequest {
                approval_id: ApprovalId::new(),
                capability: ToolCapability::ReadFile,
                description: "delete the account".into(),
                call: None,
                reply_tx: a_reply_tx,
            })
            .await
            .expect("queued");

        // Both gates reach the host before either is answered.
        let gates = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if held.lock().unwrap().len() == 2 {
                    return std::mem::take(&mut *held.lock().unwrap());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both gates forwarded");

        for gate in gates {
            match gate {
                HumanGate::Question { prompt, reply_tx } => {
                    assert_eq!(prompt, "which account?");
                    reply_tx.send("the second one".into()).expect("answered");
                }
                HumanGate::Approval {
                    prompt, reply_tx, ..
                } => {
                    assert_eq!(prompt, "delete the account");
                    reply_tx.send(false).expect("answered");
                }
            }
        }

        assert_eq!(q_reply_rx.await.expect("a reply"), "the second one");
        assert!(
            !a_reply_rx.await.expect("a reply"),
            "the host's DENIAL is what reaches the kernel -- the point of this \
             seam is that no default is substituted for it"
        );

        drop(question_tx);
        drop(approval_tx);
        forwarding.await.expect("returns once both channels close");
    }
}
