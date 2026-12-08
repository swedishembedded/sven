// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents on locally served reasoning models
// for its clients. If your team needs expertise in running thinking models in
// agent loops you can procure our services by sending an email to
// info@swedishembedded.com.
//! Spec: the `brain` provider sends `chat_template_kwargs.enable_thinking`
//! when the configuration says so, and nothing when it does not.

use crate::common::{chat_reply, json_body};
use futures::StreamExt;
use serde_json::{json, Value};
use sven_model::{CompletionRequest, Message};
use sven_model_drivers::{from_config, ModelConfig};
use sven_test_support::http::{Response, Server};

/// Serves one chat completion and returns the request body it received.
async fn body_sent_to_brain(configure: impl FnOnce(&mut ModelConfig)) -> Value {
    body_sent_with(configure, None).await
}

/// As [`body_sent_to_brain`], for a request that sets the thinking switch itself.
async fn body_sent_with(
    configure: impl FnOnce(&mut ModelConfig),
    enable_thinking: Option<bool>,
) -> Value {
    let server = Server::reply(Response::sse(chat_reply("hi")));
    let mut cfg = ModelConfig {
        provider: "brain".into(),
        name: "m".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    configure(&mut cfg);
    let provider = from_config(&cfg).unwrap();
    let request = CompletionRequest {
        messages: vec![Message::user("hello")],
        stream: true,
        enable_thinking,
        ..Default::default()
    };
    let mut stream = provider.complete(request).await.unwrap();
    while stream.next().await.is_some() {}
    json_body(&server.requests()[0])
}

#[tokio::test]
async fn a_configured_enable_thinking_is_sent_as_a_template_argument() {
    let body = body_sent_to_brain(|cfg| cfg.enable_thinking = Some(false)).await;
    assert_eq!(
        body["chat_template_kwargs"]["enable_thinking"],
        json!(false)
    );
    let body = body_sent_to_brain(|cfg| cfg.enable_thinking = Some(true)).await;
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], json!(true));
}

#[tokio::test]
async fn nothing_is_sent_when_the_configuration_is_silent() {
    let body = body_sent_to_brain(|_| {}).await;
    assert!(body.get("chat_template_kwargs").is_none(), "{body}");
}

#[tokio::test]
async fn an_explicit_driver_option_wins() {
    let body = body_sent_to_brain(|cfg| {
        cfg.enable_thinking = Some(false);
        cfg.driver_options = json!({"chat_template_kwargs": {"enable_thinking": true, "other": 1}});
    })
    .await;
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], json!(true));
    assert_eq!(body["chat_template_kwargs"]["other"], json!(1));
}

#[tokio::test]
async fn a_request_that_sets_the_switch_beats_the_configuration_and_the_driver_options() {
    let body = body_sent_with(|cfg| cfg.enable_thinking = Some(true), Some(false)).await;
    assert_eq!(
        body["chat_template_kwargs"]["enable_thinking"],
        json!(false)
    );
    let body = body_sent_with(
        |cfg| {
            cfg.driver_options =
                json!({"chat_template_kwargs": {"enable_thinking": true, "other": 1}})
        },
        Some(false),
    )
    .await;
    assert_eq!(
        body["chat_template_kwargs"]["enable_thinking"],
        json!(false)
    );
    assert_eq!(
        body["chat_template_kwargs"]["other"],
        json!(1),
        "the rest of the arguments stay"
    );
    let body = body_sent_with(|_| {}, Some(true)).await;
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], json!(true));
}
