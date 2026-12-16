// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing what agents are really
// doing on the machines that run them, for its clients. If your team needs
// expertise in agent execution telemetry and capacity measurement then you
// can procure our services by sending an email to info@swedishembedded.com.
//! What a host's sessions are doing, as a server counts it: one
//! [`Activity`] event for each step of an execution (version
//! [`TELEMETRY_CONTRACT`] of the contract), and a [`HostStatus`] with every
//! event upload.
//!
//! **Activity events** (`{"type": "activity", ...}` among a batch's events)
//! say when an execution (a turn) starts and ends and how
//! ([`Outcome`], with a stable [`FailureReason`] for a failure), when each
//! model request, tool call and sub-agent inside it starts and ends, when it
//! waits for the person, and which operations a restart interrupted. They
//! carry no content: no text, tool name, argument, path or command. An
//! execution is named by `(run, session_id, execution)`: `execution` grows
//! with every execution of the host's run. `seq` grows with every activity
//! event of the run, so it grows strictly within each session too (with
//! gaps): with the batch's `run` it tells a resent event from a new one.
//!
//! **Status** (the batch's `status`) is the host as it is when the batch is
//! sent: what is active, the last meaningful activity, and, where the
//! platform can say, what sven's own process tree uses. Periodic traffic
//! (uploads, heartbeats, this status, usage reports, presence renewals) is
//! never meaningful activity.
//!
//! A server that predates either ignores them: an event type it does not know
//! is skipped, and a batch field it does not know is dropped.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::presence::ClientKind;

/// The version of the telemetry contract this build writes.
pub const TELEMETRY_CONTRACT: u32 = 1;

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    ExecutionStarted,
    /// With its `outcome`, a `reason` when it failed, and `duration_ms`.
    ExecutionEnded,
    ModelRequestStarted,
    /// With its `outcome` and `duration_ms`.
    ModelRequestEnded,
    ToolStarted,
    /// With its `outcome` and `duration_ms`.
    ToolEnded,
    SubagentStarted,
    /// With its `outcome` and `duration_ms`.
    SubagentEnded,
    /// The execution waits for the person: a question, or a tool call to
    /// allow.
    AwaitingInput,
    /// An operation a restart of the host cut off (`operation`), and whether
    /// it is `resumable` (repeating it changes nothing outside the run).
    Interrupted,
    /// A kind a later release added.
    #[serde(other)]
    Unknown,
}

/// How an execution or an operation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    /// The person stopped it.
    Cancelled,
    /// It failed: `reason` says how.
    Failed,
    /// It never ended: its execution ended first, or the host restarted.
    Interrupted,
    #[serde(other)]
    Unknown,
}

/// Why something failed: a stable code, never the error's wording (which can
/// echo what the person or the model wrote).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    /// The model request failed (the provider, the network, a refusal).
    ModelError,
    /// A tool call ended in error.
    ToolError,
    /// The agent failed outside a model request.
    AgentError,
    /// A sub-agent failed.
    SubagentError,
    /// The host restarted while it ran.
    HostRestart,
    /// The host's document processing budget refused a document conversion
    /// (the limit a server sets, [`crate::limits`]).
    DocumentBudget,
    #[serde(other)]
    Unknown,
}

/// An operation an [`ActivityKind::Interrupted`] event names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    ModelRequest,
    Tool,
    #[serde(other)]
    Unknown,
}

/// One activity event of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub session_id: Uuid,
    /// The execution within the host's run; 0 for an event of none (an
    /// interruption found as the session opens).
    pub execution: u64,
    /// Grows with every activity event of the run.
    pub seq: u64,
    /// When, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    pub kind: ActivityKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FailureReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Operation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumable: Option<bool>,
}

/// What is active on a host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveFlags {
    /// An execution runs.
    pub agent_task: bool,
    /// A tool call runs.
    pub tool: bool,
    /// A terminal the server opened is open.
    pub terminal: bool,
    /// A background command of a session runs.
    pub background: bool,
}

/// What sven's own process tree uses: this process and every process it
/// started that still runs, each counted once. The host's container or
/// cgroup accounting, where there is one, is the authority; this is what
/// sven can see of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProcessResources {
    Available {
        /// CPU in thousandths of a core, averaged since the previous
        /// measurement.
        cpu_millicores: u64,
        /// Resident memory.
        memory_bytes: u64,
        /// Processes in the tree, this one included.
        processes: u32,
    },
    /// Not measured, and why: `unsupported_platform` or `unreadable`.
    Unavailable { reason: String },
}

/// The host as it is when an upload is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatus {
    /// [`TELEMETRY_CONTRACT`].
    pub contract: u32,
    /// The sven release that wrote it.
    pub version: String,
    pub client: ClientKind,
    /// When, in milliseconds since the Unix epoch.
    pub observed_at_ms: u64,
    /// The last meaningful activity: an activity event, a message or input
    /// from the person, terminal output, a background command starting or
    /// ending. None before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_meaningful_activity_ms: Option<u64>,
    pub active: ActiveFlags,
    /// Executions running.
    pub executions_active: u32,
    /// Sub-agents running.
    pub subagents_active: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessResources>,
}

/// The most tool calls, sub-agents and terminals the tracker keeps per
/// session or host; beyond it they are not tracked, so a misbehaving stream
/// cannot grow its memory.
const MOST_TRACKED: usize = 1024;

/// Whose and when an activity event is.
#[derive(Clone, Copy)]
struct At {
    session: Uuid,
    execution: u64,
    now_ms: u64,
}

/// One running execution.
#[derive(Debug)]
struct Execution {
    number: u64,
    started_ms: u64,
    model_since: Option<u64>,
    tools: HashMap<String, u64>,
    subagents: HashMap<String, u64>,
    failure: Option<FailureReason>,
    cancelled: bool,
}

/// Turns the events a host uploads into [`Activity`] events and its
/// [`HostStatus`]. Pure: the caller says what time it is.
#[derive(Debug, Default)]
pub struct ActivityTracker {
    last_seq: u64,
    last_execution: u64,
    running: HashMap<Uuid, Execution>,
    terminals: HashSet<String>,
    background: HashSet<Uuid>,
    last_meaningful_ms: Option<u64>,
}

impl ActivityTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The activity events `event`, uploaded at `now_ms`, makes.
    pub fn observe(&mut self, event: &crate::ControlEvent, now_ms: u64) -> Vec<Activity> {
        use crate::ControlEvent as E;
        let mut out = Vec::new();
        match event {
            E::SessionState { session_id, state } => {
                if *state == crate::SessionState::Running {
                    self.start(*session_id, now_ms, &mut out);
                } else {
                    let cancelled = *state == crate::SessionState::Cancelled;
                    self.end(*session_id, now_ms, cancelled, &mut out);
                }
            }
            E::Session {
                session_id, event, ..
            } => self.session_event(*session_id, event, now_ms, &mut out),
            E::ToolNeedsApproval { session_id, .. } => {
                if let Some(number) = self.running.get(session_id).map(|e| e.number) {
                    out.push(self.stamp(*session_id, number, now_ms, ActivityKind::AwaitingInput));
                }
            }
            E::TerminalOutput { terminal_id, .. } => {
                if self.terminals.len() < MOST_TRACKED {
                    self.terminals.insert(terminal_id.clone());
                }
                self.last_meaningful_ms = Some(now_ms);
            }
            E::TerminalExited { terminal_id, .. } => {
                self.terminals.remove(terminal_id);
                self.last_meaningful_ms = Some(now_ms);
            }
            _ => {}
        }
        if !out.is_empty() {
            self.last_meaningful_ms = Some(now_ms);
        }
        out
    }

    /// Background commands of `session` run (`true`) or none does any more.
    pub fn background(&mut self, session: Uuid, running: bool, now_ms: u64) {
        let changed = if running {
            self.background.len() < MOST_TRACKED && self.background.insert(session)
        } else {
            self.background.remove(&session)
        };
        if changed {
            self.last_meaningful_ms = Some(now_ms);
        }
    }

    /// The event saying that a restart of the host cut off `operation` of
    /// `session`, found as the session opened again.
    pub fn interrupted(
        &mut self,
        session: Uuid,
        operation: Operation,
        resumable: bool,
        now_ms: u64,
    ) -> Activity {
        let mut event = self.stamp(session, 0, now_ms, ActivityKind::Interrupted);
        event.operation = Some(operation);
        event.resumable = Some(resumable);
        event.outcome = Some(Outcome::Interrupted);
        event.reason = Some(FailureReason::HostRestart);
        event
    }

    /// The host's status at `now_ms`.
    #[must_use]
    pub fn status(
        &self,
        client: ClientKind,
        version: &str,
        now_ms: u64,
        process: Option<ProcessResources>,
    ) -> HostStatus {
        let tools = self.running.values().any(|e| !e.tools.is_empty());
        let subagents: usize = self.running.values().map(|e| e.subagents.len()).sum();
        HostStatus {
            contract: TELEMETRY_CONTRACT,
            version: version.to_string(),
            client,
            observed_at_ms: now_ms,
            last_meaningful_activity_ms: self.last_meaningful_ms,
            active: ActiveFlags {
                agent_task: !self.running.is_empty(),
                tool: tools,
                terminal: !self.terminals.is_empty(),
                background: !self.background.is_empty(),
            },
            executions_active: u32::try_from(self.running.len()).unwrap_or(u32::MAX),
            subagents_active: u32::try_from(subagents).unwrap_or(u32::MAX),
            process,
        }
    }

    fn stamp(
        &mut self,
        session: Uuid,
        execution: u64,
        now_ms: u64,
        kind: ActivityKind,
    ) -> Activity {
        self.last_seq += 1;
        Activity {
            session_id: session,
            execution,
            seq: self.last_seq,
            at_ms: now_ms,
            kind,
            outcome: None,
            reason: None,
            duration_ms: None,
            operation: None,
            resumable: None,
        }
    }

    fn ended(
        &mut self,
        At {
            session,
            execution,
            now_ms,
        }: At,
        kind: ActivityKind,
        since_ms: u64,
        outcome: Outcome,
        reason: Option<FailureReason>,
    ) -> Activity {
        let mut event = self.stamp(session, execution, now_ms, kind);
        event.outcome = Some(outcome);
        event.reason = reason;
        event.duration_ms = Some(now_ms.saturating_sub(since_ms));
        event
    }

    fn start(&mut self, session: Uuid, now_ms: u64, out: &mut Vec<Activity>) {
        if self.running.contains_key(&session) {
            return;
        }
        self.last_execution += 1;
        let number = self.last_execution;
        self.running.insert(
            session,
            Execution {
                number,
                started_ms: now_ms,
                // A turn opens with a model request.
                model_since: Some(now_ms),
                tools: HashMap::new(),
                subagents: HashMap::new(),
                failure: None,
                cancelled: false,
            },
        );
        out.push(self.stamp(session, number, now_ms, ActivityKind::ExecutionStarted));
        out.push(self.stamp(session, number, now_ms, ActivityKind::ModelRequestStarted));
    }

    fn end(&mut self, session: Uuid, now_ms: u64, cancelled: bool, out: &mut Vec<Activity>) {
        let Some(execution) = self.running.remove(&session) else {
            return;
        };
        let number = execution.number;
        let cancelled = cancelled || execution.cancelled;
        // What it left running ended with it.
        let open = if cancelled {
            Outcome::Cancelled
        } else {
            Outcome::Interrupted
        };
        // A model request still open at the end is the turn's last answer,
        // whose end a provider did not report on its own.
        if let Some(since) = execution.model_since {
            let outcome = if cancelled {
                Outcome::Cancelled
            } else {
                Outcome::Completed
            };
            out.push(self.ended(
                At {
                    session,
                    execution: number,
                    now_ms,
                },
                ActivityKind::ModelRequestEnded,
                since,
                outcome,
                None,
            ));
        }
        let mut tools: Vec<u64> = execution.tools.values().copied().collect();
        tools.sort_unstable();
        for since in tools {
            out.push(self.ended(
                At {
                    session,
                    execution: number,
                    now_ms,
                },
                ActivityKind::ToolEnded,
                since,
                open,
                None,
            ));
        }
        let mut subagents: Vec<u64> = execution.subagents.values().copied().collect();
        subagents.sort_unstable();
        for since in subagents {
            out.push(self.ended(
                At {
                    session,
                    execution: number,
                    now_ms,
                },
                ActivityKind::SubagentEnded,
                since,
                open,
                None,
            ));
        }
        let (outcome, reason) = match (cancelled, execution.failure) {
            (true, _) => (Outcome::Cancelled, None),
            (false, Some(reason)) => (Outcome::Failed, Some(reason)),
            (false, None) => (Outcome::Completed, None),
        };
        out.push(self.ended(
            At {
                session,
                execution: number,
                now_ms,
            },
            ActivityKind::ExecutionEnded,
            execution.started_ms,
            outcome,
            reason,
        ));
    }

    fn session_event(
        &mut self,
        session: Uuid,
        event: &sven_vocab::SessionEvent,
        now_ms: u64,
        out: &mut Vec<Activity>,
    ) {
        use sven_vocab::{SessionEvent as S, SubagentUpdate};
        if matches!(event, S::UserMessage(_) | S::QuestionAnswer { .. }) {
            // The person, from another client.
            self.last_meaningful_ms = Some(now_ms);
        }
        let Some(execution) = self.running.get_mut(&session) else {
            return;
        };
        let number = execution.number;
        match event {
            S::ToolCallStarted(call) => {
                let model = execution.model_since.take();
                let tracked = execution.tools.len() < MOST_TRACKED;
                if tracked {
                    execution.tools.insert(call.id.clone(), now_ms);
                }
                if let Some(since) = model {
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::ModelRequestEnded,
                        since,
                        Outcome::Completed,
                        None,
                    ));
                }
                if tracked {
                    out.push(self.stamp(session, number, now_ms, ActivityKind::ToolStarted));
                }
            }
            S::ToolCallFinished {
                call_id,
                tool_name,
                output,
                is_error,
                ..
            } => {
                let started = execution.tools.remove(call_id);
                let subagent = execution.subagents.remove(call_id);
                // Its results go back to the model: the next request.
                let asks_again = execution.tools.is_empty() && execution.model_since.is_none();
                if asks_again {
                    execution.model_since = Some(now_ms);
                }
                if let Some(since) = subagent {
                    let (outcome, reason) = failed_if(*is_error, FailureReason::SubagentError);
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::SubagentEnded,
                        since,
                        outcome,
                        reason,
                    ));
                }
                if let Some(since) = started {
                    let (outcome, reason) = failed_if(*is_error, tool_failure(tool_name, output));
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::ToolEnded,
                        since,
                        outcome,
                        reason,
                    ));
                }
                if asks_again {
                    out.push(self.stamp(
                        session,
                        number,
                        now_ms,
                        ActivityKind::ModelRequestStarted,
                    ));
                }
            }
            S::TokenUsage {
                breakdown: Some(_), ..
            }
            | S::ResponseSampled(_) => {
                if let Some(since) = execution.model_since.take() {
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::ModelRequestEnded,
                        since,
                        Outcome::Completed,
                        None,
                    ));
                }
            }
            S::SubagentStarted { call_id, .. } => {
                if execution.subagents.len() < MOST_TRACKED {
                    execution.subagents.insert(call_id.clone(), now_ms);
                    out.push(self.stamp(session, number, now_ms, ActivityKind::SubagentStarted));
                }
            }
            S::SubagentEvent {
                call_id, update, ..
            } => {
                let failed = match update {
                    SubagentUpdate::Finished { .. } => false,
                    SubagentUpdate::Failed { .. } => true,
                    _ => return,
                };
                if let Some(since) = execution.subagents.remove(call_id) {
                    let (outcome, reason) = failed_if(failed, FailureReason::SubagentError);
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::SubagentEnded,
                        since,
                        outcome,
                        reason,
                    ));
                }
            }
            S::Question { .. } => {
                out.push(self.stamp(session, number, now_ms, ActivityKind::AwaitingInput));
            }
            S::Error(_) => {
                let request = execution.model_since.take();
                let reason = if request.is_some() {
                    FailureReason::ModelError
                } else {
                    FailureReason::AgentError
                };
                execution.failure = Some(reason);
                if let Some(since) = request {
                    out.push(self.ended(
                        At {
                            session,
                            execution: number,
                            now_ms,
                        },
                        ActivityKind::ModelRequestEnded,
                        since,
                        Outcome::Failed,
                        Some(reason),
                    ));
                }
            }
            S::Aborted { .. } => execution.cancelled = true,
            _ => {}
        }
    }
}

/// Why a tool call that ended in error failed: a conversion the document
/// budget refused says so by the stable start of its result, which the tool
/// writes before it reads anything; any other is a tool error.
fn tool_failure(tool_name: &str, output: &str) -> FailureReason {
    if tool_name == "document_convert" && output.starts_with(sven_vocab::DOCUMENT_BUDGET_REFUSED) {
        FailureReason::DocumentBudget
    } else {
        FailureReason::ToolError
    }
}

fn failed_if(failed: bool, reason: FailureReason) -> (Outcome, Option<FailureReason>) {
    if failed {
        (Outcome::Failed, Some(reason))
    } else {
        (Outcome::Completed, None)
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
