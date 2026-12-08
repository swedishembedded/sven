// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tracing::debug;

use sven_vocab::AgentMode;

use sven_hsm::ToolCapability;

use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{OutputCategory, Tool, ToolCall, ToolOutput};

use super::store::ContextStore;

pub struct ContextReadTool {
    pub(crate) store: Arc<Mutex<ContextStore>>,
}

impl ContextReadTool {
    pub fn new(store: Arc<Mutex<ContextStore>>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ContextReadTool {
    fn name(&self) -> &str {
        "context_read"
    }

    fn summary(&self) -> &str {
        "Read a line range from a memory-mapped context."
    }

    fn description(&self) -> &str {
        "Read a specific line range from a memory-mapped context handle. Only the requested range \
         is returned - your context window stays efficient.\n\n\
         Use this after context_open to:\n\
         - Inspect sections identified by context_grep matches\n\
         - Read file headers, imports, or struct definitions\n\
         - Check specific functions or code blocks\n\n\
         For directory handles, pass 'file' to select a specific file by path substring. \
         Without 'file', the directory's files are treated as concatenated and lines are \
         numbered globally.\n\n\
         For ranges that exceed the tool output cap, narrow your range or use context_query \
         to analyze the section with a sub-agent."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "handle": {
                    "type": "string",
                    "description": "Context handle ID returned by context_open"
                },
                "start_line": {
                    "type": "integer",
                    "description": "First line to read (1-indexed, inclusive)"
                },
                "end_line": {
                    "type": "integer",
                    "description": "Last line to read (1-indexed, inclusive)"
                },
                "file": {
                    "type": "string",
                    "description": "For directory handles: path substring to select a specific file"
                }
            },
            "required": ["handle", "start_line", "end_line"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    fn output_category(&self) -> OutputCategory {
        OutputCategory::FileContent
    }

    fn modes(&self) -> &[AgentMode] {
        &[AgentMode::Research, AgentMode::Plan, AgentMode::Agent]
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let handle = match call.args.get("handle").and_then(|v| v.as_str()) {
            Some(h) => h.to_string(),
            None => return ToolOutput::err(&call.id, "missing required parameter 'handle'"),
        };
        let start_line = match call.args.get("start_line").and_then(|v| v.as_u64()) {
            Some(n) => n as usize,
            None => return ToolOutput::err(&call.id, "missing required parameter 'start_line'"),
        };
        let end_line = match call.args.get("end_line").and_then(|v| v.as_u64()) {
            Some(n) => n as usize,
            None => return ToolOutput::err(&call.id, "missing required parameter 'end_line'"),
        };
        let file_hint = call
            .args
            .get("file")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        debug!(handle = %handle, start_line, end_line, "context_read tool");

        if start_line == 0 {
            return ToolOutput::err(&call.id, "start_line must be >= 1 (1-indexed)");
        }
        if end_line < start_line {
            return ToolOutput::err(
                &call.id,
                format!(
                    "end_line ({}) must be >= start_line ({})",
                    end_line, start_line
                ),
            );
        }

        let store = self.store.lock().await;

        // Validate handle existence.
        if !store.contains(&handle) {
            return ToolOutput::err(
                &call.id,
                format!(
                    "unknown handle '{}'. Use context_open to create a handle first.",
                    handle
                ),
            );
        }

        match store.read_range(&handle, start_line, end_line, file_hint.as_deref()) {
            Ok(text) => {
                if text.is_empty() {
                    ToolOutput::ok(&call.id, "(empty range)")
                } else {
                    ToolOutput::ok(&call.id, text)
                }
            }
            Err(e) => ToolOutput::err(&call.id, format!("context_read failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn make_tool() -> (Arc<Mutex<ContextStore>>, ContextReadTool) {
        let store = Arc::new(Mutex::new(ContextStore::new()));
        let tool = ContextReadTool::new(store.clone());
        (store, tool)
    }

    fn call(args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "t1".into(),
            name: "context_read".into(),
            args,
        }
    }

    async fn open_tmp(store: &Arc<Mutex<ContextStore>>, content: &str) -> String {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(content.as_bytes()).unwrap();
        tmp.flush().unwrap();
        let meta = store.lock().await.open_file(tmp.path()).unwrap();
        // Keep tmp alive by leaking it - acceptable in tests.
        std::mem::forget(tmp);
        meta.handle_id
    }

    #[tokio::test]
    async fn reads_correct_range() {
        let (store, tool) = make_tool();
        let handle = open_tmp(&store, "alpha\nbeta\ngamma\ndelta\n").await;
        let out = tool
            .execute(&call(json!({
                "handle": handle,
                "start_line": 2,
                "end_line": 3
            })))
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("L2:beta"), "{}", out.content);
        assert!(out.content.contains("L3:gamma"), "{}", out.content);
        assert!(!out.content.contains("L1:"));
        assert!(!out.content.contains("L4:"));
    }

    #[tokio::test]
    async fn missing_handle_returns_error() {
        let (_store, tool) = make_tool();
        let out = tool
            .execute(&call(
                json!({"handle": "bad", "start_line": 1, "end_line": 5}),
            ))
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("unknown handle"));
    }

    #[tokio::test]
    async fn zero_start_line_returns_error() {
        let (store, tool) = make_tool();
        let handle = open_tmp(&store, "x\n").await;
        let out = tool
            .execute(&call(
                json!({"handle": handle, "start_line": 0, "end_line": 1}),
            ))
            .await;
        assert!(out.is_error);
    }

    #[tokio::test]
    async fn end_before_start_returns_error() {
        let (store, tool) = make_tool();
        let handle = open_tmp(&store, "x\n").await;
        let out = tool
            .execute(&call(
                json!({"handle": handle, "start_line": 5, "end_line": 2}),
            ))
            .await;
        assert!(out.is_error);
    }

    /// A handle on `bytes` and the path its output names them by.
    async fn open_bytes(store: &Arc<Mutex<ContextStore>>, bytes: &[u8]) -> (String, String) {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(bytes).unwrap();
        let path = tmp.path().display().to_string();
        let meta = store.lock().await.open_file(tmp.path()).unwrap();
        std::mem::forget(tmp);
        (meta.handle_id, path)
    }

    #[tokio::test]
    async fn the_output_is_pinned() {
        let (store, tool) = make_tool();
        assert_eq!(
            tool.parameters_schema().to_string(),
            r#"{"additionalProperties":false,"properties":{"end_line":{"description":"Last line to read (1-indexed, inclusive)","type":"integer"},"file":{"description":"For directory handles: path substring to select a specific file","type":"string"},"handle":{"description":"Context handle ID returned by context_open","type":"string"},"start_line":{"description":"First line to read (1-indexed, inclusive)","type":"integer"}},"required":["handle","start_line","end_line"],"type":"object"}"#
        );
        let (handle, _) =
            open_bytes(&store, b"alpha\r\nfn one()\n\xffbad\nmid\nfn two()\nlast").await;
        let mut got = Vec::new();
        for (start, end) in [(1, 3), (3, 6), (6, 9), (7, 8)] {
            let out = tool
                .execute(&call(
                    json!({"handle": handle, "start_line": start, "end_line": end}),
                ))
                .await;
            got.push(format!("{}|{}", out.is_error, out.content));
        }
        assert_eq!(
            got,
            vec![
                "false|L1:alpha\nL2:fn one()\nL3:�bad",
                "false|L3:�bad\nL4:mid\nL5:fn two()\nL6:last",
                "false|L6:last",
                "true|context_read failed: start_line 7 exceeds total lines 6",
            ]
        );
    }
}
