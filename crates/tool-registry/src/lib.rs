// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The concrete tool registry and the config-driven policy engine built on
//! top of `sven-tool-api`'s trait/type vocabulary.
pub mod analysis;
pub mod descriptor;
pub mod expansion;
pub mod fuzzy;
pub mod index;
pub mod matches;
pub mod pending;
pub mod policy;
pub mod refusal;
pub mod registry;
pub mod search;

pub use descriptor::{capability_label, ToolDescriptor};
pub use expansion::Expansion;
pub use index::FieldWeights;
pub use matches::{present_matches, RELATED_NAMES};
pub use pending::PendingTools;
pub use policy::{NamePolicy, ToolPolicy};
pub use registry::disclosure::{
    Disclosure, OfferedTools, ToolCatalog, ToolOffer, CORE_TOOLS, DISCOVERY_TOOL,
};
pub use registry::{SharedToolDisplays, SharedTools, ToolDisplayInfo, ToolRegistry, ToolSchema};
pub use search::{Bm25Ranker, PreparedRanking, RankedTool, RankingParams, ToolRanker};
// Re-export the tool-api vocabulary a registry consumer typically needs
// alongside the registry itself, so `sven_tool_registry::{Tool, ToolCall,
// ApprovalPolicy, ...}` works without an extra `sven-tool-api` dependency.
pub use sven_tool_api::mentions::{MentionedTools, MENTION_BUDGET_BYTES};
pub use sven_tool_api::{
    ApprovalPolicy, PermissionRequester, Tool, ToolCall, ToolCapability, ToolDisplay,
    ToolDisplayRegistry, ToolOutput, ToolOutputPart,
};
