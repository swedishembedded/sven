// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The impure turn-execution primitives: the single-turn LLM streaming call,
//! context compaction, tool-argument-JSON repair, and system-prompt
//! assembly.
//!
//! These are deliberately not part of the pure `Machine` state-transition
//! layer in `sven-machines`: `stream_turn` makes the real async LLM call
//! (`sven_model::ModelProvider`) and `compact` decides what to summarize -
//! both are I/O-adjacent turn primitives, not machine transitions. Sits at
//! "domain" tier, below `sven-executors` ("machines" tier), which drives
//! them from effects; `architecture.toml` forbids `sven-machines` from
//! reaching this crate at all.

mod aborted;
pub mod assembly;
mod assembly_focus;
mod assembly_supersede;
mod clock;
mod compact;
mod evidence_kind;
mod fork;
pub mod instruction_index;
pub mod instructions;
mod late_guidance;
#[cfg(test)]
mod late_guidance_tests;
pub mod ledger;
mod ledger_recorder;
mod loop_block;
mod oneshot;
mod repetition;
mod request_images;
mod sampled_checks;
mod time_budget;
mod tool_slots;
pub mod trace;

mod prompt_composer;
pub mod prompts;
pub mod provenance;
mod recall_index;
pub mod reconstruct;
mod runtime_context;
pub mod server_instructions;
mod stall;
pub mod stream_turn;
mod thinking_budget;
mod turn_decoding;

pub use compact::{emergency_compact, todo_block};
pub use fork::{
    apply_summary, estimate_tokens, plan_fork, ForkPlan, COMPACTION_PROMPT, FORK_MARGIN_TOKENS,
};
pub use late_guidance::LateGuidance;
pub use loop_block::SharedLoopBlock;
pub use oneshot::complete_text;
pub use prompts::system_prompt;
pub use recall_index::{recall_index, KEPT_FAILURES, KEPT_RECENT, RECALL_INDEX_MARKER};
pub use runtime_context::AgentRuntimeContext;
pub use stall::{default_first_byte, default_stream_idle, StallLimits, NOTICE_INTERVAL};
pub use stream_turn::{
    set_thinking_budget_override, stream_turn, stream_turn_attributed, thinking_budget_override,
    to_model_schemas, AbortedError, Decoding, ModelResolver, Repetition, StreamedTurn,
    ThinkingBudget, TurnLimits,
};
pub use time_budget::{NoticeReplay, TimeBudget};
