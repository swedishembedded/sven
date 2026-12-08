// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable agent-to-model
// integration for its clients. If your team needs expertise in streaming model
// protocols then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What each SSE-speaking driver reads from a server-sent event stream that
//! arrives a few bytes at a time.
//!
//! Every driver is served the same kind of transcript - a keep-alive comment,
//! `event:` lines, CRLF line ends, a payload that is not JSON, and text whose
//! multi-byte characters the transport splits - through its public provider,
//! and the events it emits are compared with a pinned list. The list is the
//! contract: a change to how a driver frames the stream changes it.

use std::time::Duration;
use sven_test_support::http::{Response, Server};

use futures::StreamExt;
use sven_model::{CompletionRequest, Message};
use sven_model_drivers::{from_config, ModelConfig};

/// The transport splits the body every this many bytes, so the splits land
/// inside multi-byte characters, inside `\r\n` and inside `data:`.
const PIECE: usize = 5;

/// Serves `body` to every request, `PIECE` bytes per write, and closes the
/// connection to end it (no `Content-Length`).
fn serve_in_pieces(body: &'static str) -> Server {
    Server::reply(Response::sse(body).in_pieces(PIECE, Duration::from_millis(1)))
}

/// Every event `provider` emits for one request, as debug text.
async fn events(cfg: ModelConfig) -> Vec<String> {
    let provider = from_config(&cfg).unwrap();
    let mut stream = provider
        .complete(CompletionRequest {
            messages: vec![Message::user("hello")],
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(match item {
            Ok(event) => format!("{event:?}"),
            Err(e) => format!("Err({e:#})"),
        });
    }
    out
}

fn config(provider: &str, model: &str, base_url: String) -> ModelConfig {
    ModelConfig {
        provider: provider.into(),
        name: model.into(),
        api_key: Some("test-key".into()),
        base_url: Some(base_url),
        cache_system_prompt: false,
        cache_tools: false,
        cache_conversation: false,
        cache_images: false,
        cache_tool_results: false,
        ..ModelConfig::default()
    }
}

#[tokio::test]
async fn anthropic_reads_a_stream_split_anywhere() {
    let server = serve_in_pieces(concat!(
        "event: message_start\r\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\r\n\r\n",
        ": keep-alive\n\n",
        "data: not json\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"café 中 🎉\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    ));
    let got = events(config("anthropic", "claude-test", server.url())).await;
    assert_eq!(got, ANTHROPIC);
}

#[tokio::test]
async fn google_reads_a_stream_split_anywhere() {
    let server = serve_in_pieces(concat!(
        ": keep-alive\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"café 中 🎉\"}]}}]}\r\n\r\n",
        "data: not json\n\n",
        "data: {\"candidates\":[{\"finishReason\":\"STOP\"}]}\n\n",
        "data: {\"usageMetadata\":{\"promptTokenCount\":9,\"candidatesTokenCount\":4}}\n\n",
        "data: [DONE]\n\n",
    ));
    let got = events(config("google", "gemini-test", server.url())).await;
    assert_eq!(got, GOOGLE);
}

#[tokio::test]
async fn cohere_reads_a_stream_split_anywhere() {
    let server = serve_in_pieces(concat!(
        "event: content-delta\r\n",
        "data: {\"type\":\"content-delta\",\"delta\":{\"message\":{\"content\":{\"text\":\"café 中 🎉\"}}}}\r\n\r\n",
        ": keep-alive\n\n",
        "data: not json\n\n",
        "data: {\"type\":\"message-end\",\"delta\":{\"finish_reason\":\"COMPLETE\",\"usage\":{\"tokens\":{\"input_tokens\":3,\"output_tokens\":2}}}}\n\n",
        "data: [DONE]\n\n",
    ));
    let got = events(config("cohere", "command-test", server.url())).await;
    assert_eq!(got, COHERE);
}

#[tokio::test]
async fn openai_reads_a_stream_split_anywhere() {
    let server = serve_in_pieces(concat!(
        ": keep-alive\n\n",
        "data: {\"model\":\"served-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"café 中 🎉\"}}]}\r\n\r\n",
        "data:{\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]",
    ));
    let mut got = events(config("openai", "gpt-test", format!("{}/v1", server.url()))).await;
    // Every chunk that completes a line but no event yields an empty
    // `TextDelta` (the stall watchdog's sign of life), so how many there are
    // depends on where the transport split the body, not on the driver.
    got.retain(|event| event != r#"TextDelta("")"#);
    assert_eq!(got, OPENAI);
}

const ANTHROPIC: &[&str] = &[
    "Usage { input_tokens: 5, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: None }",
    "TextDelta(\"café 中 🎉\")",
    "Usage { input_tokens: 0, output_tokens: 7, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: None }",
    "Done",
];

const GOOGLE: &[&str] = &[
    "TextDelta(\"café 中 🎉\")",
    "Done",
    "Usage { input_tokens: 9, output_tokens: 4, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: None }",
    "Done",
];

const COHERE: &[&str] = &[
    "TextDelta(\"café 中 🎉\")",
    "Usage { input_tokens: 3, output_tokens: 2, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: None }",
    "Done",
];

/// The `data:` frame without a space after the colon is read (the space is
/// optional in the format), and the last frame is read although the stream
/// ends without a line end.
const OPENAI: &[&str] = &[
    "TextDelta(\"café 中 🎉\")",
    "Served { model: \"served-model\", seed: None }",
    "Done",
];
