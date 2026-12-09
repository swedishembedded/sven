//! `sven-hsm` - a deterministic Hierarchical State Machine kernel.
//!
//! This crate is the foundation of the Sven runtime. It owns **all control
//! flow**: the LLM is an untrusted reasoning service that only returns typed
//! [`Event`]s, tools run only via typed [`Effect`]s the machine emits, and a
//! single permission choke point makes unsafe tool use unrepresentable.
//!
//! The crate depends only on `sven-vocab` (the pure session-event vocabulary
//! `UiEvent` re-exports), plus `serde`, `serde_json`, `uuid`, `thiserror`, and
//! `tokio` (for `observation`'s broadcast channel only - the crate has no
//! `async-trait` and no active-object execution machinery). Everything else
//! in Sven is built on top of it.
//!
//! # The spine
//!
//! ```text
//! LLM proposes -> HSM decides -> Effect executor acts -> Events record reality
//!              -> Guards enforce safety -> Humans approve irreversible steps
//! ```
//!
//! Every transition function is **pure**: it mutates only the extended
//! [`Context`] and *returns* [`Effect`]s; it performs no I/O. `sven-kernel`
//! (a separate crate, one tier up) executes those effects on separate tasks
//! and feeds results back as [`Event`]s, preserving run-to-completion via a
//! single consumer task.
//!
//! # Architecture
//!
//! | Module | Responsibility |
//! |--------|----------------|
//! | [`ids`] | newtype identifiers wrapping [`uuid::Uuid`] |
//! | [`event`] | the [`Event`] vocabulary + payload-free [`EventKind`] |
//! | [`effect`] | the [`Effect`] vocabulary + [`EffectKind`] |
//! | [`context`] | extended state ([`Context`]) - "what is known" |
//! | [`status`] | [`Reaction`] - what a handler returns |
//! | [`machine`] | the [`Machine`] trait user state machines implement |
//! | [`dispatch`] | the generic HSM engine ([`Hsm`]) - Super walk + LCA + entry/exit + Init, and event-sourcing [`replay`] |
//! | [`submachine`] | hierarchical composition ([`Submachine`], [`ErasedMachine`]) |
//! | [`permissions`] | [`PermissionPolicy`] + [`validate_effects_are_allowed`] choke point |
//! | [`contract`] | [`ChildRunContract`] - what a child run inherits and may never widen |
//! | [`audit`] | [`AuditRecord`], the dispatch log [`replay`] rebuilds from |
//! | [`observation`] | the outward broadcast plane ([`ObservationSink`], [`UiEvent`]) |
//! | [`error`] | [`MachineError`] |
//!
//! # Building a machine
//!
//! Implement [`Machine`] for your state enum, then drive it with [`Hsm`] (pure,
//! synchronous, perfect for tests) or `sven_kernel::ErasedRuntime`
//! (async, with real effect execution, in the separate `sven-kernel` crate).
//! `sven_hsm::testing` (the `testing` feature) holds a worked 3-level example.

#![warn(missing_docs)]

pub mod audit;
pub mod capability;
pub mod context;
pub mod contract;
pub mod dispatch;
pub mod effect;
pub mod error;
pub mod event;
pub mod ids;
pub mod machine;
pub mod observation;
pub mod permissions;
pub mod report;
pub mod snapshot;
pub mod status;
pub mod submachine;
#[cfg(feature = "testing")]
pub mod testing;

// ---- Curated public API re-exports ----

pub use audit::{
    AuditOutcome, AuditRecord, ToolAuditOutcome, ToolAuditRecord, TOOL_RESULT_AUDIT_CAP,
};
pub use context::{
    Context, PendingApproval, PendingQuestion, PermissionState, Principal, SafetyState,
};
pub use contract::ChildRunContract;
pub use dispatch::{replay, DispatchOutcome, Hsm};
pub use effect::{Effect, EffectKind, GatedCall};
pub use error::{MachineError, Result};
pub use event::{
    Event, EventKind, InternalEvent, ProposedToolCall, COMPACTION_FINISHED, CONTEXT_EXHAUSTED,
    TRANSIENT, TURN_TRUNCATED, TURN_WATCHDOG,
};
pub use ids::{ApprovalId, CorrelationId, MachineId, QuestionId, TaskId, TimerId, ToolCallId};
pub use machine::Machine;
pub use observation::{CompactionStrategyUsed, ObservationSink, UiEvent};
pub use permissions::{
    capability_for_tool_name, classify, known_capability_for_tool_name,
    validate_effects_are_allowed, EffectDisposition, PermissionPolicy, PermissionPolicyBuilder,
    ToolCapability,
};
pub use report::{AuditTrailHandle, ErasedReport, RuntimeStatus, StateLabel};

pub use snapshot::{RestoreError, Snapshot};
pub use status::Reaction;
pub use submachine::{ErasedMachine, Submachine, SubmachineOutcome};
/// A monotonic instant that works on every host (`sven_rt::Instant`).
pub use sven_rt::Instant;
