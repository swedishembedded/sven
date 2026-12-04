// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that learn reusable procedures under
// their operator's control, for its clients. If your team needs expertise in
// self-improving agents with a human in the loop you can procure our services
// by sending an email to info@swedishembedded.com.

//! `skill_propose`: an agent writes down a procedure that worked, as a skill
//! its host may later activate.
//!
//! The proposal goes into the directory the host gave the tool, which is
//! never a skill root, so it changes nothing for any session until the host
//! activates it (`sven_workspace::activate_proposed_skill`). The tool is
//! classified as writing a file, so the permission gate treats it as one.

use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{json, Value};

use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_workspace::write_proposal;

/// Writes skill proposals into one directory the host chose.
pub struct SkillProposeTool {
    dir: PathBuf,
}

impl SkillProposeTool {
    /// A tool writing proposals into `dir`, which the host keeps outside every
    /// skill root and reviews.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
}

#[async_trait]
impl Tool for SkillProposeTool {
    fn name(&self) -> &str {
        "skill_propose"
    }

    fn summary(&self) -> &str {
        "Propose a reusable skill from a procedure that worked, for the host to review."
    }

    fn description(&self) -> &str {
        "Propose a skill: a procedure that worked here and would help with a whole class of \
         later tasks, written as instructions another session can follow. The proposal is \
         reviewed before any session can use it, and this session cannot load it. Propose only \
         what you verified worked; never include secrets, credentials or personal data."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Lowercase segments joined by `/`, e.g. \"engineering/bisect\""
                },
                "description": {
                    "type": "string",
                    "description": "When to use the skill, in one or two sentences"
                },
                "body": {
                    "type": "string",
                    "description": "The instructions, in Markdown"
                }
            },
            "required": ["name", "description", "body"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::WriteFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let text = |key: &str| call.args.get(key).and_then(Value::as_str);
        let (Some(name), Some(description), Some(body)) =
            (text("name"), text("description"), text("body"))
        else {
            return ToolOutput::err(
                &call.id,
                "skill_propose needs 'name', 'description' and 'body'",
            );
        };
        match write_proposal(&self.dir, name, description, body) {
            // The proposal's place on the host is the host's business; the
            // digest names the revision a reviewer will see.
            Ok(written) => ToolOutput::ok(
                &call.id,
                format!(
                    "Proposed skill \"{name}\" (sha256 {}). It is not available until it is \
                     reviewed and activated.",
                    written.skill_md_sha256
                ),
            ),
            Err(e) => ToolOutput::err(&call.id, format!("skill \"{name}\" was not proposed: {e}")),
        }
    }
}
