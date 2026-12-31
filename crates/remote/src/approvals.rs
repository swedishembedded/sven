// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Tool calls a session asks permission for, asked of the server.
//!
//! A tool whose policy is to ask before it runs would otherwise run unasked
//! on a host nobody is watching: the person driving the session is at the
//! server's interface, not this terminal. Each such call is sent up as
//! `ToolNeedsApproval` and waits for the server's `ApproveTool` or
//! `DenyTool`. A call nobody answers within [`APPROVAL_TIMEOUT`] is denied:
//! silence is never consent.
//!
//! Each request names the turn it belongs to ([`TurnAuthority`]): the answer
//! the server showed for the input that started it, so the server judges it
//! by that turn, never by whichever it is answering when the request
//! arrives. A turn someone other than the owner started asks about every
//! call, a tool that would run unasked included.
//!
//! A loop run's step agents ask the same way, naming the run instead of an
//! answer ([`LoopStepApprovals`]). The run's capability ceiling still bounds
//! every call: an approval only decides whether an allowed call runs, and a
//! server-relayed one is no security boundary.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_control::ControlEvent;
use sven_hsm::ToolCapability;
use sven_tool_api::{Permission, PermissionRequester, ToolCall};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

/// How long a call waits for an answer before it is denied.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);

/// The calls of one session waiting for an answer, by call id.
#[derive(Clone, Default)]
pub struct PendingApprovals(Arc<Mutex<HashMap<String, oneshot::Sender<Permission>>>>);

impl PendingApprovals {
    /// Answers call `call_id`; a denial's reason is passed on to the agent.
    /// False when nothing was waiting for it (already answered, timed out, or
    /// never asked).
    pub fn decide(&self, call_id: &str, answer: Permission) -> bool {
        let waiting = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(call_id);
        waiting.is_some_and(|waiting| waiting.send(answer).is_ok())
    }

    /// Whether a call waits for the person's answer.
    pub fn any_waiting(&self) -> bool {
        !self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    fn wait(&self, call_id: &str) -> oneshot::Receiver<Permission> {
        let (answer, waiting) = oneshot::channel();
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(call_id.to_string(), answer);
        waiting
    }

    fn forget(&self, call_id: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(call_id);
    }
}

/// The turn a session runs: the answer it writes, and whether it puts every
/// tool call to the server. Set by the session as each turn starts, read by
/// its requester as each call asks.
#[derive(Clone, Default)]
pub struct TurnAuthority(Arc<Mutex<Turn>>);

/// What [`TurnAuthority`] holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub answer_id: Option<String>,
    pub ask_every_tool: bool,
}

impl TurnAuthority {
    pub fn set(&self, turn: Turn) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = turn;
    }

    pub fn get(&self) -> Turn {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Why a call did not run although nobody refused it: what the agent may do next is another thing for each.
const NOT_ASKED: &str =
    "the question whether it may run could not be sent, and nobody refused it. \
                         Make the call again";
const WITHDRAWN: &str = "the question whether it may run was withdrawn before anybody answered it";

fn unanswered(waited: Duration) -> String {
    format!(
        "nobody answered the question whether it may run within {} s, and nobody refused it. Say \
         what waits for the person, and make the call again when they are back",
        waited.as_secs()
    )
}

/// Asks the server about one session's calls.
pub struct RemoteApprovals {
    pub(crate) session_id: Uuid,
    pub(crate) pending: PendingApprovals,
    /// Where the request goes: the host's uploader.
    pub(crate) ask: mpsc::Sender<ControlEvent>,
    pub(crate) timeout: Duration,
    /// The turn the calls belong to.
    pub(crate) turn: TurnAuthority,
    /// The loop run the calls belong to, for a run's step agents.
    pub(crate) run: Option<String>,
    /// Calls the server already approved: one asked of it twice (by the
    /// session's approval mode, then by the tool registry under
    /// [`Turn::ask_every_tool`]) is not asked again.
    pub(crate) approved: Arc<Mutex<HashSet<String>>>,
}

#[async_trait::async_trait]
impl PermissionRequester for RemoteApprovals {
    async fn request_permission(&self, call: &ToolCall, capability: ToolCapability) -> bool {
        self.decide(call, capability).await == Permission::Allowed
    }

    async fn decide(&self, call: &ToolCall, _capability: ToolCapability) -> Permission {
        if self
            .approved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&call.id)
        {
            return Permission::Allowed;
        }
        let answer = self.pending.wait(&call.id);
        let request = ControlEvent::ToolNeedsApproval {
            session_id: self.session_id,
            call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: call.args.clone(),
            answer_id: self.turn.get().answer_id,
            run: self.run.clone(),
        };
        let short = &self.session_id.to_string()[..8];
        crate::console::say!(
            "[{short}]   {} call {} waits for approval in the conversation",
            crate::printable::printable(&call.name),
            crate::printable::call_id(&call.id)
        );
        if self.ask.send(request).await.is_err() {
            self.pending.forget(&call.id);
            return Permission::Denied {
                reason: Some(NOT_ASKED.to_string()),
            };
        }
        let answered = tokio::time::timeout(self.timeout, answer).await;
        let outcome = match &answered {
            Ok(Ok(Permission::Allowed)) => "approved".to_string(),
            Ok(Ok(Permission::Denied { .. })) => "denied".to_string(),
            Ok(Err(_)) => "withdrawn".to_string(),
            Err(_) => format!("not answered in {}s; denied", self.timeout.as_secs()),
        };
        crate::console::say!(
            "[{short}]   {} call {} {outcome}",
            crate::printable::printable(&call.name),
            crate::printable::call_id(&call.id)
        );
        match answered {
            Ok(Ok(answer)) => {
                if answer == Permission::Allowed {
                    self.approved
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(call.id.clone());
                }
                answer
            }
            Ok(Err(_)) => {
                self.pending.forget(&call.id);
                Permission::Denied {
                    reason: Some(WITHDRAWN.to_string()),
                }
            }
            Err(_) => {
                self.pending.forget(&call.id);
                Permission::Denied {
                    reason: Some(unanswered(self.timeout)),
                }
            }
        }
    }

    fn asks_every_call(&self) -> bool {
        self.turn.get().ask_every_tool
    }
}

/// The requester of a loop run: a call of the harness's own reserved tools
/// (the gates and commands the loop's revision declares, accepted with it)
/// runs unasked; every call a step's agent makes is put to `inner`, the
/// session's requester for the run, as a turn's would be. The model is
/// never offered a reserved tool.
pub struct LoopStepApprovals(pub Arc<dyn PermissionRequester>);

#[async_trait::async_trait]
impl PermissionRequester for LoopStepApprovals {
    async fn request_permission(&self, call: &ToolCall, capability: ToolCapability) -> bool {
        self.decide(call, capability).await == Permission::Allowed
    }

    async fn decide(&self, call: &ToolCall, capability: ToolCapability) -> Permission {
        if sven_harness_spec::RESERVED_TOOLS.contains(&call.name.as_str()) {
            return Permission::Allowed;
        }
        self.0.decide(call, capability).await
    }

    fn asks_every_call(&self) -> bool {
        self.0.asks_every_call()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requester(timeout: Duration) -> (RemoteApprovals, mpsc::Receiver<ControlEvent>) {
        let (ask, asked) = mpsc::channel(4);
        let approvals = RemoteApprovals {
            session_id: Uuid::new_v4(),
            pending: PendingApprovals::default(),
            ask,
            timeout,
            turn: TurnAuthority::default(),
            run: None,
            approved: Arc::default(),
        };
        (approvals, asked)
    }

    fn call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "shell".into(),
            args: serde_json::json!({"command": "rm -rf build"}),
        }
    }

    #[tokio::test]
    async fn a_call_runs_only_when_the_server_approves_it() {
        for approve in [true, false] {
            let (approvals, mut asked) = requester(Duration::from_secs(5));
            let pending = approvals.pending.clone();
            let decision = tokio::spawn(async move {
                approvals
                    .request_permission(&call("c1"), ToolCapability::ExecuteShell)
                    .await
            });
            match asked.recv().await.expect("asked") {
                ControlEvent::ToolNeedsApproval {
                    call_id, tool_name, ..
                } => {
                    assert_eq!((call_id.as_str(), tool_name.as_str()), ("c1", "shell"));
                }
                other => panic!("expected ToolNeedsApproval, got {other:?}"),
            }
            assert!(pending.decide(
                "c1",
                if approve {
                    Permission::Allowed
                } else {
                    Permission::Denied { reason: None }
                }
            ));
            assert_eq!(decision.await.unwrap(), approve);
            assert!(
                !pending.decide("c1", Permission::Allowed),
                "an answered call takes no second answer"
            );
        }
    }

    /// Spec: a denial's reason from the server reaches the agent's tool call.
    #[tokio::test]
    async fn a_denial_carries_its_reason() {
        let (approvals, mut asked) = requester(Duration::from_secs(5));
        let pending = approvals.pending.clone();
        let decision = tokio::spawn(async move {
            approvals
                .decide(&call("c4"), ToolCapability::WriteFile)
                .await
        });
        asked.recv().await.expect("asked");
        assert!(pending.decide(
            "c4",
            Permission::Denied {
                reason: Some("use a model that keeps no data".into())
            }
        ));
        assert_eq!(
            decision.await.unwrap(),
            Permission::Denied {
                reason: Some("use a model that keeps no data".into())
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_nobody_answers_is_denied() {
        let (approvals, mut asked) = requester(APPROVAL_TIMEOUT);
        let pending = approvals.pending.clone();
        let decision = tokio::spawn(async move {
            approvals
                .decide(&call("c2"), ToolCapability::ExecuteShell)
                .await
        });
        asked.recv().await.expect("asked");
        // Silence is not consent, and it is no refusal either: the agent is told which of the two it was.
        let Permission::Denied { reason: Some(why) } = decision.await.unwrap() else {
            panic!("an unanswered call must not run");
        };
        assert!(
            why.contains("nobody answered") && why.contains("nobody refused"),
            "{why}"
        );
        assert!(
            !pending.decide("c2", Permission::Allowed),
            "a late answer finds nothing waiting"
        );
    }

    /// Spec: a request names the answer of the turn it belongs to, a turn
    /// someone other than the owner started asks about every call, and a
    /// call the server approved is not asked about again.
    #[tokio::test]
    async fn a_request_names_its_turn_and_a_shared_turn_asks_every_call() {
        let (approvals, mut asked) = requester(Duration::from_secs(5));
        assert!(
            !approvals.asks_every_call(),
            "the owner's turn asks as its tools say"
        );
        approvals.turn.set(Turn {
            answer_id: Some("a1".into()),
            ask_every_tool: true,
        });
        assert!(approvals.asks_every_call());
        let pending = approvals.pending.clone();
        let approvals = Arc::new(approvals);
        let asking = approvals.clone();
        let decision = tokio::spawn(async move {
            asking
                .request_permission(&call("c3"), ToolCapability::ReadFile)
                .await
        });
        match asked.recv().await.expect("asked") {
            ControlEvent::ToolNeedsApproval { answer_id, .. } => {
                assert_eq!(answer_id.as_deref(), Some("a1"));
            }
            other => panic!("expected ToolNeedsApproval, got {other:?}"),
        }
        assert!(pending.decide("c3", Permission::Allowed));
        assert!(decision.await.unwrap());
        // Asked again (the registry after the approval mode): not put twice.
        assert!(
            approvals
                .request_permission(&call("c3"), ToolCapability::ReadFile)
                .await
        );
        assert!(
            asked.try_recv().is_err(),
            "an approved call is not asked twice"
        );
    }
}
