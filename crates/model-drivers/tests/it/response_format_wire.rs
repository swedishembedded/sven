// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for schema-constrained agent steps
// against local model servers for its clients. If your team needs expertise in
// structured output from local models then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What the OpenAI-compatible driver sends for a structured-output request:
//! `response_format` goes to servers that accept it, and is left out for the
//! `brain` server, which refuses the field (callers post-parse and retry, so
//! the constraint is an optimisation, not the contract).

use crate::common::{chat_reply, json_body};
use futures::StreamExt;
use serde_json::{json, Value};
use sven_model::{CompletionRequest, Message, ResponseFormat};
use sven_model_drivers::{from_config, ModelConfig};
use sven_test_support::http::{Response, Server};

async fn body_sent_by(provider: &str) -> Value {
    let server = Server::reply(Response::sse(chat_reply("{}")));
    let config = ModelConfig {
        provider: provider.into(),
        name: "some-model".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let model = from_config(&config).unwrap();
    let mut stream = model
        .complete(CompletionRequest {
            messages: vec![Message::user("classify")],
            stream: true,
            response_format: Some(ResponseFormat::JsonSchema {
                name: "route".into(),
                // In the strict subset, so a server that enforces a schema
                // receives it (FIL-5 sends any other as a JSON object).
                schema: json!({"type": "object", "properties": {}, "additionalProperties": false}),
                strict: false,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    while stream.next().await.is_some() {}
    json_body(&server.requests()[0])
}

#[tokio::test]
async fn a_server_that_accepts_it_receives_the_json_schema() {
    let body = body_sent_by("openai").await;
    assert_eq!(body["response_format"]["type"], "json_schema", "{body}");
}

#[tokio::test]
async fn the_brain_server_is_not_sent_a_field_it_refuses() {
    let body = body_sent_by("brain").await;
    assert!(body.get("response_format").is_none(), "{body}");
}

/// A body that carries `response_format` is refused with the 400 a server
/// without constrained decoding answers; any other body gets a short
/// streamed reply.
fn serve_refusing_response_format() -> Server {
    Server::start(|request| {
        if json_body(request).get("response_format").is_some() {
            Response::json(
                400,
                r#"{"error":{"code":"invalid_request","message":"'response_format' is not supported","param":null,"type":"invalid_request_error"}}"#,
            )
        } else {
            Response::sse(chat_reply("{}"))
        }
    })
}

#[tokio::test]
async fn a_server_that_refuses_response_format_is_asked_again_without_it() {
    // A server addressed through the generic OpenAI wire format may have no
    // constrained decoding and refuse the field. The structured request then
    // goes through without it - the caller post-parses either way - and later
    // requests to that provider leave it out from the start.
    let server = serve_refusing_response_format();
    let config = ModelConfig {
        provider: "openai".into(),
        name: "some-model".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let model = from_config(&config).unwrap();
    for _ in 0..2 {
        let mut stream = model
            .complete(CompletionRequest {
                messages: vec![Message::user("classify")],
                stream: true,
                response_format: Some(ResponseFormat::JsonSchema {
                    name: "route".into(),
                    schema: json!({"type": "object"}),
                    strict: false,
                }),
                ..Default::default()
            })
            .await
            .expect("a refused response_format is retried without it");
        while stream.next().await.is_some() {}
    }
    let [first, retried, later] = server
        .requests()
        .iter()
        .map(json_body)
        .collect::<Vec<_>>()
        .try_into()
        .expect("three requests: the refused one, its retry and the later call");
    assert!(first.get("response_format").is_some());
    assert!(retried.get("response_format").is_none());
    assert!(
        later.get("response_format").is_none(),
        "the refusal is remembered"
    );
}
