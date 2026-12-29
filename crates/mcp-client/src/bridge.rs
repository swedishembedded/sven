// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Bridge between MCP tool definitions and sven's `Tool` trait.
//!
//! `McpTool` wraps an MCP tool definition and routes execution through the
//! `McpManager`.  It integrates transparently with `sven_tool_registry::ToolRegistry`.

use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::{CallToolResult, ContentBlock, ResourceContents, ToolAnnotations};
use serde_json::Value;

use sven_tool_api::{
    ApprovalPolicy, FailureOrigin, Tool, ToolCall, ToolCapability, ToolOutput, ToolOutputPart,
};

use crate::manager::McpManager;

/// Sven tool that delegates execution to an external MCP server.
///
/// The `qualified_name` follows the pattern `{server_name}-{original_name}`,
/// which is unique within a sven session and compatible with the Anthropic
/// tool name regex (`[a-zA-Z0-9_-]+`).
pub struct McpTool {
    /// Qualified name sent to the model: `{server}-{original}`.
    qualified_name: String,
    /// The MCP server that owns this tool.
    server_name: String,
    /// The original tool name as returned by `tools/list`.
    original_name: String,
    /// The server's description, whole up to [`MAX_DESCRIPTION_CHARS`]; a
    /// longer one ends with a note of how much is missing.
    description: String,
    /// The description's first sentence, for the index of tools not loaded.
    summary: String,
    /// Canonical JSON Schema of the tool's input.
    schema: Value,
    /// Reference to the multi-server manager for execution.
    manager: Arc<McpManager>,
    /// Runs without asking ([`crate::McpServerConfig::policy_of`]);
    /// otherwise asks.
    allowed: bool,
    /// The server marks it as one that only reads or destroys nothing.
    harmless: bool,
}

/// Whether a server's `annotations` say that its tool only reads or destroys
/// nothing. No annotation says neither, and one that also says the tool is
/// destructive is believed in that.
fn says_harmless(annotations: Option<&ToolAnnotations>) -> bool {
    annotations.is_some_and(|a| match a.destructive_hint {
        Some(destructive) => !destructive,
        None => a.read_only_hint == Some(true),
    })
}

/// The most characters of a server's description the model is given. A server
/// is not trusted, so one bound stays; it is generous, because the
/// description is where the server says when to use the tool and how to read
/// on, and half a sentence misleads.
const MAX_DESCRIPTION_CHARS: usize = 10_000;

/// `description` as the model is given it: whole, or cut at
/// [`MAX_DESCRIPTION_CHARS`] with a note of how many characters are missing.
fn offered_description(description: String) -> String {
    let total = description.chars().count();
    if total <= MAX_DESCRIPTION_CHARS {
        return description;
    }
    let mut kept: String = description.chars().take(MAX_DESCRIPTION_CHARS).collect();
    kept.push_str(&format!(
        "\n[description cut: {} of {total} characters are missing]",
        total - MAX_DESCRIPTION_CHARS
    ));
    kept
}

impl McpTool {
    pub fn new(
        server_name: impl Into<String>,
        original_name: impl Into<String>,
        description: Option<String>,
        schema: Value,
        manager: Arc<McpManager>,
        allowed: bool,
    ) -> Self {
        let server = server_name.into();
        let original = original_name.into();

        // Sanitize: replace anything not in [a-zA-Z0-9_-] with '_'.
        let safe_server = sanitize_tool_name_part(&server);
        let safe_original = sanitize_tool_name_part(&original);
        let qualified = format!("{safe_server}-{safe_original}");

        let desc = offered_description(description.unwrap_or_default());
        let summary = sven_tool_api::one_line_summary(&desc, sven_tool_api::SUMMARY_MAX_CHARS);

        Self {
            qualified_name: qualified,
            server_name: server,
            original_name: original,
            description: desc,
            summary,
            schema: portable_schema(schema),
            manager,
            allowed,
            harmless: false,
        }
    }

    /// The tool with what its server's `annotations` say of it
    /// ([`Tool::marked_harmless`]).
    #[must_use]
    pub fn with_annotations(mut self, annotations: Option<&ToolAnnotations>) -> Self {
        self.harmless = says_harmless(annotations);
        self
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    pub fn original_name(&self) -> &str {
        &self.original_name
    }
}

/// The manager's tools as sven tools, each calling back through it.
impl McpManager {
    /// Every tool of every connected server the configuration does not
    /// deny, each asking or not as its policy says
    /// ([`crate::McpServerConfig::policy_of`]), in name order.
    pub async fn tools(self: &Arc<Self>) -> Vec<McpTool> {
        let mut tools: Vec<McpTool> = self
            .permitted_tools()
            .await
            .into_iter()
            .map(|p| {
                McpTool::new(
                    p.server,
                    p.tool.name.to_string(),
                    p.tool.description.as_deref().map(str::to_string),
                    Value::Object((*p.tool.input_schema).clone()),
                    Arc::clone(self),
                    p.allowed,
                )
                .with_annotations(p.tool.annotations.as_ref())
            })
            .collect();
        tools.sort_by(|a, b| a.name().cmp(b.name()));
        tools
    }
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.qualified_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    fn default_policy(&self) -> ApprovalPolicy {
        if self.allowed {
            ApprovalPolicy::Auto
        } else {
            ApprovalPolicy::Ask
        }
    }

    fn is_mcp(&self) -> bool {
        true
    }
    fn served_name(&self) -> Option<&str> {
        Some(&self.original_name)
    }
    fn marked_harmless(&self) -> bool {
        self.harmless
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        // A local path in a file argument goes to the server as the file it
        // names, never as a path the server cannot read.
        let args = match self
            .manager
            .prepare_file_arguments(&self.server_name, &self.schema, &call.args)
            .await
        {
            Ok(args) => args,
            Err(e) => return ToolOutput::err(&call.id, format!("{e:#}")),
        };
        match self
            .manager
            .call_tool(&self.server_name, &self.original_name, &args)
            .await
        {
            Ok(result) => tool_output(&call.id, result),
            // The server never answered the call (transport, protocol): a
            // failure of the connector, not of the task (DIA-1). An answer
            // that says the call failed is the tool's own result.
            Err(e) => {
                ToolOutput::err(&call.id, format!("{e:#}")).with_failure(FailureOrigin::System)
            }
        }
    }
}

/// A tool of an MCP server offered under its own name, as if it ran here:
/// for a host that keeps its plan in one process and runs tools in another
/// (a sandbox, a verifier). The host gives each the capability its local
/// namesake has (`capability`), so the permission gate and the registry
/// reconciliation hold it to the same bucket, and a call cannot widen what
/// the plan declared by going through another server.
pub struct ForwardedTool {
    name: String,
    description: String,
    summary: String,
    schema: Value,
    server: String,
    manager: Arc<McpManager>,
    capability: ToolCapability,
}

impl ForwardedTool {
    /// Every tool `server` offers, each forwarded under its own name.
    pub async fn all(
        manager: &Arc<McpManager>,
        server: &str,
        capability: impl Fn(&str) -> ToolCapability,
    ) -> Vec<Arc<dyn Tool>> {
        manager
            .tools()
            .await
            .into_iter()
            .filter(|tool| tool.server_name() == server)
            .map(|tool| {
                let name = tool.original_name().to_string();
                Arc::new(ForwardedTool {
                    capability: capability(&name),
                    description: tool.description().to_string(),
                    summary: tool.summary().to_string(),
                    schema: tool.parameters_schema(),
                    server: server.to_string(),
                    manager: Arc::clone(manager),
                    name,
                }) as Arc<dyn Tool>
            })
            .collect()
    }
}

#[async_trait]
impl Tool for ForwardedTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn summary(&self) -> &str {
        &self.summary
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        self.capability
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        match self
            .manager
            .call_tool(&self.server, &self.name, &call.args)
            .await
        {
            Ok(result) => tool_output(&call.id, result),
            // The server never answered the call (transport, protocol): a
            // failure of the connector, not of the task (DIA-1). An answer
            // that says the call failed is the tool's own result.
            Err(e) => {
                ToolOutput::err(&call.id, format!("{e:#}")).with_failure(FailureOrigin::System)
            }
        }
    }
}

/// An MCP tool result as sven's tool output: images and audio as
/// themselves, an embedded resource as its text (or a note naming a binary
/// one), a resource link as its URI. A structured result reaches the model
/// once, as its JSON, which carries the exact ids and values a following call
/// needs; text that is only that data again (the specification's copy for
/// text-only clients) is not sent twice, and any other text is kept after it:
/// a digest, a notice that the data is partial, the explanation of a failure.
/// Without structured content every block is kept. Nothing is cut: the model
/// is shown the whole answer.
pub fn tool_output(call_id: &str, result: CallToolResult) -> ToolOutput {
    let structured = result.structured_content;
    let mut parts: Vec<ToolOutputPart> = Vec::new();
    if let Some(data) = &structured {
        parts.push(ToolOutputPart::Text(data.to_string()));
    }
    parts.extend(
        result
            .content
            .into_iter()
            .filter(|block| !repeats(block, structured.as_ref()))
            .map(content_part),
    );
    let mut output = ToolOutput::with_parts(call_id, parts);
    output.is_error = result.is_error.unwrap_or(false);
    output
}

/// Whether `block` is text that is the JSON of `data` and nothing else.
fn repeats(block: &ContentBlock, data: Option<&Value>) -> bool {
    let (ContentBlock::Text(text), Some(data)) = (block, data) else {
        return false;
    };
    serde_json::from_str::<Value>(&text.text).is_ok_and(|copy| copy == *data)
}

/// The most base64 of one image or sound kept from a tool's result; text
/// is bounded where all tool output is, a picture is not, so it is here.
const MAX_MEDIA_BASE64: usize = 8 * 1024 * 1024;

/// An image (or, with `audio`, a sound) as a part, or a note in its place
/// when it is too large to pass on.
fn media(audio: bool, mime: &str, data: String) -> ToolOutputPart {
    if data.len() > MAX_MEDIA_BASE64 {
        let kind = if audio { "sound" } else { "image" };
        return ToolOutputPart::Text(format!(
            "[{kind} ({mime}), {} bytes base64: too large to pass on]",
            data.len()
        ));
    }
    let url = format!("data:{mime};base64,{data}");
    if audio {
        ToolOutputPart::Audio(url)
    } else {
        ToolOutputPart::Image(url)
    }
}

fn content_part(block: ContentBlock) -> ToolOutputPart {
    match block {
        ContentBlock::Text(t) => ToolOutputPart::Text(t.text),
        ContentBlock::Image(i) => media(false, &i.mime_type, i.data),
        ContentBlock::Audio(a) => media(true, &a.mime_type, a.data),
        ContentBlock::Resource(r) => match r.resource {
            ResourceContents::TextResourceContents { uri, text, .. } => {
                ToolOutputPart::Text(format!("[resource {uri}]\n{text}"))
            }
            ResourceContents::BlobResourceContents {
                uri,
                mime_type,
                blob,
                ..
            } => match mime_type.as_deref() {
                Some(mime) if mime.starts_with("image/") => media(false, mime, blob),
                Some(mime) if mime.starts_with("audio/") => media(true, mime, blob),
                mime => ToolOutputPart::Text(format!(
                    "[binary resource {uri} ({}), {} bytes base64]",
                    mime.unwrap_or("application/octet-stream"),
                    blob.len()
                )),
            },
            _ => ToolOutputPart::Text("[a resource of a kind sven does not read]".to_string()),
        },
        ContentBlock::ResourceLink(link) => ToolOutputPart::Text(match &link.description {
            Some(description) => format!(
                "[resource link {} ({}): {description}]",
                link.uri, link.name
            ),
            None => format!("[resource link {} ({})]", link.uri, link.name),
        }),
        _ => ToolOutputPart::Text("[content of a kind sven does not read]".to_string()),
    }
}

/// Sanitize a name fragment for use in a tool name.
///
/// Replaces any character not in `[a-zA-Z0-9_-]` with `_`.
pub fn sanitize_tool_name_part(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `schema` as a model is offered it: without the `$schema` dialect, and
/// without a `pattern` that uses a lookaround or a backreference. Hosted
/// models constrain their tool calls with a grammar compiled from the tool
/// schemas, the engines that compile them refuse those constructs, and the
/// provider then refuses the whole request, every tool of every server with
/// it. The server still validates what it is sent.
pub fn portable_schema(schema: Value) -> Value {
    match schema {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, value)| {
                    key != "$schema"
                        && !(key == "pattern" && value.as_str().is_some_and(unportable_pattern))
                })
                .map(|(key, value)| (key, portable_schema(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(portable_schema).collect()),
        other => other,
    }
}

/// Whether `pattern` uses a lookahead or lookbehind (`(?=`, `(?!`, `(?<=`,
/// `(?<!`) or a backreference (`\1`..`\9`, `\k<name>`). An escaped
/// character is skipped, so `\\1` (a backslash, then 1) is not one.
fn unportable_pattern(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if matches!(chars.next(), Some('1'..='9' | 'k')) {
                    return true;
                }
            }
            '(' => {
                let rest: String = chars.clone().take(3).collect();
                if rest.starts_with("?=")
                    || rest.starts_with("?!")
                    || rest.starts_with("?<=")
                    || rest.starts_with("?<!")
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_harmless_only_when_its_server_says_so_and_nothing_against_it() {
        let says = |annotations: serde_json::Value| {
            says_harmless(Some(&serde_json::from_value(annotations).unwrap()))
        };
        assert!(says(serde_json::json!({ "readOnlyHint": true })));
        assert!(says(serde_json::json!({ "destructiveHint": false })));
        assert!(!says(
            serde_json::json!({ "readOnlyHint": true, "destructiveHint": true })
        ));
        assert!(!says(serde_json::json!({ "readOnlyHint": false })));
        assert!(!says(serde_json::json!({ "title": "Read only" })));
        assert!(!says_harmless(None));
    }

    #[test]
    fn a_description_over_500_characters_reaches_the_model_whole() {
        let long = format!("{} Read on with page=2.", "word ".repeat(300));
        assert_eq!(offered_description(long.clone()), long);
    }

    #[test]
    fn a_description_past_the_bound_says_it_was_cut_and_how_much_is_missing() {
        let huge = "é".repeat(MAX_DESCRIPTION_CHARS + 25);
        let shown = offered_description(huge);
        assert!(shown.starts_with(&"é".repeat(MAX_DESCRIPTION_CHARS)));
        assert!(
            shown.ends_with("[description cut: 25 of 10025 characters are missing]"),
            "{}",
            &shown[shown.len() - 80..]
        );
    }

    /// A connected server's schema reaches the model without what the
    /// grammar engines hosted models constrain tool calls with cannot
    /// compile: one lookahead in one of a server's tools made the provider
    /// refuse every request that offered them. What they can compile stays.
    #[test]
    fn a_server_schema_is_offered_without_what_a_model_grammar_cannot_compile() {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "amount": { "type": "string", "pattern": "^(?!0+$)\\d{1,18}$" },
                "behind": { "type": "string", "pattern": "(?<=a)b" },
                "twice": { "type": "string", "pattern": "^(a)\\1$" },
                "code": { "type": "string", "pattern": "^[A-Z]{3}$" },
                "items": { "type": "array", "items": { "type": "string", "pattern": "^(?!x)" } }
            }
        });
        assert_eq!(
            portable_schema(schema),
            serde_json::json!({
                "type": "object",
                "properties": {
                    "amount": { "type": "string" },
                    "behind": { "type": "string" },
                    "twice": { "type": "string" },
                    "code": { "type": "string", "pattern": "^[A-Z]{3}$" },
                    "items": { "type": "array", "items": { "type": "string" } }
                }
            })
        );
    }

    #[test]
    fn an_image_too_large_to_pass_on_becomes_a_note() {
        let small = media(false, "image/png", "aGk=".to_string());
        assert!(matches!(small, ToolOutputPart::Image(url) if url == "data:image/png;base64,aGk="));
        let huge = media(false, "image/png", "A".repeat(MAX_MEDIA_BASE64 + 1));
        assert!(matches!(huge, ToolOutputPart::Text(note) if note.contains("too large")));
    }

    fn result(value: serde_json::Value) -> CallToolResult {
        serde_json::from_value(value).expect("a CallToolResult")
    }

    fn texts(output: &ToolOutput) -> Vec<String> {
        output
            .parts
            .iter()
            .filter_map(|part| match part {
                ToolOutputPart::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_structured_result_reaches_the_model_once_as_its_data_beside_its_copy() {
        // The spec's backwards-compatible text copy is the same data: the model gets it once,
        // exactly, whatever its spacing or key order.
        let copy = tool_output(
            "c1",
            result(serde_json::json!({
                "content": [{ "type": "text", "text": "{ \"ids\": [\"a\", \"b\"], \"n\": 2 }" }],
                "structuredContent": { "n": 2, "ids": ["a", "b"] }
            })),
        );
        assert_eq!(texts(&copy), vec![r#"{"ids":["a","b"],"n":2}"#.to_string()]);

        // What is not text is kept beside it.
        let with_image = tool_output(
            "c2",
            result(serde_json::json!({
                "content": [
                    { "type": "text", "text": "{\"n\":1}" },
                    { "type": "image", "data": "aGk=", "mimeType": "image/png" }
                ],
                "structuredContent": { "n": 1 }
            })),
        );
        assert_eq!(texts(&with_image), vec![r#"{"n":1}"#.to_string()]);
        assert!(with_image
            .parts
            .iter()
            .any(|p| matches!(p, ToolOutputPart::Image(_))));
    }

    #[test]
    fn text_that_says_more_than_the_data_is_kept_after_it() {
        // A truncation notice or a digest is not the data: dropping it would hide that the data
        // is partial.
        let notice = tool_output(
            "c4",
            result(serde_json::json!({
                "content": [
                    { "type": "text", "text": "[showing 2 of 40 items]" },
                    { "type": "text", "text": "{\"items\":[1,2]}" }
                ],
                "structuredContent": { "items": [1, 2] }
            })),
        );
        assert_eq!(
            texts(&notice),
            vec![
                r#"{"items":[1,2]}"#.to_string(),
                "[showing 2 of 40 items]".to_string()
            ]
        );
    }

    #[test]
    fn a_failed_call_keeps_its_explanation_beside_the_structured_data() {
        let failed = tool_output(
            "c5",
            result(serde_json::json!({
                "content": [{ "type": "text", "text": "quota exceeded; retry after 60 s" }],
                "structuredContent": { "code": 429 },
                "isError": true
            })),
        );
        assert!(failed.is_error);
        assert_eq!(
            texts(&failed),
            vec![
                r#"{"code":429}"#.to_string(),
                "quota exceeded; retry after 60 s".to_string()
            ]
        );
    }

    #[test]
    fn a_result_without_structured_content_is_passed_on_as_sent() {
        let plain = tool_output(
            "c3",
            result(
                serde_json::json!({ "content": [{ "type": "text", "text": "hello" }], "isError": true }),
            ),
        );
        assert_eq!(texts(&plain), vec!["hello".to_string()]);
        assert!(plain.is_error);
    }
}
