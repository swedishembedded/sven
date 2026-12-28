// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that keep working inside a small
// model context window for its clients. If your team needs expertise in
// prompt caching for agent loops then you can procure our services by
// sending an email to info@swedishembedded.com.
//! `tool_choice: none` on the OpenAI-compatible wire: a request may offer its
//! tools without letting the model call one, which keeps the prompt identical
//! to the requests that do use them.

use crate::common::{json_body, sse_body};
use futures::StreamExt;
use serde_json::Value;
use sven_model::{CompletionRequest, Message, ToolChoice, ToolSchema};
use sven_model_drivers::from_config;
use sven_model_drivers::ModelConfig;
use sven_test_support::http::{Response, Server};

fn request(tool_choice: ToolChoice) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::user("hello")],
        tools: vec![ToolSchema {
            name: "shell".into(),
            description: "Runs a command.".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
            is_mcp: false,
            strict: false,
        }],
        stream: true,
        tool_choice,
        ..Default::default()
    }
}

async fn body_sent(tool_choice: ToolChoice) -> Value {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"hi"}}]}"#]);
    let server = Server::reply(Response::sse(sse));
    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config(&cfg).unwrap();
    assert!(provider.supports_tool_choice_none());
    let mut stream = provider.complete(request(tool_choice)).await.unwrap();
    while stream.next().await.is_some() {}
    json_body(&server.requests()[0])
}

#[tokio::test]
async fn tools_are_offered_with_tool_choice_none_when_asked() {
    let body = body_sent(ToolChoice::None).await;
    assert_eq!(body["tool_choice"], "none");
    assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn the_default_sends_no_tool_choice() {
    let body = body_sent(ToolChoice::Auto).await;
    assert!(body.get("tool_choice").is_none(), "{body}");
    assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
}
