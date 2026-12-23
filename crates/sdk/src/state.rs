// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! An agent reduced to the bytes needed to bring it back.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sven_hsm::Snapshot;
use sven_model::{Message, MessageContent, Role};
use sven_vocab::CompactionRecord;

use crate::meter::Metered;
use crate::method::repair_excerpt;
use crate::run::{Approval, RunId};

/// A suspended agent: everything needed to resume it, and nothing that cannot
/// outlive the process that made it.
///
/// Holds no connections, channels, executors or registries - those belong to
/// the [`Engine`](crate::Engine) that resumes it, which is why a state
/// suspended by one engine can be resumed by any other engine configured to
/// run the same mode.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentState {
    /// The format this state was written in; see [`AgentState::CURRENT_VERSION`].
    /// Absent from states written before states were versioned, which read
    /// as version 0.
    #[serde(default)]
    pub(crate) version: u32,
    /// Which machine this agent runs.
    pub(crate) mode: String,
    /// The conversation so far.
    pub(crate) history: Vec<Message>,
    /// The stable role this agent plays, rendered as its system prompt.
    ///
    /// Belongs to the agent rather than to any one call, which is what lets it
    /// sit in the cacheable prefix of every prompt the agent sends.
    #[serde(default)]
    pub(crate) role: Option<String>,
    /// The kernel state the last step ended in.
    ///
    /// `None` for an agent that has not run yet, which resumes from its
    /// machine's initial state.
    pub(crate) kernel: Option<Snapshot>,
    /// The model the last step ran on, for the trajectory.
    #[serde(default)]
    pub(crate) model: Option<String>,
    /// The tools the last step offered the model, as ATIF tool definitions.
    #[serde(default)]
    pub(crate) tools: Vec<serde_json::Value>,
    /// Every compaction that replaced the front of `history`, oldest first.
    ///
    /// The history holds only what survived them, so this is the only trace
    /// that the conversation was once longer.
    #[serde(default)]
    pub(crate) compactions: Vec<CompactionRecord>,
    /// The whole conversation as it happened, append-only: unlike `history`,
    /// which is what the model reads next and shrinks when a compaction
    /// replaces its front, nothing is ever removed from the record. The
    /// trajectory is built from it, because a training or evaluation record
    /// must hold every step the agent took, not the summary that replaced
    /// them. Empty in a state written before the record existed; the first
    /// run then starts it from the history.
    #[serde(default)]
    pub(crate) record: Vec<Message>,
    /// Where in `record` each compaction fired: it replaced the model's view
    /// of the messages before that position.
    #[serde(default)]
    pub(crate) compaction_marks: Vec<CompactionMark>,
    /// Where in `record` a request stopped extending the conversation it
    /// sent before (a rewritten system prompt, tool list or history), with
    /// what replaced the history.
    #[serde(default)]
    pub(crate) rewrite_marks: Vec<RewriteMark>,
    /// The revision the agent's working directory held when its first run
    /// started (its repository's HEAD and whether the tree differed); `None`
    /// outside a git repository, or for an agent that has not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workspace_revision: Option<sven_workspace::WorkspaceRevision>,
    /// The model's raw argument text, by call id, for tool calls whose
    /// arguments were not valid JSON (the history holds those calls with
    /// `{}`).
    #[serde(default)]
    pub(crate) unparsed_arguments: BTreeMap<String, String>,
    /// What the permission gate decided about each call, by the model's call
    /// id, with any argument violations a schema check found. Kept beside the
    /// history because that is where the calls are.
    #[serde(default)]
    pub(crate) gate_decisions: Vec<atif::GateDecision>,
    /// What each memory retrieval the agent's tools made returned, oldest
    /// first.
    #[serde(default)]
    pub(crate) memory_retrievals: Vec<atif::MemoryRetrieval>,
    /// Which skill each `skill` load the agent made put into its context,
    /// oldest first.
    #[serde(default)]
    pub(crate) skill_loads: Vec<atif::SkillLoad>,
    /// How long each tool call the agent made ran, by call id.
    #[serde(default)]
    pub(crate) call_timings: Vec<atif::CallTiming>,
    /// What became of each call's result, by call id: whether it failed, and
    /// the text the model was shown. The record is folded from events, so its
    /// message is the tool's own output, which is not kept twice.
    #[serde(default)]
    pub(crate) call_results: Vec<atif::CallResult>,
    /// The sequence number the agent's next event will carry. Kept here so the
    /// numbering of an agent's events carries on across a resume.
    #[serde(default)]
    pub(crate) next_event_seq: u64,
    /// The run the agent is parked in, if its last run ended waiting on a
    /// question or an approval. The answer or decision continues that run.
    #[serde(default)]
    pub(crate) open_run: Option<RunId>,
    /// Every model request the agent has made, oldest first.
    #[serde(default)]
    pub(crate) requests: Vec<Metered>,
}

/// A compaction and the position in the record where it fired.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CompactionMark {
    pub(crate) at: usize,
    pub(crate) compaction: CompactionRecord,
}

/// A request that rewrote what it sent before, and the position in the
/// record where it was sent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RewriteMark {
    pub(crate) at: usize,
    pub(crate) segment: u32,
    pub(crate) cause: sven_vocab::ContextRewrite,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) replaced: Option<sven_vocab::served_prompt::ReplacedSpan>,
}

/// What a run in progress has seen happen to the conversation, by position
/// in the record, before it hands it to the state.
#[derive(Debug, Clone, Default)]
pub(crate) struct RunMarks {
    pub(crate) compactions: Vec<CompactionMark>,
    pub(crate) rewrites: Vec<RewriteMark>,
}

impl AgentState {
    /// The format this build writes.
    ///
    /// Version 8 added where each request rewrote the conversation it extends and the revision the working directory held when the agent first ran; version 7 added what became of each call's result; version 6 added the skills the agent's calls loaded; version 5 added how long each tool call ran; version 4 added the record, the whole conversation the trajectory is
    /// built from; version 3 added the account of each model request; version 2 added the gate decisions and memory retrievals of the agent's
    /// calls; version 1 added the format version itself, the event sequence and
    /// the parked run. Version 0 is every state written before: it has none of
    /// those, resumes as an agent that has emitted no events and is parked
    /// nowhere, and is written back as the current version. A state with a
    /// version above this one was written by a newer build and is refused by
    /// [`Engine::resume`](crate::Engine::resume) rather than resumed wrongly.
    pub const CURRENT_VERSION: u32 = 8;

    /// Creates the state of an agent that has not run yet.
    #[must_use]
    pub fn new(mode: impl Into<String>) -> Self {
        Self {
            version: Self::CURRENT_VERSION,
            next_event_seq: 0,
            open_run: None,
            requests: Vec::new(),
            mode: mode.into(),
            history: Vec::new(),
            role: None,
            kernel: None,
            model: None,
            tools: Vec::new(),
            compactions: Vec::new(),
            record: Vec::new(),
            compaction_marks: Vec::new(),
            rewrite_marks: Vec::new(),
            workspace_revision: None,
            unparsed_arguments: BTreeMap::new(),
            gate_decisions: Vec::new(),
            memory_retrievals: Vec::new(),
            skill_loads: Vec::new(),
            call_timings: Vec::new(),
            call_results: Vec::new(),
        }
    }

    /// Keeps the records the session's store holds about the calls its run
    /// made. A decision replaces an earlier one about the same call: a
    /// parked approval is asked in one run and decided in the next.
    pub(crate) fn absorb_call_records(
        &mut self,
        decisions: Vec<atif::GateDecision>,
        retrievals: &[atif::MemoryRetrieval],
        skill_loads: &[atif::SkillLoad],
        timings: Vec<atif::CallTiming>,
        results: Vec<atif::CallResult>,
    ) {
        for decision in decisions {
            match self
                .gate_decisions
                .iter_mut()
                .find(|known| known.call_id == decision.call_id)
            {
                Some(known) => *known = decision,
                None => self.gate_decisions.push(decision),
            }
        }
        self.memory_retrievals.extend(retrievals.iter().cloned());
        self.skill_loads.extend(skill_loads.iter().cloned());
        for timing in timings {
            match self
                .call_timings
                .iter_mut()
                .find(|known| known.call_id == timing.call_id)
            {
                Some(known) => *known = timing,
                None => self.call_timings.push(timing),
            }
        }
        for result in results {
            self.keep_call_result(atif::CallResult {
                raw: None,
                ..result
            });
        }
    }

    /// Keeps what became of a call's result, replacing an earlier record of
    /// the same call.
    fn keep_call_result(&mut self, result: atif::CallResult) {
        match self
            .call_results
            .iter_mut()
            .find(|known| known.call_id == result.call_id)
        {
            Some(known) => *known = result,
            None => self.call_results.push(result),
        }
    }

    /// Keeps the account of the requests a run made. `placeable_until` is
    /// how much of the record still holds the run's messages where the run
    /// observed them: a request whose response ended beyond it counts towards
    /// the totals but is on no step.
    pub(crate) fn absorb_requests(&mut self, mut requests: Vec<Metered>, placeable_until: usize) {
        for request in &mut requests {
            if request.after.is_some_and(|after| after > placeable_until) {
                request.after = None;
            }
        }
        self.requests.extend(requests);
    }

    /// Takes every request off its step: the record was replaced, so no
    /// earlier position in it means what it did.
    pub(crate) fn unplace_requests(&mut self) {
        self.requests.iter_mut().for_each(|r| r.after = None);
    }

    /// Replaces the part of the record a run added (from `record_base` on)
    /// with `run`, the messages the kernel's thread holds for that run, and
    /// returns how much of the record still holds the run's messages where
    /// its observations put them: up to the first message that does not take
    /// the same place in both. Everything before `record_base` is untouched,
    /// and so is where earlier requests are placed.
    pub(crate) fn replace_run_record(&mut self, record_base: usize, run: &[Message]) -> usize {
        let folded = self.record.get(record_base..).unwrap_or_default();
        let agree = folded
            .iter()
            .zip(run)
            .take_while(|(a, b)| same_place(a, b))
            .count();
        self.record.truncate(record_base);
        self.record.extend_from_slice(run);
        record_base + agree
    }

    /// Gives each message of the record from `record_base` on the reasoning
    /// its counterpart in `run` (the kernel's messages of the run) carries,
    /// where both take the same place: a record folded from observations
    /// has the turns but not the reasoning the turn's first message carries.
    pub(crate) fn carry_reasoning(&mut self, record_base: usize, run: &[Message]) {
        let folded = self.record.get_mut(record_base..).unwrap_or_default();
        for (record, kernel) in folded
            .iter_mut()
            .zip(run)
            .take_while(|(a, b)| same_place(a, b))
        {
            if record.reasoning.is_none() {
                record.reasoning.clone_from(&kernel.reasoning);
            }
        }
    }

    /// Answers every tool call the history holds without a result, in both
    /// the history and the record, saying the call was not run because of
    /// `reason`. A stopped run leaves such calls; the next run's thread must
    /// not start with them, and the record must say what became of them.
    pub(crate) fn answer_open_calls(&mut self, reason: &str) {
        let answered: std::collections::HashSet<&str> = self
            .history
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id.as_str()),
                _ => None,
            })
            .collect();
        let open: Vec<String> = self
            .history
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolCall { tool_call_id, .. }
                    if !answered.contains(tool_call_id.as_str()) =>
                {
                    Some(tool_call_id.clone())
                }
                _ => None,
            })
            .collect();
        for call_id in open {
            let answer = sven_vocab::AnsweredCall::refused(call_id.clone(), reason).content;
            self.push_message(Message::tool_result(&call_id, answer));
            self.keep_call_result(atif::CallResult {
                call_id,
                is_error: true,
                shown: None,
                raw: None,
            });
        }
    }

    /// Starts the record from the history for a state that has none (one
    /// written before the record existed, or fresh).
    pub(crate) fn ensure_record(&mut self) {
        if self.record.is_empty() && !self.history.is_empty() {
            self.record.clone_from(&self.history);
        }
    }

    /// Appends `message` to both what the model reads and the record.
    pub(crate) fn push_message(&mut self, message: Message) {
        self.record.push(message.clone());
        self.history.push(message);
    }

    /// Replaces the model's last reply in what the model reads (the record
    /// keeps it whole) by its excerpt, so a correction turn does not resend
    /// all of a long malformed answer.
    pub(crate) fn bound_last_reply(&mut self) {
        let Some(last) = self.history.last_mut() else {
            return;
        };
        if last.role != Role::Assistant {
            return;
        }
        if let MessageContent::Text(text) = &mut last.content {
            *text = repair_excerpt(text);
        }
    }

    /// `message` as the model sent it: a tool call whose arguments were not
    /// valid JSON carries the raw text again instead of the `{}` the history
    /// holds, so an exported trajectory can keep and flag it.
    pub(crate) fn as_sent(&self, message: &Message) -> Message {
        let mut message = message.clone();
        if let MessageContent::ToolCall {
            tool_call_id,
            function,
        } = &mut message.content
        {
            if let Some(raw) = self.unparsed_arguments.get(tool_call_id) {
                function.arguments.clone_from(raw);
            }
        }
        message
    }

    /// The format this state was written in.
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// This state in the format this build writes. Only the version changes:
    /// every field a newer format added has a default that an older state
    /// resumes with.
    pub(crate) fn migrated(mut self) -> Self {
        self.version = Self::CURRENT_VERSION;
        self
    }

    /// The machine this agent runs.
    #[must_use]
    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// The approval this agent is parked on, if its last run ended
    /// [`RunConclusion::Waiting`](crate::RunConclusion::Waiting) on one.
    ///
    /// Read from the state alone, so a host that restarted finds what is
    /// waiting for a decision without running anything.
    #[must_use]
    pub fn pending_approval(&self) -> Option<Approval> {
        let kernel = self.kernel.as_ref()?;
        let pending = kernel.context.pending_approval.as_ref()?;
        Some(Approval::from_pending(
            pending,
            self.open_run?,
            &kernel.context,
        ))
    }

    /// The conversation so far.
    #[must_use]
    /// What this agent exchanged with the model, in a form an application
    /// built on the facade alone can read.
    ///
    /// `history` returns the kernel's own message type, which the facade
    /// deliberately does not publish; this is the same content as a small
    /// read-only view. See [`crate::Turn`].
    pub fn transcript(&self) -> Vec<crate::Turn> {
        crate::transcript::from_history(&self.history)
    }

    /// The raw kernel message history this agent will resume from.
    pub fn history(&self) -> &[Message] {
        &self.history
    }

    /// The stable role this agent plays, if one was set.
    #[must_use]
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// Sets the stable role this agent plays.
    #[must_use]
    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.role = Some(role.into());
        self
    }

    /// The agent's standing goal as its last run left it, if it has one.
    #[must_use]
    pub fn goal(&self) -> Option<crate::Goal> {
        sven_machines::machines::goal_flow::load(&self.kernel.as_ref()?.context)
    }

    /// The kernel state the last step ended in, if it has run.
    #[must_use]
    pub fn kernel(&self) -> Option<&Snapshot> {
        self.kernel.as_ref()
    }
}

/// Whether two messages take the same place in a conversation: the same
/// speaker saying the same kind of thing, about the same call. Steps are cut
/// from a conversation by exactly this, so a request placed after a run of
/// such messages lands on the same step either way, whatever the text (a tool
/// result in the thread carries notes its observation did not).
fn same_place(a: &Message, b: &Message) -> bool {
    a.role == b.role
        && match (&a.content, &b.content) {
            (
                MessageContent::ToolCall {
                    tool_call_id: x, ..
                },
                MessageContent::ToolCall {
                    tool_call_id: y, ..
                },
            )
            | (
                MessageContent::ToolResult {
                    tool_call_id: x, ..
                },
                MessageContent::ToolResult {
                    tool_call_id: y, ..
                },
            ) => x == y,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str) -> Message {
        Message {
            role: sven_model::Role::Assistant,
            content: MessageContent::ToolCall {
                tool_call_id: id.into(),
                function: sven_model::FunctionCall {
                    name: "probe".into(),
                    arguments: "{}".into(),
                },
            },
            reasoning: None,
            sampled: None,
        }
    }

    fn placed(after: usize) -> Metered {
        Metered {
            after: Some(after),
            request: sven_vocab::RequestRecord::default(),
        }
    }

    /// A run whose observations lost a message keeps the placement of every
    /// earlier run's requests and of its own up to where the record and the
    /// thread part ways.
    #[test]
    fn a_run_that_lost_events_keeps_earlier_placements() {
        let mut state = AgentState::new("agent");
        // Run 1 (intact): prompt, call, result, answer; one request placed
        // after the call, one after the answer.
        for message in [
            Message::user("one"),
            call("a"),
            Message::tool_result("a", "ok"),
            Message::assistant("done"),
        ] {
            state.push_message(message);
        }
        state.absorb_requests(vec![placed(2), placed(4)], usize::MAX);

        // Run 2 folded prompt, call, then lost the call's result; the thread
        // holds it, with notes the observation lacked, and the answer.
        let base = state.record.len();
        state.push_message(Message::user("two"));
        state.push_message(call("b"));
        state.push_message(Message::assistant("again"));
        let thread = [
            Message::user("two"),
            call("b"),
            Message::tool_result("b", "ok\n\n[note]"),
            Message::assistant("again"),
        ];
        let until = state.replace_run_record(base, &thread);
        state.absorb_requests(vec![placed(base + 2), placed(base + 3)], until);

        assert_eq!(state.record.len(), base + thread.len());
        assert!(
            state.record[base..]
                .iter()
                .zip(&thread)
                .all(|(a, b)| format!("{a:?}") == format!("{b:?}")),
            "the run's part of the record is the thread's"
        );
        let placements: Vec<Option<usize>> = state.requests.iter().map(|r| r.after).collect();
        assert_eq!(placements, vec![Some(2), Some(4), Some(base + 2), None]);
    }
}
