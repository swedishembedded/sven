// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The records and enumerations an entry's [`Body`](crate::Body) carries
//! beside its text: where a step ran, what it used, how an attempt or a run
//! ended, why a context segment ended, and the state a loop command was made
//! against.

use serde::{Deserialize, Serialize};
use sven_vocab::{CompactionStrategyUsed, ContextRewrite};

/// Where a step execution ran (RUN-8).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Environment {
    /// The environment's id, when a server named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The directory the step's tools were rooted in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
}

/// One repository a step execution read or wrote, with its commits (RUN-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryUse {
    /// The repository's root.
    pub path: String,
    pub access: Access,
    /// HEAD when the step started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_before: Option<String>,
    /// HEAD when the attempt ended, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_after: Option<String>,
}

/// One artifact version a step execution used as an input (SL-SPEC-002
/// ART-5): the version the run resolved for an input the step reads, named by
/// the id and digest the input carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactUse {
    /// The run's input that named the version.
    pub input: String,
    /// The version's id.
    pub version: String,
    /// `sha256:<hex>` of its bytes, as the run checked them.
    pub digest: String,
}

/// What a step did with a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}

/// What a nested thread is (NST-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadWhat {
    /// A subagent's thread.
    Agent,
    /// The thread of a loop step that has a context of its own.
    Step,
}

/// How an attempt of a step execution ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    Completed,
    Failed,
    /// The attempt is asked again.
    Retried,
    /// A person skipped the step.
    Skipped,
    #[serde(other)]
    Unknown,
}

/// How a run ended (RUN-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunConclusion {
    Completed,
    Failed,
    Cancelled,
    Superseded,
    /// A bound stopped it; it can be resumed from its checkpoint.
    Stopped,
    #[serde(other)]
    Unknown,
}

/// A record of a run (its trajectory, its audit log) that the server keeps
/// as a stored payload, named by the lowercase hex SHA-256 of the bytes it
/// holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub digest: String,
    /// The bytes the payload holds.
    pub bytes: u64,
    /// Only in entries of releases that cut a long record: the payload holds
    /// its first `kept_bytes` of `total_bytes`. A record is kept whole since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<RecordCut>,
}

/// How much of a record a payload kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordCut {
    pub total_bytes: u64,
    pub kept_bytes: u64,
}

/// Why a context segment ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ContextCause {
    /// The history was compacted.
    Compaction {
        strategy: CompactionStrategyUsed,
        tokens_before: usize,
        tokens_after: usize,
        /// The tool round of the turn it happened in; 0 before the turn's
        /// first request, and in entries written before it was recorded.
        #[serde(default, skip_serializing_if = "is_zero_round")]
        round: u32,
    },
    /// A request did not extend the one before.
    Rewrite { rewrite: ContextRewrite },
    #[serde(other)]
    Unknown,
}

/// The state a command that changes a loop is made against, and the state
/// its accepted or refused entry names (PRO-4): the run, the revision, and
/// the step execution and attempt running. A field left out names nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommandState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// The item of a repeated step the step execution runs, when it runs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// What kind of possible defect a diagnostic flag marks (DIA-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticKind {
    /// An error the session reported.
    Error,
    /// A stream lost events, so the record has a gap.
    EventsDropped,
    /// A refused command.
    Refused,
    /// The person asked for it to be reported.
    Reported,
    #[serde(other)]
    Unknown,
}

/// Why a new version of the conversation starts (ADR 0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionCause {
    /// The person changed the words of a message.
    Edit,
    /// The person asked for an answer again.
    Regenerate,
    /// An answer that failed is asked for again.
    Retry,
    #[serde(other)]
    Unknown,
}

/// A tool call of a service the person connected to a server, as that server
/// looked it up (ADR 0014): which service and account, the tool by the
/// service's own name, and whether the person's setting for the tool asks
/// about each call, so that no automatic approval answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorCall {
    pub service: String,
    pub account: String,
    pub tool: String,
    #[serde(default)]
    pub asks: bool,
}

/// For how long the person allowed a call that sends their data to a model
/// they had not allowed (ADR 0014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharingReach {
    /// This call only.
    Once,
    /// The model is allowed from now on.
    Always,
    #[serde(other)]
    Unknown,
}

/// A call that needs a model to which the person has not allowed sharing
/// their data: the question is theirs alone (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSharing {
    /// The model the data would go to.
    pub model: String,
    /// What the person allowed, once they decided; absent while the call
    /// waits and when they refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<SharingReach>,
}

/// How much of the model's context window the conversation fills after a
/// turn: what the next request reads (ADR 0014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    /// Tokens the next request reads: the last request's input, with what
    /// came from the provider's cache, and the reply it produced.
    pub used: u64,
    /// The model's context window in tokens, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

/// Who moved a conversation to another place (ADR 0014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveInitiator {
    /// The person asked for it.
    Person,
    /// The agent suggested it and the person agreed.
    Agent,
    #[serde(other)]
    Unknown,
}

fn is_zero_round(round: &u32) -> bool {
    *round == 0
}
