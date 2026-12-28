// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Context/reference tools: the memory-mapped RLM context store
//! (`context_open`/`context_read`/`context_grep`), project knowledge
//! (`list_knowledge`/`search_knowledge`), and the compound `memory` tool
//! that composes both KV memory and the knowledge tools.
//!
//! `MemoryTool` constructs and delegates to `ListKnowledgeTool` and
//! `SearchKnowledgeTool`, which is why the memory and knowledge tools share
//! this crate; `list_knowledge` and `search_knowledge` are the only
//! consumers of `sven_workspace::SharedKnowledge`. The `context/` tools have
//! no code-level coupling to knowledge/memory and are grouped here as
//! reference material loaded into the agent's context.
//!
//! `GrepMatch`, shared with `sven-tools-fs`'s `buffer/store.rs`, lives in
//! `sven-tool-api` (kernel tier).
pub mod context;
pub mod knowledge;
pub mod memory;

pub use context::{
    ChunkExpander, ContextGrepTool, ContextOpenTool, ContextReadTool, ContextStore, JournalRecall,
    ReferenceTool, SubQueryRunner,
};
pub use knowledge::{ListKnowledgeTool, SearchKnowledgeTool};
pub use memory::{MemoryConfig, MemoryTool};
