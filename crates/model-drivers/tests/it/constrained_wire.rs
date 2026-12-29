// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent steps whose answers are checked by the
// machine and constrained by the model server where it can, for its clients.
// If your team needs expertise in schema-constrained model output then you
// can procure our services by sending an email to info@swedishembedded.com.
//! What goes on the wire for the two facts of a model about constrained
//! answers (SL-SPEC-014 CON-2 to CON-3): `strict` on a tool, and the level of
//! a response format. The facts come from the person's configuration, the
//! server's model list and the driver's own documents; where none says, a
//! tool is sent plain and a schema without `strict`.

use crate::common::{chat_reply, json_body};
use futures::StreamExt;
use serde_json::{json, Value};
use sven_model::{CompletionRequest, Message, ResponseFormat, ToolSchema};
use sven_model_drivers::{from_config, ModelConfig};
use sven_test_support::http::{Response, Server};

fn strict_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {"action": {"type": "string"}, "name": {"type": ["string", "null"]}},
        "required": ["action", "name"],
        "additionalProperties": false
    })
}

fn request(parameters: Value) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::user("go")],
        tools: vec![ToolSchema {
            name: "loop".into(),
            description: "The loop tool.".into(),
            parameters,
            strict: true,
            ..ToolSchema::default()
        }],
        response_format: Some(ResponseFormat::JsonSchema {
            name: "verdict".into(),
            schema: strict_parameters(),
            strict: false,
        }),
        stream: true,
        ..Default::default()
    }
}

fn config(server: &Server, provider: &str) -> ModelConfig {
    ModelConfig {
        provider: provider.into(),
        name: "some-model".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    }
}

async fn sent(cfg: impl FnOnce(&mut ModelConfig), provider: &str, req: CompletionRequest) -> Value {
    let server = Server::reply(Response::sse(chat_reply("{}")));
    let mut config = config(&server, provider);
    cfg(&mut config);
    let model = from_config(&config).unwrap();
    let mut stream = model.complete(req).await.unwrap();
    while stream.next().await.is_some() {}
    json_body(&server.requests()[0])
}

fn tool_strict(body: &Value) -> Option<&Value> {
    body["tools"][0]["function"].get("strict")
}

/// A driver whose provider documents strict tool schemas states it.
#[tokio::test]
async fn a_model_with_strict_tools_gets_the_tool_with_strict_true() {
    let body = sent(|_| {}, "openai", request(strict_parameters())).await;
    assert_eq!(tool_strict(&body), Some(&json!(true)), "{body}");
}

#[tokio::test]
async fn a_model_nothing_says_anything_of_gets_the_tool_without_strict() {
    let body = sent(|_| {}, "vllm", request(strict_parameters())).await;
    assert_eq!(
        tool_strict(&body),
        None,
        "not reported is treated as no: {body}"
    );
}

#[tokio::test]
async fn a_person_can_say_yes_for_a_model_and_no_for_another() {
    let body = sent(
        |c| c.strict_tools = Some(true),
        "vllm",
        request(strict_parameters()),
    )
    .await;
    assert_eq!(tool_strict(&body), Some(&json!(true)), "{body}");
    let body = sent(
        |c| c.strict_tools = Some(false),
        "openai",
        request(strict_parameters()),
    )
    .await;
    assert_eq!(tool_strict(&body), None, "{body}");
}

#[tokio::test]
async fn a_schema_outside_the_strict_subset_is_sent_plain_even_where_the_fact_is_yes() {
    let loose = json!({"type": "object", "properties": {"a": {"type": "string"}}});
    let body = sent(|_| {}, "openai", request(loose)).await;
    assert_eq!(tool_strict(&body), None, "{body}");
}

/// Spec CON-3, one row each.
#[tokio::test]
async fn the_response_format_is_sent_at_the_level_the_fact_gives() {
    let schema = |body: &Value| body["response_format"]["json_schema"]["strict"].clone();
    let body = sent(|_| {}, "openai", request(strict_parameters())).await;
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        schema(&body),
        json!(true),
        "a server that enforces a schema: strict"
    );

    let body = sent(|_| {}, "vllm", request(strict_parameters())).await;
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(schema(&body), json!(false), "not reported: as before");

    let body = sent(
        |c| c.structured_output = Some("json".into()),
        "vllm",
        request(strict_parameters()),
    )
    .await;
    assert_eq!(body["response_format"], json!({"type": "json_object"}));

    let body = sent(
        |c| c.structured_output = Some("none".into()),
        "openai",
        request(strict_parameters()),
    )
    .await;
    assert!(body.get("response_format").is_none(), "{body}");

    let body = sent(|_| {}, "brain", request(strict_parameters())).await;
    assert!(
        body.get("response_format").is_none(),
        "the brain driver gets none: {body}"
    );
}

/// A 400 that names `strict` is asked again without it, one time, and
/// remembered for the later requests.
#[tokio::test]
async fn a_400_that_names_strict_is_asked_again_without_it_and_remembered() {
    let server = Server::start(|request| {
        let tools = json_body(request)["tools"].clone();
        if tools[0]["function"].get("strict").is_some() {
            Response::json(
                400,
                r#"{"error":{"message":"Invalid parameter: 'strict' is not supported for tools","type":"invalid_request_error"}}"#,
            )
        } else {
            Response::sse(chat_reply("{}"))
        }
    });
    let model = from_config(&config(&server, "openai")).unwrap();
    for _ in 0..2 {
        let mut req = request(strict_parameters());
        req.response_format = None;
        let mut stream = model
            .complete(req)
            .await
            .expect("asked again without strict");
        while stream.next().await.is_some() {}
    }
    let bodies: Vec<Value> = server.requests().iter().map(json_body).collect();
    assert_eq!(
        bodies.len(),
        3,
        "the refused one, its retry and the later call"
    );
    assert!(tool_strict(&bodies[0]).is_some());
    assert!(tool_strict(&bodies[1]).is_none());
    assert!(
        tool_strict(&bodies[2]).is_none(),
        "the refusal is remembered"
    );
}
