// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use async_trait::async_trait;
use serde_json::Value;

use sven_hsm::ToolCapability;
use sven_vocab::AgentMode;
pub use sven_vocab::{
    ArtifactRef, OutputCategory, ParkedAnswer, ToolCall, ToolOutput, ToolOutputPart,
};

use crate::policy::ApprovalPolicy;

/// Trait that every built-in and user-defined tool must implement.
///
/// `Send + Sync` natively; in a browser a tool may hold JavaScript values,
/// which are neither (see `sven_rt::MaybeSend`).
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait Tool: sven_rt::MaybeSend + sven_rt::MaybeSync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    /// One line, at most [`crate::summary::SUMMARY_MAX_CHARS`] characters, saying what the
    /// tool is for.
    ///
    /// What the model reads about a tool whose full definition it has not
    /// loaded (see `sven_tool_registry::ToolDescriptor`), and what a search
    /// for the tool matches. Every tool states one; the default is empty only
    /// so that a tool written before summaries existed still compiles, and
    /// the registry then falls back to the first sentence of
    /// [`Self::description`].
    fn summary(&self) -> &str {
        ""
    }
    /// JSON Schema for parameters
    fn parameters_schema(&self) -> Value;
    /// Whether the definition a model is offered carries the optional intent
    /// argument (`sven_vocab::intent`), a few words each call gives to say
    /// what it is for. A tool kept to the fewest tokens (the compact profile
    /// for small-context models) declines it.
    fn offers_intent(&self) -> bool {
        true
    }
    /// Approval level a permission requester in front of the registry
    /// applies (the ACP server's IDE prompt, the MCP server). In an agent
    /// session the kernel decides from [`Self::kernel_capability`] instead.
    fn default_policy(&self) -> ApprovalPolicy;
    /// The agent modes in which this tool is available.
    /// Default: all modes (Research, Plan, Agent).
    fn modes(&self) -> &[AgentMode] {
        &[AgentMode::Research, AgentMode::Plan, AgentMode::Agent]
    }
    /// Describes the shape of this tool's output for context-aware truncation.
    ///
    /// Override this when your tool produces output whose leading or trailing
    /// portion is more useful than a hard cut.  The default is
    /// [`OutputCategory::Generic`] (hard truncation).
    fn output_category(&self) -> OutputCategory {
        OutputCategory::Generic
    }
    /// Whether this tool comes from an external MCP server.
    ///
    /// MCP tools are placed after core tools in the prompt and get their own
    /// cache breakpoint so that toggling MCP servers only invalidates the MCP
    /// section of the prompt cache (not the stable core tools section).
    ///
    /// Built-in tools always return `false`.  `sven-mcp-client`'s `McpTool` returns `true`.
    fn is_mcp(&self) -> bool {
        false
    }
    /// The kernel-level capability bucket this tool exercises: the widest
    /// effect any call of it can have (MCP tools: `NetworkAccess`).
    ///
    /// The kernel gates and audits every call under a capability, so there is
    /// no default: a tool with a side effect that inherited "reads a file"
    /// would run where only reading is allowed, and never be asked about
    /// under manual approval.
    fn kernel_capability(&self) -> ToolCapability;

    /// How long one call may legitimately run, when that is longer than the
    /// executor's watchdog allows a tool (which only catches a hung one): a
    /// tool that does long, bounded work of its own (converting a document
    /// of many pages, each request under its own deadline) says so here.
    /// `None`, the default, keeps the watchdog's limit.
    fn longest_run(&self) -> Option<std::time::Duration> {
        None
    }
    /// Whether the tool works only inside an agent session: it acts on what a
    /// session holds (its mode, its background jobs, its sub-agents, the
    /// person answering it, the context it has loaded) and a direct call
    /// with no session behind it (`sven tool`) has none of. `false`, the
    /// default, for a tool a direct call can run.
    fn needs_session(&self) -> bool {
        false
    }
    /// The capability one call exercises, for a tool whose actions differ in
    /// effect (a memory tool that reads and writes). What the kernel gates
    /// that call under. Defaults to [`Self::kernel_capability`].
    fn call_capability(&self, _args: &Value) -> ToolCapability {
        self.kernel_capability()
    }
    /// The tools a successful call with `args` asks to have offered to the
    /// model in full from now on, in the order asked. Only the discovery tool
    /// has any; every other tool returns none.
    ///
    /// The executor posts them to the kernel after the call succeeds, and the
    /// kernel records them as session state. The call itself must not depend
    /// on this having been applied.
    fn activated_tools(&self, _args: &Value) -> Vec<String> {
        Vec::new()
    }
    /// Execute the tool.  Errors should be wrapped in [`ToolOutput::err`].
    async fn execute(&self, call: &ToolCall) -> ToolOutput;
}
/// The capability of a call to a tool whose `action` argument decides its
/// effect: the capability `actions` names for it, or `widest` for a missing
/// or unknown action - a call that cannot be classified is held to the most
/// the tool can do.
#[must_use]
pub fn capability_by_action(
    args: &Value,
    actions: &[(&str, ToolCapability)],
    widest: ToolCapability,
) -> ToolCapability {
    let action = args.get("action").and_then(Value::as_str);
    actions
        .iter()
        .find(|(name, _)| Some(*name) == action)
        .map_or(widest, |(_, capability)| *capability)
}

/// Trait for providing display metadata for tools in the TUI.
///
/// All methods have sensible defaults.  Implement only what you need.
///
/// **Note:** methods must return pure data (strings, booleans).  No ratatui
/// types here - styling lives in `sven-tui`.
pub trait ToolDisplay: Send + Sync {
    /// Short display name shown in collapsed view (e.g., "Shell", "Read").
    fn display_name(&self) -> &str;

    /// Single-character (or short) symbol/icon for this tool category.
    ///
    /// Shown before the tool name in collapsed view.  Default: `"▶"`.
    fn icon(&self) -> &str {
        "▶"
    }

    /// Generate a one-line summary for collapsed view.
    ///
    /// `args` is the parsed JSON arguments passed to the tool call.
    /// Return an empty string to show only the display name.
    fn collapsed_summary(&self, _args: &serde_json::Value) -> String {
        String::new()
    }

    /// Whether this tool supports diff rendering in expanded view.
    fn supports_diff(&self) -> bool {
        false
    }

    /// Category hint used by the TUI to apply appropriate styling.
    ///
    /// - `"file"` - file operations (read/write/edit/delete)
    /// - `"shell"` - shell/terminal commands
    /// - `"search"` - search and grep operations
    /// - `"web"` - web fetch and search
    /// - `"system"` - todos, lints, mode changes
    /// - `"agent"` - sub-agent / delegation tools
    /// - `""` - generic / no category
    fn category(&self) -> &str {
        ""
    }
}

/// Registry for looking up display metadata for tools.
pub struct ToolDisplayRegistry {
    displays: std::collections::HashMap<String, std::sync::Arc<dyn ToolDisplay>>,
}

impl ToolDisplayRegistry {
    pub fn new() -> Self {
        Self {
            displays: std::collections::HashMap::new(),
        }
    }

    pub fn register<T: ToolDisplay + 'static>(&mut self, name: impl Into<String>, display: T) {
        self.displays
            .insert(name.into(), std::sync::Arc::new(display));
    }

    /// Register a display by shared reference. Used when the same instance
    /// is registered as a tool and as a display (e.g. via `ToolRegistry::register_with_display`).
    pub fn register_arc(
        &mut self,
        name: impl Into<String>,
        display: std::sync::Arc<dyn ToolDisplay>,
    ) {
        self.displays.insert(name.into(), display);
    }

    pub fn get(&self, name: &str) -> Option<&dyn ToolDisplay> {
        self.displays.get(name).map(|b| b.as_ref())
    }
}

impl Default for ToolDisplayRegistry {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use serde_json::{json, Value};

    use super::*;
    use crate::policy::ApprovalPolicy;

    // -- OutputCategory --

    #[test]
    fn output_category_default_is_generic() {
        assert_eq!(OutputCategory::default(), OutputCategory::Generic);
    }

    #[test]
    fn output_category_variants_are_distinct() {
        assert_ne!(OutputCategory::HeadTail, OutputCategory::MatchList);
        assert_ne!(OutputCategory::HeadTail, OutputCategory::FileContent);
        assert_ne!(OutputCategory::HeadTail, OutputCategory::Generic);
        assert_ne!(OutputCategory::MatchList, OutputCategory::FileContent);
        assert_ne!(OutputCategory::MatchList, OutputCategory::Generic);
        assert_ne!(OutputCategory::FileContent, OutputCategory::Generic);
    }

    #[test]
    fn output_category_copy_semantics() {
        let a = OutputCategory::HeadTail;
        let b = a; // Copy - no move
        assert_eq!(a, b);
    }

    // -- Tool trait default output_category --

    struct MinimalTool;

    #[async_trait]
    impl Tool for MinimalTool {
        fn name(&self) -> &str {
            "minimal"
        }
        fn kernel_capability(&self) -> crate::ToolCapability {
            crate::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "a minimal tool"
        }
        fn parameters_schema(&self) -> Value {
            json!({ "type": "object" })
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &ToolCall) -> ToolOutput {
            ToolOutput::ok(&call.id, "ok")
        }
    }

    #[test]
    fn tool_default_output_category_is_generic() {
        assert_eq!(MinimalTool.output_category(), OutputCategory::Generic);
    }

    struct HeadTailTool;

    #[async_trait]
    impl Tool for HeadTailTool {
        fn name(&self) -> &str {
            "ht"
        }
        fn kernel_capability(&self) -> crate::ToolCapability {
            crate::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "produces terminal output"
        }
        fn parameters_schema(&self) -> Value {
            json!({ "type": "object" })
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        fn output_category(&self) -> OutputCategory {
            OutputCategory::HeadTail
        }
        async fn execute(&self, call: &ToolCall) -> ToolOutput {
            ToolOutput::ok(&call.id, "ok")
        }
    }

    #[test]
    fn tool_can_override_output_category() {
        assert_eq!(HeadTailTool.output_category(), OutputCategory::HeadTail);
    }

    #[test]
    fn overridden_category_differs_from_default() {
        assert_ne!(
            HeadTailTool.output_category(),
            MinimalTool.output_category()
        );
    }
}
