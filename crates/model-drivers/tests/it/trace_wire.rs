// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one request through
// every agent and model server it touches for its clients. If your team needs
// expertise in distributed tracing of AI agent systems then you can procure
// our services by sending an email to info@swedishembedded.com.
//! A request made under a trace context carries it to the model server as the
//! W3C `traceparent` and `tracestate` headers, whichever driver sends it; a
//! request made under none carries neither.

use crate::common::chat_reply;
use futures::StreamExt;
use sven_model::{CompletionRequest, Message};
use sven_model_drivers::{from_config, ModelConfig};
use sven_test_support::http::{Response, Server};
use sven_vocab::TraceContext;

const PARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

/// The first request `provider` sent to a local server for `request`.
async fn request_sent_by(
    provider: &str,
    request: CompletionRequest,
) -> sven_test_support::http::Request {
    let server = Server::reply(Response::sse(chat_reply("hi")));
    let config = ModelConfig {
        provider: provider.into(),
        name: "some-model".into(),
        api_key: Some("sk-test".into()),
        base_url: Some(format!("{}/v1", server.url())),
        ..ModelConfig::default()
    };
    let model = from_config(&config).unwrap();
    // The reply is not in the driver's own format; only the request matters.
    if let Ok(mut stream) = model.complete(request).await {
        while stream.next().await.is_some() {}
    }
    server.requests().remove(0)
}

fn request(trace: Option<TraceContext>) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::user("hello")],
        stream: true,
        trace,
        ..Default::default()
    }
}

#[tokio::test]
async fn every_http_driver_sends_the_requests_trace_context() {
    let ctx = TraceContext::parse(PARENT, Some("vendor=1")).unwrap();
    for provider in ["openai", "anthropic", "google", "cohere"] {
        let sent = request_sent_by(provider, request(Some(ctx.clone()))).await;
        assert_eq!(sent.header("traceparent"), Some(PARENT), "{provider}");
        assert_eq!(sent.header("tracestate"), Some("vendor=1"), "{provider}");
    }
}

#[tokio::test]
async fn a_request_without_a_context_sends_no_trace_headers() {
    for provider in ["openai", "anthropic", "google", "cohere"] {
        let sent = request_sent_by(provider, request(None)).await;
        assert_eq!(sent.header("traceparent"), None, "{provider}");
        assert_eq!(sent.header("tracestate"), None, "{provider}");
    }
}

#[tokio::test]
async fn a_context_without_tracestate_sends_only_traceparent() {
    let ctx = TraceContext::parse(PARENT, None).unwrap();
    let sent = request_sent_by("openai", request(Some(ctx))).await;
    assert_eq!(sent.header("traceparent"), Some(PARENT));
    assert_eq!(sent.header("tracestate"), None);
}
