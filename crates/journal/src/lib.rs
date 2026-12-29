// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The conversation journal: the one canonical, append-only record of a
//! conversation, from which every view (the chat, a run's graph, the files,
//! the execution, an export) is computed. `docs/internals/journal.md`
//! describes it; SL-SPEC-002 section 4 is its specification.
//!
//! - [`Entry`]: conversation, thread, a number per conversation, the
//!   [`Writer`], the time and a typed [`Body`]. Addressed by [`EntryId`]
//!   (`<conversation>#<seq>`). Never changed once written.
//! - [`Body`]: the closed set of kinds this release writes, and
//!   [`Body::Unknown`] for a kind a later release adds, which this one skips.
//!   Long text is a [`Content::Stored`] reference by digest, not inline.
//! - [`EventFold`]: the journal derived from the session event stream
//!   (`sven_vocab::SessionEvent`), a pure fold, so there is one event
//!   vocabulary and the journal is its record of completed parts.
//! - [`JournalFile`] and [`read`]: the local store, one `fsync`ed
//!   append-only file per conversation. [`Journal`]: the handle a session
//!   writes through.
//! - [`chat`]: the chat view, from the entries alone.
//! - [`JournalReader`], [`Kept`] and [`select`]: recall by exact id and
//!   filter, and what became of a content (kept, cut, removed, damaged).
//! - [`CommandOutputs`]: the whole output of commands, kept as it is written
//!   whatever its length, while the disk has room.
//! - [`run_steps`]: where each step of a run stands, from the entries alone;
//!   [`task_states`] folds them into tasks.
//!
//! # Why a crate of its own, at the foundation tier
//!
//! The format is read by everything above the kernel: the control protocol
//! (`sven-control`, kernel tier) uploads it, the session controller
//! (`sven-frontend`) and the SDK's harness runs write it, and an embedding
//! application reads it. `sven-session-store` (services tier) is the ATIF
//! trajectory store, a different record (a training-grade capture rewritten
//! whole, not an append-only log), and putting the journal there would make
//! the kernel-tier protocol unable to name an entry. Like `atif`, the
//! journal's format and its file live together in one foundation crate that
//! depends only on the vocabulary it records (`sven-vocab`) and the one way a
//! file is replaced (`sven-roots`).

mod body;
mod chat;
mod due;
mod entry;
mod flags;
mod fold;
mod id;
mod kept;
mod live;
mod offered;
mod outputs;
mod raw;
mod reader;
mod rebase;
mod select;
mod shapes;
mod spool;
mod steps;
mod store;
mod writer;

pub use body::{
    Access, ArtifactUse, AttemptOutcome, Body, CommandState, ConnectorCall, Content, ContextCause,
    ContextUse, DataSharing, DiagnosticKind, Environment, MoveInitiator, RecordCut, RepositoryUse,
    Role, RunConclusion, RunRecord, SharingReach, ThreadWhat, VersionCause, INLINE_LIMIT,
};
pub use chat::{chat, shown_entries, thread_entries, ChatItem, ToolOutcome};
pub use due::DueResults;
pub use entry::{Entry, Writer, WriterKind, MAIN_THREAD};
pub use flags::{flag_for, SYSTEM_RUN_FAILURES};
pub use fold::{EventFold, Folded};
pub use id::{is_conversation_id, EntryId, EntryIdError};
pub use kept::KeptOutput;
pub use live::finish_outputs;
pub use outputs::{CommandOutputs, OutputWriter, ToolJournal, DEFAULT_MIN_FREE_BYTES};
pub use raw::{Fact, RawEntry, Rebased};
pub use reader::{read, read_payload, read_raw, JournalReader, Kept, Part};
pub use select::{is_failure, select, Filter};
pub use steps::{run_steps, task_states, RunSteps, StepState, StepStatus};
pub use store::JournalFile;
pub use writer::{Clock, Journal};
