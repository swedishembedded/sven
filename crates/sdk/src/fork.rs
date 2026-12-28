// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Starting an agent from a recorded transcript and a workspace snapshot.
//!
//! A session normally starts clean. [`Engine::fork`] starts one from work that
//! already happened: the transcript a model was shown up to a step, and the
//! workspace the agent had left at that step, recorded as
//! [`RecordedState`]. Every tool call the transcript holds is replayed, in
//! order, through the tools this engine offers, into a fresh workspace; the
//! fork is admitted only when
//!
//! * every replayed observation is the one the transcript recorded
//!   ([`ForkError::ResultMismatch`]),
//! * the workspace it leaves hashes to the digest recorded at that step
//!   ([`ForkError::WorkspaceMismatch`]), when the recording kept one, and
//! * the visible transcript hashes to the one recorded
//!   ([`ForkError::TranscriptMismatch`]).
//!
//! A refused fork replays nothing further and returns no agent: the caller
//! learns which of the three disagreed, and why. An admitted fork is an
//! ordinary [`Agent`] whose conversation is the recorded one,
//! ready to continue on the model the engine was built with - which need not
//! be the model that produced the transcript. [`Agent::continue_with`]
//! continues it without inventing a user turn.
//!
//! What a recording must make reproducible: the recorded observations are
//! what the model was shown, so a replayed result is compared after the same
//! error marking and repeat note the tool executor applies. Results are shown
//! whole: a recording made by an older sven, which cut long results to a cap,
//! holds the cut text and is refused with [`ForkError::RecordedCut`]. A call whose effect is not the workspace is refused rather than
//! approximated ([`ForkError::Unreplayable`]): delegation, asking a person,
//! memory, skills and the web all read state that outlives the tree.
//!
//! Swedish Embedded AB implements agent runtimes that can continue a recorded
//! session on another model, for its clients. If your team needs expertise in
//! on-policy agent data then you can procure our services by sending an email
//! to info@swedishembedded.com.

use crate::fork_observation::without_harness_values;
pub use crate::fork_observation::{truncated_refusal, unparsed_refusal};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};
use sven_bootstrap::{detached_tool_registry, ToolSetProfile};
use sven_model::{Message, MessageContent, Role};
use sven_tool_api::{PathScope, ToolCall};
use sven_tool_registry::ToolRegistry;
use sven_tools_fs::OutputBufferStore;
use sven_turn::AgentRuntimeContext;
use sven_vocab::AgentMode;
use walkdir::WalkDir;

use crate::agent::Agent;
use crate::engine::Engine;
use crate::error::CallError;
use crate::state::AgentState;
use crate::transcript::{ToolCallRecord, Turn};

/// The toolset sentinel of a session built with no tools at all.
const MODE_AGENT: &str = "agent";

/// Tools whose effect is not the workspace and cannot be replayed from a
/// transcript: each either starts another model run, asks a person, changes
/// the session itself, or reads state that outlives it.
const UNREPLAYABLE: &[(&str, &str)] = &[
    ("task", "starts another agent's run"),
    ("ask_question", "waits for a person"),
    ("system", "changes the session's mode or model"),
    ("memory", "reads state that outlives the workspace"),
    ("semantic_memory", "reads state that outlives the workspace"),
    ("skill", "brings in instructions from outside the workspace"),
    (
        "web_fetch",
        "reads the network, which the workspace does not record",
    ),
    (
        "web_search",
        "reads the network, which the workspace does not record",
    ),
    (
        "models",
        "reads the network, which the workspace does not record",
    ),
    (
        "run_model",
        "renders on a paid provider; the clip it wrote is not in the transcript",
    ),
];

/// The digests a recording holds: the workspace at the fork step, and the
/// visible transcript up to it.
///
/// A recording made at a step the run kept no tree for (a mid-run step of a
/// run that kept only its final change) has no workspace digest: its fork is
/// held to every replayed observation and to the transcript alone
/// ([`RecordedState::observed`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecordedState {
    /// [`workspace_digest`] of the tree the agent had left at the step, when
    /// the recording kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// [`transcript_digest`] of the turns the model was shown.
    pub transcript: String,
}

impl RecordedState {
    /// `workspace` and `transcript` as recorded.
    #[must_use]
    pub fn new(workspace: impl Into<String>, transcript: impl Into<String>) -> Self {
        Self {
            workspace: Some(workspace.into()),
            transcript: transcript.into(),
        }
    }

    /// A recording of `transcript` that kept no digest of the tree: a fork of
    /// it is held to its observations and its transcript.
    #[must_use]
    pub fn observed(transcript: impl Into<String>) -> Self {
        Self {
            workspace: None,
            transcript: transcript.into(),
        }
    }

    /// The recording of `transcript` against the workspace `root` holds now.
    ///
    /// # Errors
    ///
    /// As [`workspace_digest`].
    pub fn of(transcript: &[Turn], root: &Path) -> io::Result<Self> {
        Ok(Self {
            workspace: Some(workspace_digest(root)?),
            transcript: transcript_digest(transcript),
        })
    }
}

/// One recorded action: the tool the model asked for, the arguments it sent,
/// and the observation the transcript answered it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCall {
    /// The model's call id, which pairs the action with its observation.
    pub call_id: String,
    /// The tool's name.
    pub tool: String,
    /// The arguments exactly as the model emitted them.
    pub arguments: String,
    /// The observation as the model was shown it.
    pub result: String,
}

/// A fork to verify and start: the recorded transcript, the fresh workspace
/// to replay it into, and the recording both are held to.
#[derive(Clone, Debug)]
pub struct Fork {
    transcript: Vec<Turn>,
    workspace: PathBuf,
    recorded: RecordedState,
    mode: String,
}

impl Fork {
    /// A fork of `transcript` into `workspace`, held to `recorded`.
    #[must_use]
    pub fn new(
        transcript: Vec<Turn>,
        workspace: impl Into<PathBuf>,
        recorded: RecordedState,
    ) -> Self {
        Self {
            transcript,
            workspace: workspace.into(),
            recorded,
            mode: MODE_AGENT.to_string(),
        }
    }

    /// The same fork running `mode` instead of the conversational agent.
    #[must_use]
    pub fn in_mode(mut self, mode: impl Into<String>) -> Self {
        self.mode = mode.into();
        self
    }

    /// The transcript the fork replays and continues.
    #[must_use]
    pub fn transcript(&self) -> &[Turn] {
        &self.transcript
    }

    /// The fresh workspace the replay writes into.
    #[must_use]
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// The recording the fork is held to.
    #[must_use]
    pub fn recorded(&self) -> &RecordedState {
        &self.recorded
    }

    /// The recorded actions, in the order the model took them, each paired
    /// with the observation that answered it.
    ///
    /// # Errors
    ///
    /// [`ForkError::UnansweredCall`] for a call with no observation, and
    /// [`ForkError::ResultWithoutCall`] for an observation of no call: either
    /// means the transcript is not a complete prefix of a session.
    /// [`ForkError::Unrepresentable`] for a turn this build cannot replay.
    pub fn calls(&self) -> Result<Vec<RecordedCall>, ForkError> {
        let mut calls: Vec<RecordedCall> = Vec::new();
        let mut waiting: BTreeMap<&str, usize> = BTreeMap::new();
        for turn in &self.transcript {
            match turn {
                Turn::Assistant { tool_calls, .. } => {
                    for call in tool_calls {
                        waiting.insert(&call.id, calls.len());
                        calls.push(RecordedCall {
                            call_id: call.id.clone(),
                            tool: call.name.clone(),
                            arguments: call.arguments.clone(),
                            result: String::new(),
                        });
                    }
                }
                Turn::ToolResult { call_id, text } => {
                    let Some(at) = waiting.remove(call_id.as_str()) else {
                        return Err(ForkError::ResultWithoutCall {
                            call_id: call_id.clone(),
                        });
                    };
                    calls[at].result.clone_from(text);
                }
                Turn::Opaque { role } => {
                    return Err(ForkError::Unrepresentable {
                        reason: format!("a {role} turn holds content a transcript cannot replay"),
                    })
                }
                Turn::System { .. } | Turn::User { .. } | Turn::Notice { .. } => {}
            }
        }
        if let Some((call_id, _)) = waiting.into_iter().next() {
            return Err(ForkError::UnansweredCall {
                call_id: call_id.to_string(),
            });
        }
        Ok(calls)
    }
}

/// How many conversation messages `transcript` becomes, excluding the system
/// prompt it records: the length of the history a fork of it starts with.
///
/// A turn holding text and several calls is several messages, exactly as the
/// kernel stores one model turn. A session that continues a fork exports one
/// trajectory step per message, so this is the number of its leading steps
/// that belong to the recorded transcript.
#[must_use]
pub fn message_count(transcript: &[Turn]) -> usize {
    transcript
        .iter()
        .map(|turn| match turn {
            Turn::System { .. } => 0,
            Turn::User { .. }
            | Turn::Notice { .. }
            | Turn::ToolResult { .. }
            | Turn::Opaque { .. } => 1,
            Turn::Assistant { text, tool_calls } => {
                let words = usize::from(!text.is_empty());
                let calls = tool_calls.len();
                if words + calls == 0 {
                    1
                } else {
                    words + calls
                }
            }
        })
        .sum()
}

/// The content address of `transcript`: the SHA-256 of its canonical JSON.
#[must_use]
pub fn transcript_digest(transcript: &[Turn]) -> String {
    let bytes = serde_json::to_vec(transcript).expect("a transcript serializes to JSON");
    format!("sha256:{}", hex(&Sha256::digest(&bytes)))
}

/// The content address of the tree under `root`: every path, its kind and the
/// digest of its contents, sorted by path.
///
/// The exclusions keep the digest the workspace rather than the bookkeeping
/// around it: `.git` (the repository a snapshot is laid out from, whose index
/// and hooks are not the agent's work), `.sven` (the session's own audit log)
/// and `__pycache__` (an interpreter's cached bytecode, which no tool's
/// arguments or output name as the work). They are skipped wherever they
/// appear, so a repository nested in the tree does not enter it either.
/// Symbolic links are digested by their target and never followed, so a
/// digest cannot escape the tree.
///
/// # Errors
///
/// When `root` is not a directory, or an entry cannot be read.
pub fn workspace_digest(root: &Path) -> io::Result<String> {
    if !std::fs::metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} is not a directory", root.display()),
        ));
    }
    let hidden = |path: &Path| {
        let rel = path.strip_prefix(root).unwrap_or(path);
        rel.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some(".git" | ".sven" | "__pycache__")
            )
        })
    };
    let walk = WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| entry.path() == root || !hidden(entry.path()));
    let mut entries: Vec<(Vec<u8>, u8, Vec<u8>)> = Vec::new();
    for entry in walk {
        let entry = entry.map_err(io::Error::other)?;
        if entry.path() == root {
            continue;
        }
        let rel = entry.path().strip_prefix(root).map_err(io::Error::other)?;
        let mut path: Vec<u8> = Vec::new();
        for part in rel.components() {
            path.extend_from_slice(part.as_os_str().as_encoded_bytes());
            path.push(b'/');
        }
        let kind = entry.file_type();
        let (mark, digest) = if kind.is_dir() {
            (b'd', Vec::new())
        } else if kind.is_symlink() {
            let target = std::fs::read_link(entry.path())?;
            (b'l', target.as_os_str().as_encoded_bytes().to_vec())
        } else if kind.is_file() {
            let mut file = std::fs::File::open(entry.path())?;
            let mut hasher = Sha256::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let read = io::Read::read(&mut file, &mut buffer)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            (b'f', hasher.finalize().to_vec())
        } else {
            (b'o', Vec::new())
        };
        entries.push((path, mark, digest));
    }
    entries.sort();
    let mut hasher = Sha256::new();
    for (path, mark, digest) in entries {
        hasher.update(&path);
        hasher.update([0, mark, 0]);
        hasher.update(hex(&digest).as_bytes());
        hasher.update(b"\n");
    }
    Ok(format!("sha256:{}", hex(&hasher.finalize())))
}

/// `bytes` as lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Why a fork was refused.
#[derive(Debug, thiserror::Error)]
pub enum ForkError {
    /// The transcript is not the one recorded at the fork step.
    #[error("the transcript hashes to {actual}, not the recorded {recorded}")]
    TranscriptMismatch {
        /// What the recording holds.
        recorded: String,
        /// What the transcript presented hashes to.
        actual: String,
    },
    /// The workspace the replay left is not the one recorded at the step.
    #[error("the replayed workspace hashes to {actual}, not the recorded {recorded}")]
    WorkspaceMismatch {
        /// What the recording holds.
        recorded: String,
        /// What the replay left.
        actual: String,
    },
    /// A recorded call has no recorded observation.
    #[error("call {call_id} has no recorded observation: the transcript is not a prefix")]
    UnansweredCall {
        /// The call.
        call_id: String,
    },
    /// A recorded observation answers no call.
    #[error("an observation answers {call_id}, which the transcript does not call")]
    ResultWithoutCall {
        /// The observation's call id.
        call_id: String,
    },
    /// A turn this build cannot replay faithfully.
    #[error("the transcript cannot be replayed: {reason}")]
    Unrepresentable {
        /// Why.
        reason: String,
    },
    /// The engine offers no tool of that name.
    #[error("call {call_id} asks for {tool}, which this engine does not offer")]
    UnknownTool {
        /// The call.
        call_id: String,
        /// The tool it names.
        tool: String,
    },
    /// The tool's effect cannot be reproduced from a transcript.
    #[error("call {call_id} uses {tool}, which cannot be replayed: {reason}")]
    Unreplayable {
        /// The call.
        call_id: String,
        /// The tool it names.
        tool: String,
        /// Why not.
        reason: String,
    },
    /// The replayed observation is not the recorded one.
    #[error("call {call_id} to {tool} observed {replayed:?}, not the recorded {recorded:?}")]
    ResultMismatch {
        /// The call.
        call_id: String,
        /// The tool it names.
        tool: String,
        /// What the transcript recorded.
        recorded: String,
        /// What the replay observed.
        replayed: String,
    },
    /// The recording holds a result cut short by an older sven (which cut long
    /// results to `agent.tool_result_token_cap`, a key that is ignored now).
    /// Results are shown whole, so the replay cannot reproduce the cut text;
    /// the recording cannot be forked.
    #[error(
        "call {call_id} to {tool} holds a result that an older sven cut short ({recorded_len} \
         bytes recorded, {replayed_len} observed now); results are shown whole now, so \
         this recording cannot be replayed"
    )]
    RecordedCut {
        /// The call.
        call_id: String,
        /// The tool it names.
        tool: String,
        /// Length of the recorded, cut text.
        recorded_len: usize,
        /// Length of the whole result the replay observed.
        replayed_len: usize,
    },
    /// A fork whose engine offers built-in tools needs the engine's model to
    /// build them.
    #[error("a fork with built-in tools needs an engine with a model provider")]
    NoProvider,
    /// The engine does not work in the workspace the fork replays into, so
    /// the agent it would return could not continue there.
    #[error("the engine works in {root:?}, not the fork's workspace {workspace}")]
    EngineRoot {
        /// The fork's workspace.
        workspace: PathBuf,
        /// The engine's project root, when it has one.
        root: Option<PathBuf>,
    },
    /// The workspace or one of its entries could not be read.
    #[error("the workspace {path} could not be read: {source}")]
    Workspace {
        /// The path.
        path: PathBuf,
        /// The failure.
        source: io::Error,
    },
    /// The agent could not be built from the recorded transcript.
    #[error(transparent)]
    Engine(#[from] CallError),
}

impl Engine {
    /// Replays `fork` into its workspace and, when every part of the
    /// recording matches, returns the agent that continues it on this
    /// engine's model.
    ///
    /// The agent's conversation is exactly `fork`'s transcript; its next turn
    /// is asked where the recorded one stopped. The engine must have
    /// [`project_root`](crate::EngineBuilder::project_root) set to the fork's
    /// workspace, because the continuation's tool calls run there.
    ///
    /// # Errors
    ///
    /// [`ForkError`] naming the first part of the recording that did not
    /// match, or the first recorded action that could not be replayed. A
    /// refused fork leaves the workspace as the replay had reached it; it
    /// returns no agent.
    pub async fn fork(&self, fork: &Fork) -> Result<Agent, ForkError> {
        let workspace = &fork.workspace;
        let root = self.project_root().map(Path::to_path_buf);
        let same = match &root {
            Some(root) => match (root.canonicalize(), workspace.canonicalize()) {
                (Ok(root), Ok(workspace)) => root == workspace,
                _ => false,
            },
            None => false,
        };
        if !same {
            return Err(ForkError::EngineRoot {
                workspace: workspace.clone(),
                root,
            });
        }

        let actual = transcript_digest(&fork.transcript);
        if actual != fork.recorded.transcript {
            return Err(ForkError::TranscriptMismatch {
                recorded: fork.recorded.transcript.clone(),
                actual,
            });
        }

        let (role, history) = split_transcript(&fork.transcript)?;
        let calls = fork.calls()?;
        self.replay(fork, &calls).await?;

        if let Some(recorded) = &fork.recorded.workspace {
            let actual = workspace_digest(workspace).map_err(|source| ForkError::Workspace {
                path: workspace.clone(),
                source,
            })?;
            if &actual != recorded {
                return Err(ForkError::WorkspaceMismatch {
                    recorded: recorded.clone(),
                    actual,
                });
            }
        }

        let mut state = AgentState::new(fork.mode.clone());
        if let Some(role) = role {
            state = state.with_role(role);
        }
        state.history = history.clone();
        state.record = history;
        self.resume(state).map_err(ForkError::Engine)
    }

    /// Replays every recorded call into the fork's workspace, holding each
    /// observation to the recorded one.
    async fn replay(&self, fork: &Fork, calls: &[RecordedCall]) -> Result<(), ForkError> {
        let registry = self.replay_tools(&fork.workspace)?;
        let config = self.config();
        let repeat_notes = config.agent.note_repeated_results;
        let mut replayed: Vec<Message> = Vec::new();
        let mut results: BTreeMap<&str, &str> = calls
            .iter()
            .map(|call| (call.call_id.as_str(), call.result.as_str()))
            .collect();
        for turn in &fork.transcript {
            match turn {
                Turn::System { .. } => {}
                Turn::User { text } => replayed.push(Message::user(text)),
                Turn::Notice { kind, text, from } => {
                    replayed.push(notice_message(kind, text, *from))
                }
                Turn::Assistant { text, tool_calls } => {
                    if !text.is_empty() {
                        replayed.push(Message::assistant(text));
                    }
                    for record in tool_calls {
                        let result = results.remove(record.id.as_str()).ok_or_else(|| {
                            ForkError::UnansweredCall {
                                call_id: record.id.clone(),
                            }
                        })?;
                        self.replayed_observation(
                            &registry,
                            record,
                            result,
                            &replayed,
                            repeat_notes,
                        )
                        .await?;
                        replayed.push(tool_call_message(record));
                    }
                }
                Turn::ToolResult { call_id, text } => {
                    replayed.push(Message::tool_result(call_id, text));
                }
                Turn::Opaque { .. } => unreachable!("calls() refused an opaque turn"),
            }
        }
        Ok(())
    }

    /// Runs one recorded call and returns the observation the model would
    /// have been shown, after holding it to the recorded one.
    async fn replayed_observation(
        &self,
        registry: &ToolRegistry,
        record: &ToolCallRecord,
        recorded: &str,
        replayed: &[Message],
        repeat_notes: bool,
    ) -> Result<String, ForkError> {
        if let Some((_, reason)) = UNREPLAYABLE.iter().find(|(name, _)| *name == record.name) {
            return Err(ForkError::Unreplayable {
                call_id: record.id.clone(),
                tool: record.name.clone(),
                reason: (*reason).to_string(),
            });
        }
        let Some(tool) = registry.get(&record.name) else {
            return Err(ForkError::UnknownTool {
                call_id: record.id.clone(),
                tool: record.name.clone(),
            });
        };
        let Ok(args) = serde_json::from_str(&record.arguments) else {
            // The runtime answered a call whose arguments were not JSON without
            // running it: garbled ([`unparsed_refusal`]) or cut off by the
            // output limit ([`truncated_refusal`]), by why the reply stopped,
            // which the transcript does not hold. The replay gives the answer
            // the recording got, when it is one of the two.
            let answers = [
                unparsed_refusal(&record.name, &record.arguments),
                truncated_refusal(&record.name, &record.arguments),
            ];
            let replayed = answers
                .iter()
                .find(|a| without_harness_values(a) == without_harness_values(recorded))
                .unwrap_or(&answers[0]);
            if without_harness_values(replayed) != without_harness_values(recorded) {
                return Err(ForkError::ResultMismatch {
                    call_id: record.id.clone(),
                    tool: record.name.clone(),
                    recorded: recorded.to_string(),
                    replayed: replayed.clone(),
                });
            }
            return Ok(replayed.clone());
        };
        let output = tool
            .execute(&ToolCall {
                id: record.id.clone(),
                name: record.name.clone(),
                args,
            })
            .await;
        let mut stored = sven_vocab::tool_result_history_text(output.content, output.is_error);
        if repeat_notes {
            let earlier = sven_model::repeat::earlier_identical_results(
                replayed,
                &record.name,
                &record.arguments,
                &stored,
            );
            if earlier > 0 {
                stored.push_str(&sven_model::repeat::repeat_note(earlier));
            }
        }
        if without_harness_values(&stored) != without_harness_values(recorded) {
            if shows_an_older_cut(recorded, &stored) {
                return Err(ForkError::RecordedCut {
                    call_id: record.id.clone(),
                    tool: record.name.clone(),
                    recorded_len: recorded.len(),
                    replayed_len: stored.len(),
                });
            }
            return Err(ForkError::ResultMismatch {
                call_id: record.id.clone(),
                tool: record.name.clone(),
                recorded: recorded.to_string(),
                replayed: stored,
            });
        }
        Ok(stored)
    }

    /// The tools a replayed session would run: the built-in set this engine's
    /// toolset names, then the engine's own tools over them, all confined to
    /// `root`, which the commands' sandbox shows where the engine's root is
    /// shown ([`crate::EngineBuilder::project_root_seen_as`]).
    fn replay_tools(&self, root: &Path) -> Result<ToolRegistry, ForkError> {
        let confined = PathScope::confined(root).map_err(|e| ForkError::Workspace {
            path: root.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidInput, e.to_string()),
        })?;
        let confined = match self.paths().seen_as_path() {
            Some(alias) => confined.seen_as(alias),
            None => confined,
        };
        let runtime = AgentRuntimeContext {
            project_root: Some(root.to_path_buf()),
            path_scope: confined,
            ..AgentRuntimeContext::default()
        };
        let profile = ToolSetProfile::for_selection(
            self.toolset().builtin(),
            AgentMode::Agent,
            Some(root),
            None,
            false,
            Arc::default(),
            Arc::new(tokio::sync::Mutex::new(OutputBufferStore::new())),
        );
        Ok(detached_tool_registry(
            &self.config(),
            self.provider().ok_or(ForkError::NoProvider)?,
            profile,
            runtime,
            self.tools(),
        ))
    }
}

/// Whether `recorded` is shorter than the whole result and carries the
/// omission notice (`[... N ... omitted ...]`) that sven's former per-result
/// cap put in its place. A heuristic on the notice's wording, used only to
/// say why a mismatch cannot be replayed, never to admit one.
fn shows_an_older_cut(recorded: &str, whole: &str) -> bool {
    recorded.len() < whole.len() && recorded.contains("[... ") && recorded.contains(" omitted")
}

/// Splits a recorded transcript into the system prompt it ran under, if it
/// recorded one, and the messages that continue the conversation.
fn split_transcript(transcript: &[Turn]) -> Result<(Option<String>, Vec<Message>), ForkError> {
    let mut role = None;
    let mut history = Vec::new();
    for (at, turn) in transcript.iter().enumerate() {
        match turn {
            Turn::System { text } if at == 0 => role = Some(text.clone()),
            Turn::System { .. } => {
                return Err(ForkError::Unrepresentable {
                    reason: "a system turn outside the first is not a conversation step".into(),
                })
            }
            Turn::User { text } => history.push(Message::user(text)),
            Turn::Notice { kind, text, from } => history.push(notice_message(kind, text, *from)),
            Turn::Assistant { text, tool_calls } => {
                if !text.is_empty() {
                    history.push(Message::assistant(text));
                }
                for record in tool_calls {
                    history.push(tool_call_message(record));
                }
                if text.is_empty() && tool_calls.is_empty() {
                    history.push(Message::assistant(""));
                }
            }
            Turn::ToolResult { call_id, text } => {
                history.push(Message::tool_result(call_id, text));
            }
            Turn::Opaque { role } => {
                return Err(ForkError::Unrepresentable {
                    reason: format!("a {role} turn holds content a conversation cannot hold"),
                })
            }
        }
    }
    Ok((role, history))
}

/// A recorded tool call as the assistant message the kernel stores.
fn tool_call_message(record: &ToolCallRecord) -> Message {
    Message {
        role: Role::Assistant,
        content: MessageContent::ToolCall {
            tool_call_id: record.id.clone(),
            function: sven_model::FunctionCall {
                name: record.name.clone(),
                arguments: record.arguments.clone(),
            },
        },
        reasoning: None,
        sampled: None,
    }
}

/// The conversation message a [`Turn::Notice`] was read from.
fn notice_message(kind: &str, text: &str, from: sven_vocab::NoticeFrom) -> Message {
    Message::user(
        sven_vocab::Notice {
            kind: kind.to_string(),
            text: text.to_string(),
            from,
        }
        .frame(),
    )
}
