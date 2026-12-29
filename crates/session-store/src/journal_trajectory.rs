// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for turning the record of an agent
// conversation into material a model can learn from, for its clients. If your
// team needs expertise in agent trajectories as training and evaluation data
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A thread of a conversation's journal as an ATIF trajectory.
//!
//! The journal (`sven-journal`) holds what was said and done, and what each
//! request was sent with where that changed. [`thread_trajectory`] hands those
//! facts to the one builder every export uses ([`crate::record_steps`]), so a
//! conversation read back from its journal says the same things the same way
//! as one exported by the process that ran it.
//!
//! What the journal does not hold is absent, never made up: token ids,
//! log-probabilities, token counts and what answered beyond the model asked
//! for. What it should hold and does not is a [`Gap`]. The result depends on
//! the entries alone, so the same journal gives the same document.
//!
//! [`sven_trajectory::journal`] is the pure projection of a journal's chat view
//! that also runs in a browser; this is the export that keeps what a model
//! was sent, marks forks and names what is missing.
//!
//! The agents of a loop run that has a context of its own work on threads of
//! their own (SL-SPEC-014 NST-1), which are trajectories like any other. In a
//! journal written before that, they worked beside the conversation's own
//! agent on `main`, and their entries are left out: written by a host while a
//! run is in progress and naming no answer, which every entry of the
//! conversation's own turns does.

use std::collections::{BTreeSet, HashMap, HashSet};

use atif::{CallResult, GateAuthority, GateDecision, GateOutcome, StepMetrics, Trajectory};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sven_journal::{
    thread_entries, Body, Content, ContextCause, DiagnosticKind, Entry, Kept, Role, WriterKind,
    MAIN_THREAD,
};
use sven_model::manifest::tool_digest;
use sven_model::{ContentPart, Message, ToolContentPart, ToolSchema};
use sven_vocab::{CompactionRecord, Notice, NoticeFrom};

use crate::record_steps::{conversation_steps_located, ConversationFacts};
use crate::served_prompt::recorded_schema;
use crate::step_request::{sven_object, SYSTEM_PROMPT_KEY, TOOL_DEFINITIONS_KEY, TOOL_DIGESTS_KEY};
use crate::trace_images::TrajectoryImage;
use crate::trace_session::ATIF_SCHEMA_VERSION;

/// The agent version of a trajectory made from a journal, which does not name
/// the release that wrote it.
const VERSION_NOT_RECORDED: &str = "unrecorded";
/// What stands in a step for a text the journal names and its keeper lacks.
const NOT_HELD: &str = "[content not held by the record]";
/// Where the user turn that opens a compacted context came from.
const COMPACTION_ORIGIN: &str = "compaction";

/// What a trajectory lacks that happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapKind {
    /// A text or an image an entry names is not there (not received yet, or
    /// removed): the step holds a placeholder.
    ContentNotReceived,
    /// A stored text does not match its digest: the step holds a placeholder.
    ContentDamaged,
    /// Events were lost before they were journaled.
    EventsDropped,
    /// The record holds a part of a tool's output: the tool gave sven no
    /// more, or the disk had no room for the rest of a command's. What the
    /// model saw is there, so the conversation is whole.
    ToolOutputCut,
    /// No entry says what the requests were sent with: the journal is of a
    /// release that did not record it, or the thread is a delegated agent's.
    NoRequestContext,
}

/// What of its entry a missing content is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GapPart {
    /// The words of a message, or the notes of a compaction.
    Message,
    /// A file or picture a message carried.
    Attachment,
    /// The reasoning of a reply.
    Reasoning,
    /// The arguments of a tool call.
    Arguments,
    /// What the model was shown of a tool's result.
    Shown,
    /// A picture a tool returned.
    Image,
    /// The whole output of a tool, beside what the model was shown of it: the
    /// conversation is as the model saw it without this.
    Output,
    /// The system prompt a request was sent with.
    SystemPrompt,
    /// The tools a request offered.
    Tools,
}

/// One gap and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub kind: GapKind,
    /// The content that is missing; none for a gap that is no content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<GapPart>,
    /// The entry it is in, `<conversation>#<seq>`; none for the whole thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The trajectory's step that holds the entry, or that came before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
}

/// A thread as a trajectory.
#[derive(Debug)]
pub struct ThreadTrajectory {
    pub trajectory: Trajectory,
    /// The images its steps name, by path.
    pub images: Vec<TrajectoryImage>,
    pub gaps: Vec<Gap>,
}

/// The threads of `entries`, in the order they began.
#[must_use]
pub fn threads(entries: &[Entry]) -> Vec<&str> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .map(|e| e.thread.as_str())
        .filter(|thread| seen.insert(*thread))
        .collect()
}

/// Resolves a content, given what of its entry it is.
pub type Keeper<'a> = dyn FnMut(GapPart, &Content) -> std::io::Result<Kept> + 'a;

/// The trajectory of `thread` of the journal `entries`; `None` when no agent
/// answered on it. `kept` resolves a content the way
/// [`JournalReader::kept`](sven_journal::JournalReader::kept) does, or
/// [`LongOutputs`](crate::LongOutputs) without holding long ones. Steps a
/// fork took over from its parent are marked as copied context.
///
/// # Errors
///
/// `kept` failed: a content is there and cannot be read.
pub fn thread_trajectory(
    entries: &[Entry],
    thread: &str,
    kept: &mut Keeper<'_>,
) -> std::io::Result<Option<ThreadTrajectory>> {
    let of_runs = entries_of_runs(entries);
    let mut facts = Facts::default();
    for entry in thread_entries(entries, thread) {
        if of_runs.contains(&entry.seq) {
            continue;
        }
        facts.take(entry, entry.thread != thread, kept)?;
    }
    if !facts.answered {
        return Ok(None);
    }
    Ok(Some(facts.finish(entries, thread)))
}

/// The numbers of the entries the agents of loop runs wrote on a thread that
/// no entry opened (SL-SPEC-014 NST-8): a journal written before nested
/// threads has them between the conversation's own turns on `main`. The
/// entries of a nested thread are that thread's turns, and are kept.
fn entries_of_runs(entries: &[Entry]) -> HashSet<u64> {
    let nested: HashSet<&str> = entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::ThreadOpened { thread, .. } => Some(thread.as_str()),
            _ => None,
        })
        .collect();
    let mut running = BTreeSet::new();
    let mut of_runs = HashSet::new();
    for entry in entries {
        match &entry.body {
            Body::RunStarted { run, .. } => {
                running.insert(run.clone());
            }
            Body::RunEnded { run, .. } => {
                running.remove(run);
            }
            _ if !running.is_empty()
                && entry.answer_id.is_none()
                && entry.writer.kind == WriterKind::Host
                && !nested.contains(entry.thread.as_str()) =>
            {
                of_runs.insert(entry.seq);
            }
            _ => {}
        }
    }
    of_runs
}

/// What one request context changes on the first step it is about.
struct Asked {
    /// The message it is on.
    at: usize,
    model: Option<String>,
    /// The system messages, where they differ from the request before.
    system: Option<Vec<String>>,
    /// The digests of the tools offered, in order, where they differ from the
    /// request before, and the definitions no request had before.
    tools: Option<(Vec<String>, Vec<Value>)>,
}

impl Asked {
    /// Adds what changed to `sven`, as a request's own account holds it
    /// ([`crate::step_request`]).
    fn file(&self, sven: &mut Map<String, Value>) {
        if let Some(system) = &self.system {
            sven.insert(SYSTEM_PROMPT_KEY.into(), json!(system));
        }
        let Some((digests, defined)) = &self.tools else {
            return;
        };
        sven.insert(TOOL_DIGESTS_KEY.into(), json!(digests));
        if !defined.is_empty() {
            let held = sven
                .entry(TOOL_DEFINITIONS_KEY)
                .or_insert_with(|| json!([]));
            if let Some(held) = held.as_array_mut() {
                held.extend(defined.iter().cloned());
            }
        }
    }
}

/// The tools a thread's requests offered.
#[derive(Default)]
struct Offered {
    /// The digests of the last request's, in order.
    last: Vec<String>,
    /// Every tool, as first offered, with its digest.
    all: Vec<(String, ToolSchema)>,
}

impl Offered {
    /// Takes the tools of the next request: their digests in order, and the
    /// definitions not seen before.
    fn take(&mut self, definitions: Vec<Value>) -> (Vec<String>, Vec<Value>) {
        let mut fresh = Vec::new();
        self.last.clear();
        for definition in definitions {
            let schema = recorded_schema(&definition);
            let digest = tool_digest(&schema);
            if !self.all.iter().any(|(known, _)| *known == digest) {
                self.all.push((digest.clone(), schema));
                fresh.push(definition);
            }
            self.last.push(digest);
        }
        (self.last.clone(), fresh)
    }
}

/// The facts of a thread, taken entry by entry.
#[derive(Default)]
struct Facts {
    messages: Vec<Message>,
    /// When each message was recorded, and whether it is the parent's.
    recorded: Vec<(u64, bool)>,
    compactions: Vec<(usize, CompactionRecord)>,
    rewrites: Vec<(usize, crate::record_steps::RewriteFact)>,
    call_results: Vec<CallResult>,
    /// What a command wrote whose call has no result yet, by call id.
    written: HashMap<String, String>,
    asked_capability: HashMap<String, String>,
    gate_decisions: Vec<GateDecision>,
    origins: Vec<(usize, String)>,
    asked: Vec<Asked>,
    system: Option<Vec<String>>,
    /// None until a request says what it offered.
    offered: Option<Offered>,
    /// The model the thread's requests ask for, as last said.
    model: Option<String>,
    /// The model in force at each message.
    models: Vec<Option<String>>,
    /// Gaps with the message each is of.
    gaps: Vec<(usize, GapKind, Option<GapPart>, String)>,
    /// The reply being taken has its first message: its reasoning is placed.
    answered: bool,
}

impl Facts {
    fn push(&mut self, entry: &Entry, copied: bool, message: Message) {
        self.messages.push(message);
        self.recorded.push((entry.at_ms, copied));
        self.models.push(self.model.clone());
    }

    /// The text of `content`, the `part` of `entry`; without it, a gap.
    fn text(
        &mut self,
        entry: &Entry,
        part: GapPart,
        content: &Content,
        kept: &mut Keeper<'_>,
    ) -> std::io::Result<Option<String>> {
        let kind = match kept(part, content)? {
            Kept::Text(text) => return Ok(Some(text)),
            Kept::Damaged { .. } => GapKind::ContentDamaged,
            Kept::Removed { .. } | Kept::Artifact { .. } => GapKind::ContentNotReceived,
        };
        // What a request was sent with is of the reply before it.
        let at = match part {
            GapPart::SystemPrompt | GapPart::Tools => self.messages.len().saturating_sub(1),
            _ => self.messages.len(),
        };
        self.gaps
            .push((at, kind, Some(part), entry.id().to_string()));
        Ok(None)
    }

    /// `entry` holds a part of what its tool wrote.
    fn output_cut(&mut self, entry: &Entry) {
        self.gaps.push((
            self.messages.len(),
            GapKind::ToolOutputCut,
            None,
            entry.id().to_string(),
        ));
    }

    fn take(&mut self, entry: &Entry, copied: bool, kept: &mut Keeper<'_>) -> std::io::Result<()> {
        let not_held = || NOT_HELD.to_string();
        match &entry.body {
            Body::Message {
                role,
                content,
                reasoning,
                attachments,
                ..
            } => {
                let text = self
                    .text(entry, GapPart::Message, content, kept)?
                    .unwrap_or_else(not_held);
                let mut parts = Vec::new();
                for attachment in attachments {
                    if let Some(url) = self.text(entry, GapPart::Attachment, attachment, kept)? {
                        parts.push(attached(url));
                    }
                }
                let message = match role {
                    Role::Assistant => {
                        self.answered = true;
                        let mut message = Message::assistant(text);
                        if let Some(reasoning) = reasoning {
                            message.reasoning =
                                self.text(entry, GapPart::Reasoning, reasoning, kept)?;
                        }
                        message
                    }
                    Role::Host | Role::Peer => Message::user(
                        Notice {
                            kind: "message".into(),
                            text,
                            from: if *role == Role::Peer {
                                NoticeFrom::Peer
                            } else {
                                NoticeFrom::System
                            },
                            origin: None,
                            answer_schema: None,
                        }
                        .frame(),
                    ),
                    _ if parts.is_empty() => Message::user(text),
                    _ => {
                        parts.insert(0, ContentPart::Text { text });
                        Message::user_with_parts(parts)
                    }
                };
                self.push(entry, copied, message);
            }
            Body::ToolCall {
                call_id,
                tool,
                arguments,
            } => {
                self.answered = true;
                let arguments = self
                    .text(entry, GapPart::Arguments, arguments, kept)?
                    .unwrap_or_else(not_held);
                self.push(entry, copied, Message::tool_call(call_id, tool, arguments));
            }
            Body::ToolResult {
                call_id,
                is_error,
                output,
                shown,
                images,
                cut,
                ..
            } => {
                let part = match shown {
                    Some(_) => GapPart::Output,
                    None => GapPart::Shown,
                };
                let raw = self.text(entry, part, output, kept)?;
                let shown = match shown {
                    Some(shown) => self.text(entry, GapPart::Shown, shown, kept)?,
                    None => raw.clone(),
                }
                .unwrap_or_else(not_held);
                if cut.is_some() {
                    self.output_cut(entry);
                }
                // A call that was cut off is answered after its command ended.
                let written = self.written.remove(call_id);
                self.call_results.push(CallResult {
                    call_id: call_id.clone(),
                    is_error: *is_error,
                    raw: written.or(raw.filter(|raw| *raw != shown)),
                    shown: Some(shown.clone()),
                });
                let mut parts = vec![ToolContentPart::Text {
                    text: shown.clone(),
                }];
                for image in images {
                    if let Some(image_url) = self.text(entry, GapPart::Image, image, kept)? {
                        parts.push(ToolContentPart::Image { image_url });
                    }
                }
                let message = if parts.len() > 1 {
                    Message::tool_result_with_parts(call_id, parts)
                } else {
                    Message::tool_result(call_id, shown)
                };
                self.push(entry, copied, message);
            }
            // The tool's own output of its call, as one its result holds.
            Body::CommandOutput {
                call_id,
                output,
                cut,
                ..
            } => {
                let output = self.text(entry, GapPart::Output, output, kept)?;
                if cut.is_some() {
                    self.output_cut(entry);
                }
                let result = self
                    .call_results
                    .iter_mut()
                    .rfind(|r| r.call_id == *call_id);
                match (result, output) {
                    (Some(result), Some(output)) => result.raw = Some(output),
                    (None, Some(output)) => {
                        self.written.insert(call_id.clone(), output);
                    }
                    (_, None) => {}
                }
            }
            Body::RequestContext {
                model,
                system,
                tools,
            } => {
                let mut texts = Vec::with_capacity(system.len());
                for text in system {
                    texts.push(
                        self.text(entry, GapPart::SystemPrompt, text, kept)?
                            .unwrap_or_else(not_held),
                    );
                }
                let tools: Option<Vec<Value>> = self
                    .text(entry, GapPart::Tools, tools, kept)?
                    .and_then(|t| serde_json::from_str(&t).ok());
                let tools = tools.and_then(|tools| {
                    let first = self.offered.is_none();
                    let offered = self.offered.get_or_insert_with(Offered::default);
                    let before = offered.last.clone();
                    let sent = offered.take(tools);
                    (first || sent.0 != before).then_some(sent)
                });
                let changed = self.system.as_ref() != Some(&texts);
                self.model.clone_from(model);
                // It is about the reply before it.
                if let Some(at) = self.messages.len().checked_sub(1) {
                    self.asked.push(Asked {
                        at,
                        model: model.clone(),
                        system: changed.then(|| texts.clone()),
                        tools,
                    });
                }
                self.system = Some(texts);
            }
            Body::ContextTransition {
                segment,
                cause,
                summary,
                ..
            } => match cause {
                ContextCause::Compaction {
                    strategy,
                    tokens_before,
                    tokens_after,
                    round,
                } => {
                    self.compactions.push((
                        self.messages.len(),
                        CompactionRecord {
                            thread: entry.thread.clone(),
                            tokens_before: *tokens_before,
                            tokens_after: *tokens_after,
                            strategy: strategy.clone(),
                            turn: *round,
                        },
                    ));
                    // What the model read from then on starts with the notes.
                    if let Some(summary) = summary {
                        let notes = self
                            .text(entry, GapPart::Message, summary, kept)?
                            .unwrap_or_else(not_held);
                        self.origins
                            .push((self.messages.len(), COMPACTION_ORIGIN.into()));
                        self.push(entry, copied, Message::user(notes));
                    }
                }
                ContextCause::Rewrite { rewrite } => {
                    self.rewrites.push((
                        self.messages.len(),
                        crate::record_steps::RewriteFact {
                            segment: segment.unwrap_or_default(),
                            cause: *rewrite,
                            replaced: None,
                        },
                    ));
                }
                ContextCause::Unknown => {}
            },
            Body::SettingsChanged { model, .. } => {
                if model.is_some() {
                    self.model.clone_from(model);
                }
            }
            Body::ApprovalAsked {
                call_id,
                capability,
                ..
            } => {
                self.asked_capability
                    .insert(call_id.clone(), capability.clone());
            }
            Body::ApprovalAnswered {
                call_id, approved, ..
            } => self.gate_decisions.push(GateDecision {
                decision_id: entry.id().to_string(),
                call_id: call_id.clone(),
                capability: self
                    .asked_capability
                    .get(call_id)
                    .cloned()
                    .unwrap_or_default(),
                policy: "requires_approval".into(),
                outcome: if *approved {
                    GateOutcome::Approved
                } else {
                    GateOutcome::Denied
                },
                decided_by: GateAuthority::Human,
                reason: None,
                violations: Vec::new(),
            }),
            Body::DiagnosticFlag {
                flag: DiagnosticKind::EventsDropped,
                ..
            } => self.gaps.push((
                self.messages.len(),
                GapKind::EventsDropped,
                None,
                entry.id().to_string(),
            )),
            _ => {}
        }
        Ok(())
    }

    fn finish(self, entries: &[Entry], thread: &str) -> ThreadTrajectory {
        let located = conversation_steps_located(
            &ConversationFacts {
                messages: &self.messages,
                compactions: &self.compactions,
                rewrites: &self.rewrites,
                requests: &[],
                gate_decisions: &self.gate_decisions,
                memory_retrievals: &[],
                skill_loads: &[],
                call_timings: &[],
                call_results: &self.call_results,
                reasonings: &[],
                origins: &self.origins,
                system_steps: false,
            },
            &Message::clone,
        );
        let mut steps = located.steps;
        let step_of = located.step_of;
        // Step ids number the steps from 1. A later message never dates or
        // clears the step an earlier one began.
        for (message, step) in step_of.iter().enumerate().rev() {
            let step = &mut steps[*step as usize - 1];
            let (at_ms, copied) = self.recorded[message];
            step.timestamp = timestamp(at_ms);
            if copied {
                step.is_copied_context = Some(true);
            }
            if step.source == atif::StepOrigin::Agent {
                step.model_name.clone_from(&self.models[message]);
            }
        }
        for asked in &self.asked {
            let step = &mut steps[step_of[asked.at] as usize - 1];
            if asked.model.is_some() {
                step.model_name.clone_from(&asked.model);
            }
            if asked.system.is_some() || asked.tools.is_some() {
                let metrics = step.metrics.get_or_insert_with(StepMetrics::default);
                if let Some(sven) = sven_object(metrics) {
                    asked.file(sven);
                }
            }
        }
        let mut gaps: Vec<Gap> = self
            .gaps
            .into_iter()
            .map(|(at, kind, part, entry)| Gap {
                kind,
                part,
                entry: Some(entry),
                step: step_of.get(at).or(step_of.last()).copied(),
            })
            .collect();
        if self.offered.is_none() {
            gaps.push(Gap {
                kind: GapKind::NoRequestContext,
                part: None,
                entry: None,
                step: None,
            });
        }
        let mut agent = atif::AgentProfile::new("sven", VERSION_NOT_RECORDED);
        agent.model_name = self.model;
        // Every tool the thread had; what each request offered is on its step.
        agent.tool_definitions = self
            .offered
            .map(|offered| {
                let tools = offered.all.iter();
                tools
                    .map(|(_, t)| atif::function_tool(&t.name, &t.description, &t.parameters))
                    .collect::<Vec<Value>>()
            })
            .filter(|tools| !tools.is_empty());
        let mut trajectory = Trajectory::new(ATIF_SCHEMA_VERSION, agent);
        let conversation = entries.first().map(|e| e.conversation.clone());
        trajectory.trajectory_id = conversation.as_ref().map(|id| {
            if thread == MAIN_THREAD {
                id.clone()
            } else {
                format!("{id}/{thread}")
            }
        });
        trajectory.session_id = conversation;
        trajectory.steps = steps;
        ThreadTrajectory {
            trajectory,
            images: located.images,
            gaps,
        }
    }
}

/// An image or a sound that came with a message, from its data URL.
fn attached(url: String) -> ContentPart {
    if url.starts_with("data:audio/") {
        ContentPart::Audio {
            audio_url: url,
            format: None,
        }
    } else {
        ContentPart::image(url)
    }
}

fn timestamp(at_ms: u64) -> Option<String> {
    let at = DateTime::<Utc>::from_timestamp_millis(i64::try_from(at_ms).ok()?)?;
    Some(at.to_rfc3339_opts(SecondsFormat::Millis, true))
}
