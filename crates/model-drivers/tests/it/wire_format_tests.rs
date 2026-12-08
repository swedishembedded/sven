// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Wire-format tests: spin up a minimal HTTP/1.1 mock server, configure each
//! driver to point at it, issue a `CompletionRequest`, and assert both the
//! HTTP request the driver sent and the `ResponseEvent`s it emitted.
//!
//! These tests run without any API keys and without external network access.
//! They exercise the full driver pipeline: serialisation → HTTP → SSE parsing.

use crate::common::{json_body, json_sequence, sse_body};
use futures::StreamExt;
use sven_model::{CompletionRequest, ContentPart, Message, ResponseEvent, ToolSchema};
use sven_model_drivers::ModelConfig;
use sven_model_drivers::{from_config, from_config_probed};
use sven_test_support::http::{Response, Server};

// ── OpenAI-compat request body ────────────────────────────────────────────────

#[tokio::test]
async fn openai_compat_sends_correct_request_body() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"hi"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        max_tokens: Some(32),
        temperature: Some(0.5),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::system("be brief"), Message::user("hello")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/v1/chat/completions");
    assert_eq!(body["model"], "gpt-4o-mini");
    // OpenAI now uses "max_completion_tokens" instead of "max_tokens"
    assert_eq!(body["max_completion_tokens"], 32);
    assert!((body["temperature"].as_f64().unwrap() - 0.5).abs() < 0.01);
    assert_eq!(body["stream"], true);
    let msgs = body["messages"].as_array().expect("messages array");
    assert_eq!(msgs.len(), 2, "system + user");
    assert_eq!(msgs[0]["role"], "system");
    assert_eq!(msgs[1]["role"], "user");
}

#[tokio::test]
async fn openai_compat_sends_bearer_auth_header() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("sk-bearer-token".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let auth = req.header("authorization").expect("Authorization header");
    assert_eq!(auth, "Bearer sk-bearer-token");
}

#[tokio::test]
async fn openai_compat_formats_tools_correctly() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("key".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let tool = ToolSchema {
        name: "shell".into(),
        description: "run shell commands".into(),
        parameters: serde_json::json!({
            "type": "object",
            "properties": { "cmd": { "type": "string" } },
            "required": ["cmd"],
        }),
        ..Default::default()
    };
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("run ls")],
            tools: vec![tool],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["function"]["name"], "shell");
    assert_eq!(tools[0]["function"]["description"], "run shell commands");
    assert!(tools[0]["function"]["parameters"].is_object());
    // OpenAI uses "parameters" (not "input_schema")
    assert!(tools[0]["function"].get("input_schema").is_none());
}

// ── OpenAI-compat SSE event parsing ──────────────────────────────────────────

#[tokio::test]
async fn openai_compat_text_and_usage_events_collected() {
    let sse = sse_body(&[
        r#"{"choices":[{"delta":{"content":"hel"}}]}"#,
        r#"{"choices":[{"delta":{"content":"lo"}}]}"#,
        r#"{"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
    ]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("key".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("say hello")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let mut text = String::new();
    let mut usage_seen = false;
    let mut done_seen = false;
    while let Some(ev) = stream.next().await {
        match ev.unwrap() {
            ResponseEvent::TextDelta(t) if !t.is_empty() => text.push_str(&t),
            ResponseEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                ..
            } => usage_seen = true,
            ResponseEvent::Done => {
                done_seen = true;
                break;
            }
            _ => {}
        }
    }

    assert_eq!(text, "hello", "text deltas must concatenate to 'hello'");
    assert!(usage_seen, "Usage(10,5) event must be emitted");
    assert!(done_seen, "Done event must be emitted after [DONE]");
}

#[tokio::test]
async fn openai_compat_tool_call_events_collected() {
    let sse = sse_body(&[
        r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_1","function":{"name":"shell","arguments":""}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"id":"","function":{"name":"","arguments":"{\"cmd\":\"ls\"}"}}]}}]}"#,
    ]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("key".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("run ls")],
            tools: vec![ToolSchema {
                name: "shell".into(),
                description: "runs shell commands".into(),
                parameters: serde_json::json!({"type":"object"}),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let mut tool_events: Vec<ResponseEvent> = vec![];
    while let Some(ev) = stream.next().await {
        match ev.unwrap() {
            e @ ResponseEvent::ToolCall { .. } => tool_events.push(e),
            ResponseEvent::Done => break,
            _ => {}
        }
    }

    assert!(!tool_events.is_empty(), "expected ToolCall events");
    assert!(
        matches!(&tool_events[0], ResponseEvent::ToolCall { id, name, .. }
            if id == "call_1" && name == "shell"),
        "first event should be ToolCall with id=call_1 name=shell"
    );
}

// ── OpenAI-compat error response ──────────────────────────────────────────────

#[tokio::test]
async fn openai_compat_non_200_response_returns_error() {
    let server = Server::reply(Response::json(
        401,
        r#"{"error":{"message":"Unauthorized","type":"invalid_request_error"}}"#,
    ));

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("bad-key".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let result = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await;

    assert!(result.is_err(), "non-200 response must produce an error");
    let msg = result.err().unwrap().to_string();
    assert!(
        msg.contains("401"),
        "error message should include status 401, got: {msg}"
    );
}

// ── Azure OpenAI driver ───────────────────────────────────────────────────────

#[tokio::test]
async fn azure_sends_api_key_header_not_bearer() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"hello"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    // Azure: specify base_url (the path up to but not including
    // `/chat/completions`) - the driver appends `?api-version=...` itself.
    let cfg = ModelConfig {
        provider: "azure".into(),
        name: "gpt-4o".into(),
        api_key: Some("azure-secret-key".into()),
        base_url: Some(format!("{}/openai/deployments/gpt-4o", server.url())),
        azure_api_version: Some("2024-02-01".into()),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    // Azure uses `api-key` header, NOT `Authorization: Bearer ...`
    assert_eq!(
        req.header("api-key").expect("api-key header"),
        "azure-secret-key"
    );
    assert!(
        !req.header("authorization").is_some(),
        "Azure must not send an Authorization header"
    );
    // URL must include the api-version query parameter
    assert!(
        req.path.contains("api-version=2024-02-01"),
        "path should include api-version, got: {}",
        req.path
    );
}

// ── Anthropic driver ──────────────────────────────────────────────────────────

#[tokio::test]
async fn anthropic_sends_correct_request_format() {
    let sse = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
        "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let server = Server::reply(Response::sse(sse));

    // Disable caching so the system block is a plain string - this test
    // focuses on request routing and auth headers, not caching behaviour.
    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("sk-ant-test".into()),
        base_url: Some(server.url()),
        max_tokens: Some(64),
        cache_system_prompt: false,
        cache_tools: false,
        cache_conversation: false,
        cache_images: false,
        cache_tool_results: false,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::system("be brief"), Message::user("hello")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();

    let mut got_text = false;
    let mut got_done = false;
    while let Some(ev) = stream.next().await {
        match ev.unwrap() {
            ResponseEvent::TextDelta(t) if t == "hi" => got_text = true,
            ResponseEvent::Done => {
                got_done = true;
                break;
            }
            _ => {}
        }
    }
    assert!(got_text, "expected TextDelta('hi')");
    assert!(got_done, "expected Done");

    let req = server.requests().remove(0);
    let body = json_body(&req);
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/v1/messages");

    // Auth header: x-api-key, not Bearer
    assert_eq!(
        req.header("x-api-key").expect("x-api-key header"),
        "sk-ant-test"
    );
    assert!(
        !req.header("authorization").is_some(),
        "Anthropic must not send Authorization header"
    );

    // Version header
    assert_eq!(
        req.header("anthropic-version").expect("anthropic-version"),
        "2023-06-01"
    );

    // System prompt extracted to top-level field (plain string when caching off)
    assert_eq!(body["system"], "be brief");

    // Messages must not include the system message
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["role"], "user");
}

#[tokio::test]
async fn anthropic_tools_use_input_schema_not_parameters() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![ToolSchema {
                name: "shell".into(),
                description: "run commands".into(),
                parameters: serde_json::json!({"type":"object","properties":{"cmd":{"type":"string"}}}),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "shell");
    // Anthropic requires "input_schema", not "parameters"
    assert!(
        tools[0]["input_schema"].is_object(),
        "must use 'input_schema'"
    );
    assert!(
        tools[0].get("parameters").is_none(),
        "must not use 'parameters'"
    );
}

/// Full MCP-style schema (properties with descriptions, required) is passed
/// through to the model API. MCP servers provide inputSchema with JSON Schema;
/// sven must forward the complete schema so the model can use tools correctly.
#[tokio::test]
async fn anthropic_mcp_tool_schema_preserves_full_input_schema() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        ..ModelConfig::default()
    };

    // MCP inputSchema format: full JSON Schema with property descriptions
    let full_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Absolute or relative path to the file to read"
            },
            "offset": {
                "type": "integer",
                "description": "Byte offset to start reading from (optional)"
            }
        },
        "required": ["path"]
    });

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![ToolSchema {
                name: "github-read_file".into(),
                description: "Read contents of a file from a GitHub repository".into(),
                parameters: full_schema.clone(),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 1);
    let schema = &tools[0]["input_schema"];
    assert!(schema.is_object(), "input_schema must be present");
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["required"], serde_json::json!(["path"]));
    // Property descriptions must be preserved for model usability
    assert_eq!(
        schema["properties"]["path"]["description"],
        "Absolute or relative path to the file to read"
    );
    assert_eq!(
        schema["properties"]["offset"]["description"],
        "Byte offset to start reading from (optional)"
    );
}

#[tokio::test]
async fn anthropic_cache_tools_adds_cache_control_to_last_tool() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_tools: true,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![
                ToolSchema {
                    name: "read_file".into(),
                    description: "read a file".into(),
                    parameters: serde_json::json!({"type":"object"}),
                    ..Default::default()
                },
                ToolSchema {
                    name: "shell".into(),
                    description: "run commands".into(),
                    parameters: serde_json::json!({"type":"object"}),
                    ..Default::default()
                },
            ],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 2);
    // Only the LAST tool gets cache_control.
    assert!(
        tools[0].get("cache_control").is_none(),
        "first tool must NOT have cache_control"
    );
    assert_eq!(
        tools[1]["cache_control"]["type"], "ephemeral",
        "last tool must have cache_control ephemeral"
    );
    // 5m TTL: no ttl field
    assert!(
        tools[1]["cache_control"].get("ttl").is_none(),
        "5m TTL should have no ttl field"
    );
    // beta header must be present
    let beta = req.header("anthropic-beta").expect("anthropic-beta header");
    assert!(
        beta.contains("prompt-caching-2024-07-31"),
        "beta header must include prompt-caching"
    );
}

#[tokio::test]
async fn anthropic_cache_tools_with_extended_ttl_adds_1h_cache_control() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_tools: true,
        extended_cache_time: true,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![ToolSchema {
                name: "shell".into(),
                description: "run commands".into(),
                parameters: serde_json::json!({"type":"object"}),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools array");
    assert_eq!(tools[0]["cache_control"]["ttl"], "1h", "1h TTL must be set");
    // Beta header must include both caching and extended-ttl entries
    let beta = req.header("anthropic-beta").expect("anthropic-beta header");
    assert!(beta.contains("prompt-caching-2024-07-31"));
    assert!(beta.contains("extended-cache-ttl-2025-04-11"));
}

#[tokio::test]
async fn anthropic_cache_conversation_adds_top_level_cache_control() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_conversation: true,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::user("first message"),
                Message::assistant("first response"),
                Message::user("follow-up question"),
            ],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    // Automatic caching: top-level cache_control must be present
    assert_eq!(
        body["cache_control"]["type"], "ephemeral",
        "top-level cache_control must be set for conversation caching"
    );
    let beta = req.header("anthropic-beta").expect("anthropic-beta header");
    assert!(beta.contains("prompt-caching-2024-07-31"));
}

#[tokio::test]
async fn anthropic_no_caching_sends_no_beta_header() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        // Explicitly disable every caching flag - defaults are now all true.
        cache_system_prompt: false,
        cache_tools: false,
        cache_conversation: false,
        cache_images: false,
        cache_tool_results: false,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    assert!(
        !req.header("anthropic-beta").is_some(),
        "no beta header should be sent when caching is disabled"
    );
}

#[tokio::test]
async fn anthropic_cache_system_prompt_sends_array_with_cache_control() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_system_prompt: true,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::system("be helpful"), Message::user("hi")],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    // System must be an array of blocks, not a plain string
    let system = body["system"]
        .as_array()
        .expect("system must be an array when caching");
    assert_eq!(system.len(), 1, "one system block");
    assert_eq!(system[0]["type"], "text");
    assert_eq!(system[0]["text"], "be helpful");
    assert_eq!(system[0]["cache_control"]["type"], "ephemeral");
}

// ── Per-block history caching ─────────────────────────────────────────────────

#[tokio::test]
async fn anthropic_cache_images_marks_image_block_with_cache_control() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_images: true,
        ..ModelConfig::default()
    };

    let data_url = "data:image/png;base64,iVBORw0KGgo=";
    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user_with_parts(vec![
                ContentPart::image(data_url),
                ContentPart::Text {
                    text: "what is in this image?".into(),
                },
            ])],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();
    let content = msgs[0]["content"].as_array().unwrap();

    // Image block must have cache_control; text block must not.
    let img = &content[0];
    assert_eq!(img["type"], "image");
    assert_eq!(
        img["cache_control"]["type"], "ephemeral",
        "image block must be marked with cache_control"
    );
    assert!(
        img["cache_control"].get("ttl").is_none(),
        "default TTL: no ttl field"
    );

    let txt = &content[1];
    assert!(
        txt.get("cache_control").is_none(),
        "text block must NOT get cache_control"
    );

    // Beta header required for caching
    let beta = req.header("anthropic-beta").expect("anthropic-beta header");
    assert!(beta.contains("prompt-caching-2024-07-31"));
}

#[tokio::test]
async fn anthropic_cache_images_with_extended_ttl() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_images: true,
        extended_cache_time: true,
        ..ModelConfig::default()
    };

    let data_url = "data:image/jpeg;base64,/9j/4AAQ=";
    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user_with_parts(vec![ContentPart::image(data_url)])],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();
    let img = &msgs[0]["content"][0];
    assert_eq!(img["cache_control"]["type"], "ephemeral");
    assert_eq!(img["cache_control"]["ttl"], "1h", "extended TTL must be 1h");

    let beta = req.header("anthropic-beta").expect("anthropic-beta header");
    assert!(beta.contains("extended-cache-ttl-2025-04-11"));
}

#[tokio::test]
async fn anthropic_cache_tool_results_marks_large_result() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_tool_results: true,
        ..ModelConfig::default()
    };

    // Build a tool result that exceeds the 4096-char threshold.
    let large_content = "x".repeat(5000);

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::user("run ls"),
                Message::tool_call("call_abc", "shell", r#"{"command":"ls"}"#),
                Message::tool_result("call_abc", &large_content),
            ],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();

    // Third message is the tool result.
    let block = &msgs[2]["content"][0];
    assert_eq!(block["type"], "tool_result");
    assert_eq!(
        block["cache_control"]["type"], "ephemeral",
        "large tool result must be marked with cache_control"
    );
}

#[tokio::test]
async fn anthropic_cache_tool_results_skips_small_result() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_tool_results: true,
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::user("run ls"),
                Message::tool_call("call_abc", "shell", r#"{"command":"ls"}"#),
                Message::tool_result("call_abc", "file.txt"), // tiny result
            ],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();
    let block = &msgs[2]["content"][0];
    assert!(
        block.get("cache_control").is_none(),
        "small tool result must NOT be cached"
    );
}

#[tokio::test]
async fn anthropic_cache_respects_4_breakpoint_budget() {
    // With system (1) + tools (1) + conversation (1) = 3 slots used,
    // only 1 remaining slot is available.  With two images in the conversation,
    // only the FIRST (oldest) image should be marked.
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        cache_system_prompt: true,
        cache_tools: true,
        cache_conversation: true,
        cache_images: true,
        ..ModelConfig::default()
    };

    let data_url = "data:image/png;base64,iVBORw0KGgo=";
    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::system("be helpful"),
                Message::user_with_parts(vec![ContentPart::image(data_url)]),
                Message::assistant("first"),
                Message::user_with_parts(vec![ContentPart::image(data_url)]),
            ],
            tools: vec![ToolSchema {
                name: "shell".into(),
                description: "run".into(),
                parameters: serde_json::json!({"type":"object"}),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();

    // msgs[0] is the first user message (system was extracted); its image gets slot 4.
    let first_img = &msgs[0]["content"][0];
    assert_eq!(first_img["type"], "image");
    assert_eq!(
        first_img["cache_control"]["type"], "ephemeral",
        "oldest image must be cached (uses the 4th slot)"
    );

    // msgs[2] is the second user message; its image should NOT be cached (budget exhausted).
    let second_img = &msgs[2]["content"][0];
    assert_eq!(second_img["type"], "image");
    assert!(
        second_img.get("cache_control").is_none(),
        "second image must NOT be cached when budget is exhausted"
    );
}

#[tokio::test]
async fn anthropic_cache_images_disabled_leaves_no_cache_control() {
    // Verify that a single flag can be turned off without affecting the image
    // block - even though other caching remains active (the default).
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        // Explicitly opt out of image caching while keeping the rest active.
        cache_images: false,
        ..ModelConfig::default()
    };

    let data_url = "data:image/png;base64,iVBORw0KGgo=";
    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user_with_parts(vec![ContentPart::image(data_url)])],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();
    let img = &msgs[0]["content"][0];
    assert!(
        img.get("cache_control").is_none(),
        "image block must NOT have cache_control when cache_images is false"
    );
    // Other caching (system, conversation) is still active so the beta header
    // IS present - only the image block itself must be unmarked.
    assert!(
        req.header("anthropic-beta").is_some(),
        "beta header must still be sent for other active caching layers"
    );
}

#[tokio::test]
async fn anthropic_tool_result_message_mapped_to_user_role() {
    let sse = "data: {\"type\":\"message_stop\"}\n\n";
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "anthropic".into(),
        name: "claude-3-haiku-20240307".into(),
        api_key: Some("key".into()),
        base_url: Some(server.url()),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::user("run ls"),
                Message::tool_call("call_123", "shell", r#"{"command":"ls"}"#),
                // Simulated tool result turn
                Message::tool_result("call_123", "file.txt\nother.txt"),
            ],
            tools: vec![],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();
    // Every turn is in the messages array (system prompt is absent)
    assert_eq!(msgs.len(), 3);
    // Tool result must be sent as role=user with a tool_result content block
    assert_eq!(msgs[2]["role"], "user");
    let content = &msgs[2]["content"][0];
    assert_eq!(content["type"], "tool_result");
    assert_eq!(content["tool_use_id"], "call_123");
}

// ── OpenRouter prompt_cache_key ───────────────────────────────────────────────

/// OpenRouter requests must include `prompt_cache_key` in the body when the
/// `CompletionRequest.cache_key` is set, so all turns in a session share the
/// same cached prefix at the gateway level.
#[tokio::test]
async fn openrouter_sends_prompt_cache_key_when_set() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openrouter".into(),
        name: "anthropic/claude-3-haiku".into(),
        api_key: Some("sk-or-test".into()),
        base_url: Some(format!("{}/api/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hello")],
            stream: true,
            cache_key: Some("test-session-uuid-1234".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    assert_eq!(
        body["prompt_cache_key"], "test-session-uuid-1234",
        "OpenRouter requests must carry the session cache key"
    );
}

/// Non-OpenRouter providers (e.g. groq) must NOT have `prompt_cache_key`
/// injected even when `cache_key` is set.
#[tokio::test]
async fn non_openrouter_provider_does_not_send_prompt_cache_key() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "groq".into(),
        name: "llama-3.3-70b-versatile".into(),
        api_key: Some("gsk_test".into()),
        base_url: Some(format!("{}/openai/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hello")],
            stream: true,
            cache_key: Some("test-session-uuid-1234".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    assert!(
        body.get("prompt_cache_key").is_none() || body["prompt_cache_key"].is_null(),
        "Non-OpenRouter providers must not receive prompt_cache_key in the body"
    );
}

// ── OpenRouter Google Gemini prompt caching ───────────────────────────────────

/// `google/*` models via OpenRouter must have the system message rewritten as a
/// content-block array with `cache_control` on the stable prefix, mirroring the
/// Anthropic treatment.  OpenRouter routes only the *last* breakpoint to Gemini,
/// so placing the marker here (and on the last user message) caches the whole
/// context in one shot.
#[tokio::test]
async fn openrouter_gemini_system_prompt_rewritten_with_cache_control() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openrouter".into(),
        name: "google/gemini-2.5-pro".into(),
        api_key: Some("sk-or-test".into()),
        base_url: Some(format!("{}/api/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::system("you are a helpful assistant"),
                Message::user("what is the capital of France?"),
            ],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();

    let sys = &msgs[0];
    assert_eq!(sys["role"], "system");
    let content = sys["content"]
        .as_array()
        .expect("system content must be an array of blocks");
    assert_eq!(content[0]["type"], "text");
    assert_eq!(
        content[0]["cache_control"]["type"], "ephemeral",
        "stable system prompt block must carry cache_control"
    );
    assert!(
        content[0]["cache_control"].get("ttl").is_none(),
        "default TTL must be 5 min (no ttl key)"
    );
}

/// `google/*` models via OpenRouter must have the last user message rewritten as
/// a content-block array with `cache_control` so that the full conversation
/// history up to that point is cached by Gemini's implicit-caching layer.
#[tokio::test]
async fn openrouter_gemini_last_user_message_gets_cache_control() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openrouter".into(),
        name: "google/gemini-2.5-flash".into(),
        api_key: Some("sk-or-test".into()),
        base_url: Some(format!("{}/api/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![
                Message::system("you are a helpful assistant"),
                Message::user("first question"),
            ],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let msgs = body["messages"].as_array().unwrap();

    // Walk backwards to find the last user message
    let user_msg = msgs
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .expect("must have a user message");
    let content = user_msg["content"]
        .as_array()
        .expect("last user message content must be a content-block array");
    assert_eq!(content[0]["type"], "text");
    assert_eq!(
        content[0]["cache_control"]["type"], "ephemeral",
        "last user message must carry cache_control"
    );
}

/// `google/*` models via OpenRouter must NOT receive the `anthropic-beta` header.
#[tokio::test]
async fn openrouter_gemini_does_not_send_anthropic_beta_header() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openrouter".into(),
        name: "google/gemini-2.5-pro".into(),
        api_key: Some("sk-or-test".into()),
        base_url: Some(format!("{}/api/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hello")],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    assert!(
        !req.header("anthropic-beta").is_some(),
        "Gemini routing must NOT send the anthropic-beta header, got: {:?}",
        req.header("anthropic-beta")
    );
}

/// `google/*` models via OpenRouter must mark the last tool with `cache_control`
/// so that the tools array is included in the cached prefix.
#[tokio::test]
async fn openrouter_gemini_last_tool_gets_cache_control() {
    let sse = sse_body(&[r#"{"choices":[{"delta":{"content":"ok"}}]}"#]);
    let server = Server::reply(Response::sse(sse));

    let cfg = ModelConfig {
        provider: "openrouter".into(),
        name: "google/gemini-2.5-pro".into(),
        api_key: Some("sk-or-test".into()),
        base_url: Some(format!("{}/api/v1", server.url())),
        ..ModelConfig::default()
    };

    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hello")],
            tools: vec![
                ToolSchema {
                    name: "tool_a".into(),
                    description: "first tool".into(),
                    parameters: serde_json::json!({"type":"object","properties":{}}),
                    ..Default::default()
                },
                ToolSchema {
                    name: "tool_b".into(),
                    description: "last tool".into(),
                    parameters: serde_json::json!({"type":"object","properties":{}}),
                    ..Default::default()
                },
            ],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}

    let req = server.requests().remove(0);
    let body = json_body(&req);
    let tools = body["tools"].as_array().expect("tools must be present");
    assert_eq!(tools.len(), 2);
    assert!(
        tools[0]["function"].get("cache_control").is_none(),
        "first tool must NOT have cache_control"
    );
    assert_eq!(
        tools[1]["function"]["cache_control"]["type"], "ephemeral",
        "last tool must have cache_control"
    );
}

// ── probe_context_window ────────────────────────────────────────────────────
//
// Reproduces the shape of a real multi-model server (brain): `/props`
// (llama.cpp's single-model convention) doesn't exist, but `GET /v1/models`
// lists several models and the matching one carries a real `context_length`.

#[tokio::test]
async fn probe_context_window_falls_back_to_models_list_when_props_absent() {
    // brain's actual shape: no /props (404), then /v1/models lists several
    // models, only one of which matches the configured model id.
    let models_body = serde_json::json!({
        "object": "list",
        "data": [
            {"id": "brain/fastvlm", "object": "model", "owned_by": "brain"},
            {"id": "Qwen/Qwen3-0.6B", "object": "model", "owned_by": "brain", "context_length": 2048},
        ],
    })
    .to_string();
    let server = json_sequence(vec![(404, "{}".to_string()), (200, models_body)]);

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "Qwen/Qwen3-0.6B".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config(&cfg).unwrap();
    let ctx = provider.probe_context_window().await;
    assert_eq!(
        ctx,
        Some(2048),
        "must fall back to the /v1/models context_length when /props 404s"
    );
}

#[tokio::test]
async fn probe_context_window_none_when_neither_path_answers() {
    // Both /props and /v1/models fail (simulating a hosted provider like real
    // OpenAI, which has neither n_ctx nor a per-model context_length) -
    // config value must stand, i.e. this returns None with no error.
    let server = json_sequence(vec![
        (404, "{}".to_string()),
        (
            200,
            serde_json::json!({"object": "list", "data": []}).to_string(),
        ),
    ]);

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config(&cfg).unwrap();
    let ctx = provider.probe_context_window().await;
    assert_eq!(
        ctx, None,
        "no matching entry anywhere must yield None, not an error"
    );
}

// ── from_config_probed ──────────────────────────────────────────────────────
//
// Reproduces the exact scenario that motivated it: a hand-written
// `max_tokens: 40960` (the checkpoint's architectural max) sent to a server
// whose real capacity is only 2048 (brain's actual behaviour when
// BRAIN_QWEN_CTX defaults to 2048). The clamp must narrow to the smaller,
// real number - never widen a config value the probe can't corroborate.

#[tokio::test]
async fn from_config_probed_clamps_to_the_smaller_of_config_and_probed() {
    let models_body = serde_json::json!({
        "object": "list",
        "data": [{"id": "Qwen/Qwen3-0.6B", "object": "model", "owned_by": "brain", "context_length": 2048}],
    })
    .to_string();
    let server = json_sequence(vec![(404, "{}".to_string()), (200, models_body)]);

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "Qwen/Qwen3-0.6B".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        max_tokens: Some(40960), // the checkpoint's architectural max, NOT what the server can serve
        ..ModelConfig::default()
    };
    let provider = from_config_probed(&cfg).await.unwrap();
    assert_eq!(
        provider.catalog_context_window(),
        Some(2048),
        "must clamp down to the server's real capacity, not trust the config's larger number"
    );
}

#[tokio::test]
async fn from_config_probed_uses_probed_value_when_config_has_none() {
    let models_body = serde_json::json!({
        "object": "list",
        "data": [{"id": "Qwen/Qwen3-0.6B", "object": "model", "owned_by": "brain", "context_length": 2048}],
    })
    .to_string();
    let server = json_sequence(vec![(404, "{}".to_string()), (200, models_body)]);

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "Qwen/Qwen3-0.6B".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        max_tokens: None,
        ..ModelConfig::default()
    };
    let provider = from_config_probed(&cfg).await.unwrap();
    assert_eq!(provider.catalog_context_window(), Some(2048));
}

#[tokio::test]
async fn from_config_probed_falls_back_to_config_when_probe_fails() {
    // Both discovery paths fail (hosted-provider shape) - behaviour must be
    // identical to plain from_config, i.e. the config value stands untouched.
    let server = json_sequence(vec![
        (404, "{}".to_string()),
        (
            200,
            serde_json::json!({"object": "list", "data": []}).to_string(),
        ),
    ]);

    let cfg = ModelConfig {
        provider: "openai".into(),
        name: "gpt-4o-mini".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        max_tokens: Some(128_000),
        ..ModelConfig::default()
    };
    let probed_provider = from_config_probed(&cfg).await.unwrap();
    let plain_provider = from_config(&cfg).unwrap();
    assert_eq!(probed_provider.catalog_context_window(), Some(128_000));
    assert_eq!(
        probed_provider.catalog_context_window(),
        plain_provider.catalog_context_window()
    );
}

// ── from_config_probed: empty brain model name resolution ──────────────────
//
// Reproduces `sven-config`'s loader.rs auto-detect sentinel: provider =
// "brain", name = "" (loader.rs cannot ask brain what it's serving - it's
// sync/network-free by design). from_config_probed is where the async
// resolution actually happens.

#[tokio::test]
async fn from_config_probed_resolves_empty_brain_name_from_single_chat_model() {
    let models_body = serde_json::json!({
        "object": "list",
        "data": [
            {"id": "brain/imageops", "object": "model", "owned_by": "brain"},
            {"id": "Qwen/Qwen3-0.6B", "object": "model", "owned_by": "brain", "context_length": 2048},
        ],
    })
    .to_string();
    // 3 requests in order: (1) name-resolution GET /v1/models, (2) the
    // resolved provider's /props probe (404 - brain has none), (3) the
    // /v1/models fallback for probe_context_window.
    let server = json_sequence(vec![
        (200, models_body.clone()),
        (404, "{}".to_string()),
        (200, models_body),
    ]);

    let cfg = ModelConfig {
        provider: "brain".into(),
        name: String::new(), // the loader's auto-detect sentinel
        api_key: Some("sk-brain-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config_probed(&cfg).await.unwrap();
    assert_eq!(
        provider.model_name(),
        "Qwen/Qwen3-0.6B",
        "the sole chat-capable entry must be resolved"
    );
    assert_eq!(provider.catalog_context_window(), Some(2048));
}

#[tokio::test]
async fn from_config_probed_picks_the_first_chat_model_when_brain_serves_several() {
    // Two chat-capable entries (both carry context_length): the first listed
    // is used, deterministically, rather than failing with model_not_found.
    let models_body = serde_json::json!({
        "object": "list",
        "data": [
            {"id": "Qwen/Qwen3-0.6B", "object": "model", "owned_by": "brain", "context_length": 2048},
            {"id": "Qwen/Qwen3-4B", "object": "model", "owned_by": "brain", "context_length": 4096},
        ],
    })
    .to_string();
    let server = json_sequence(vec![
        (200, models_body.clone()),
        (404, "{}".to_string()), // /props for the resolved provider
        (200, models_body),
    ]);

    let cfg = ModelConfig {
        provider: "brain".into(),
        name: String::new(),
        api_key: Some("sk-brain-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config_probed(&cfg).await.unwrap();
    assert_eq!(provider.model_name(), "Qwen/Qwen3-0.6B");
    assert_eq!(provider.catalog_context_window(), Some(2048));
}

#[tokio::test]
async fn from_config_probed_does_not_touch_a_non_empty_brain_model_name() {
    // A user-specified name (explicit `model:` block, or `--model brain/X`)
    // must never be overridden by auto-resolution, ambiguous or not.
    let server = json_sequence(vec![(404, "{}".to_string()), (404, "{}".to_string())]);

    let cfg = ModelConfig {
        provider: "brain".into(),
        name: "Qwen/Qwen3-0.6B".into(),
        api_key: Some("sk-brain-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let provider = from_config_probed(&cfg).await.unwrap();
    assert_eq!(provider.model_name(), "Qwen/Qwen3-0.6B");
}
