// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a result that cannot fit the model's window at all is never
//! shortened quietly and never ends the run.
//!
//! In its place the model reads a plain message: how large the result is, how
//! much there is room for, that none of it is shown, and that it should ask
//! for less. The journal (the trajectory's raw output) keeps the whole
//! result. A result that fits is shown whole, and with no window known nothing
//! is held back.
//!
//! Swedish Embedded AB implements agents that keep working inside a small
//! model context window for its clients. If your team needs expertise in
//! running agents on local models you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use sven_model::{CompletionRequest, MessageContent, ModelProvider, ResponseEvent, ResponseStream};
use sven_sdk::config::Config;
use sven_sdk::tool::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};
use sven_sdk::Engine;

/// Tokens the model's window holds.
const WINDOW: u32 = 20_000;

/// A tool that answers with as many bytes as it is asked for.
struct Bytes;

#[async_trait::async_trait]
impl Tool for Bytes {
    fn name(&self) -> &str {
        "bytes"
    }
    fn description(&self) -> &str {
        "Answers with n bytes."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {"n": {"type": "integer"}}})
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        ToolOutput::ok(&call.id, payload(call.args["n"].as_u64().unwrap_or(0)))
    }
}

/// `n` bytes of lines, ending in the one fact that matters.
fn payload(n: u64) -> String {
    let mut text = "a line of output\n".repeat(usize::try_from(n).unwrap() / 17);
    text.push_str(&"x".repeat(usize::try_from(n).unwrap() - text.len() - 3));
    text.push_str("end");
    text
}

/// Asks for `n` bytes once, then answers; its window is [`WINDOW`].
struct Asker {
    n: u64,
    window: Option<u32>,
    requests: Arc<Mutex<Vec<CompletionRequest>>>,
}

#[async_trait::async_trait]
impl ModelProvider for Asker {
    fn name(&self) -> &str {
        "asker"
    }
    fn model_name(&self) -> &str {
        "asker"
    }
    fn catalog_context_window(&self) -> Option<u32> {
        self.window
    }
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        let first = {
            let mut seen = self.requests.lock().unwrap();
            seen.push(req);
            seen.len() == 1
        };
        let events = if first {
            vec![
                ResponseEvent::ToolCall {
                    index: 0,
                    id: "c1".into(),
                    name: "bytes".into(),
                    arguments: format!(r#"{{"n":{}}}"#, self.n),
                },
                ResponseEvent::Done,
            ]
        } else {
            vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done]
        };
        Ok(Box::pin(futures::stream::iter(events.into_iter().map(Ok))))
    }
}

/// What the model was shown as the result of the one call, and the trajectory's
/// raw output of it.
async fn run(n: u64, window: Option<u32>) -> (String, Option<String>) {
    let requests: Arc<Mutex<Vec<CompletionRequest>>> = Arc::default();
    let engine = Engine::builder()
        .config(Config::default())
        .model_provider(Arc::new(Asker {
            n,
            window,
            requests: Arc::clone(&requests),
        }))
        .tool(Arc::new(Bytes))
        .build()
        .expect("an engine builds");
    let mut agent = engine.agent("agent");
    agent
        .send("go")
        .await
        .expect("the run ends with an outcome");
    let shown = {
        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), 2, "the run went on after the result");
        seen[1]
            .messages
            .iter()
            .find_map(|m| match &m.content {
                MessageContent::ToolResult { content, .. } => Some(content.to_string()),
                _ => None,
            })
            .expect("the model was given a result")
    };
    let raw = agent
        .trajectory()
        .steps
        .iter()
        .filter_map(|s| s.observation.as_ref())
        .flat_map(|o| &o.results)
        .find_map(|r| r.raw_output().map(str::to_string));
    (shown, raw)
}

#[tokio::test]
async fn a_result_larger_than_the_window_allows_is_replaced_by_a_message_saying_so() {
    let (shown, raw) = run(100_000, Some(WINDOW)).await;
    assert!(!shown.contains("a line of output"), "none of it is shown");
    assert!(
        shown.contains("context(action=\"recall\", id=\""),
        "the call that reads the kept output is named: {shown}"
    );
    for fact in [
        "100000 bytes",
        "25000 tokens",
        // Half of the window less the room a reply needs (256 tokens).
        "9872 tokens",
        "none of it is shown",
        "Ask for less",
        "grep",
    ] {
        assert!(shown.contains(fact), "the message says {fact:?}: {shown}");
    }
    assert_eq!(
        raw.as_deref(),
        Some(payload(100_000).as_str()),
        "the journal keeps the whole result"
    );
}

#[tokio::test]
async fn a_result_that_fits_is_shown_whole() {
    let (shown, raw) = run(36_000, Some(WINDOW)).await;
    assert_eq!(shown, payload(36_000));
    assert_eq!(raw, None, "shown whole, so there is no second copy");
}

#[tokio::test]
async fn with_no_window_known_a_result_is_never_held_back() {
    let (shown, _) = run(400_000, None).await;
    assert_eq!(shown, payload(400_000));
}
