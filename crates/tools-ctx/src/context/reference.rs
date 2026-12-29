// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping agent context small
// without losing evidence for its clients. If your team needs expertise in
// agent context management then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The `context` tool of a session that has none of its large-content
//! actions: it carries only the actions that give earlier evidence back, so
//! a reference in a shortened tool result, or an id in a compaction's recall
//! index, is never a dead end. Where the full `context` tool is registered it
//! carries these actions itself and this tool is not registered.
//!
//! - `expand` (with addressable context): the raw text behind a chunk id;
//! - `recall` and `journal` (with a conversation journal): an earlier output
//!   by its exact id, and entries by exact filters ([`JournalRecall`]).

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_chunks::{EXPAND_ACTION, EXPAND_TOOL_NAME};
use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};

use super::expand::ChunkExpander;
use super::recall::JournalRecall;

const EXPAND_TEXT: &str = "Return the raw text behind a chunk id (c-...) that an earlier tool \
result showed in a shorter form. action=expand, chunk=<id>; optionally first_line and last_line \
to read only part of it. The first line of the result says which chunk and lines these are and \
whether the file it was read from has changed since; a STALE chunk is what the file contained \
then, not now.";
const RECALL_TEXT: &str = "action=recall, id=<id>: an earlier output of this conversation \
exactly as it was kept (entry id conversation#n, call id, chunk id c-..., or sha256); a tool is \
never run again, and the answer says when the output was cut or is gone. action=journal: list \
the conversation's entries by kind, thread, tool, run and step, errors, after; limit (default \
50).";

/// The `context` tool with only the actions that give evidence back.
pub struct ReferenceTool {
    expander: Option<ChunkExpander>,
    recall: Option<JournalRecall>,
    description: String,
}

impl ReferenceTool {
    /// The tool of whichever of the two the session has; `None` when it has
    /// neither, and there is nothing to give back.
    #[must_use]
    pub fn new(expander: Option<ChunkExpander>, recall: Option<JournalRecall>) -> Option<Self> {
        let description = match (&expander, &recall) {
            (None, None) => return None,
            (Some(_), None) => EXPAND_TEXT.to_string(),
            (None, Some(_)) => RECALL_TEXT.to_string(),
            (Some(_), Some(_)) => format!("{EXPAND_TEXT}\n{RECALL_TEXT}"),
        };
        Some(Self {
            expander,
            recall,
            description,
        })
    }
}

#[async_trait]
impl Tool for ReferenceTool {
    fn name(&self) -> &str {
        EXPAND_TOOL_NAME
    }
    /// It reads the session's own evidence and journal.
    fn needs_session(&self) -> bool {
        true
    }

    fn summary(&self) -> &str {
        match self.recall {
            Some(_) => "Get an earlier output of this conversation back exactly, by its id.",
            None => "Return the raw text of a chunk that a shortened tool result referred to.",
        }
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        let mut actions = Vec::new();
        let mut properties = serde_json::Map::new();
        if self.expander.is_some() {
            actions.push(EXPAND_ACTION);
            properties.extend(ChunkExpander::parameters());
        }
        if self.recall.is_some() {
            actions.extend(["recall", "journal"]);
            properties.extend(JournalRecall::parameters());
            properties.insert(
                "limit".into(),
                json!({"type": "integer", "description": "[action=journal] Max entries (default 50)"}),
            );
        }
        properties.insert(
            "action".into(),
            json!({
                "type": "string",
                "enum": actions,
                "description": "Which context operation to perform"
            }),
        );
        let required = if self.recall.is_some() {
            json!(["action"])
        } else {
            json!(["action", "chunk"])
        };
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let action = call.args.get("action").and_then(Value::as_str);
        match (action, &self.expander, &self.recall) {
            (Some(EXPAND_ACTION), Some(expander), _) => expander.expand(call),
            (Some("recall"), _, Some(recall)) => {
                recall.settled().await;
                recall.recall(call, self.expander.as_ref())
            }
            (Some("journal"), _, Some(recall)) => {
                recall.settled().await;
                recall.list(call)
            }
            _ => {
                let schema = self.parameters_schema();
                ToolOutput::err(
                    &call.id,
                    format!(
                        "action must be one of {}",
                        schema["properties"]["action"]["enum"]
                    ),
                )
            }
        }
    }
}
