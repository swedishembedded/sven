// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The vocabulary of a context compaction: which strategy ran, and the
//! record the conversation store keeps of it.

/// Which compaction strategy was executed when context compaction fired.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompactionStrategyUsed {
    /// The model wrote notes on a fork of the conversation (the real
    /// messages, then one instruction), and the notes replaced the history.
    Fork,
    /// Structured Markdown checkpoint with typed sections. Recorded by older
    /// versions; sessions that hold it still load.
    Structured,
    /// Legacy free-form narrative summary. Recorded by older versions.
    Narrative,
    /// Emergency fallback: history was dropped without a model summary call
    /// because the session was too large to fit even a compaction prompt.
    Emergency,
}

impl std::fmt::Display for CompactionStrategyUsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompactionStrategyUsed::Fork => write!(f, "fork"),
            CompactionStrategyUsed::Structured => write!(f, "structured"),
            CompactionStrategyUsed::Narrative => write!(f, "narrative"),
            CompactionStrategyUsed::Emergency => write!(f, "emergency"),
        }
    }
}

/// One context compaction, as the conversation store remembers it.
///
/// The same facts as [`SessionEvent::ContextCompacted`](crate::SessionEvent::ContextCompacted), kept where a lagging
/// or dropped event stream cannot lose them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompactionRecord {
    /// The conversation thread that was compacted.
    pub thread: String,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub strategy: CompactionStrategyUsed,
    /// Agentic loop round in which compaction fired (0 = pre-submit).
    pub turn: u32,
}
