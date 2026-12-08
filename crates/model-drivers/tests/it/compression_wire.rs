// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that stay usable over a slow link for
// its clients. If your team needs expertise in bandwidth-lean LLM clients
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A request to the sven service goes compressed once the service has said it
//! takes compressed bodies (`Accept-Encoding` on its answers, RFC 7694): the
//! whole conversation is sent with every step, and JSON compresses several
//! times over. Until then, and to an older service that never says so, it
//! goes plainly. A server that refuses an encoded body (415) is asked again
//! plainly, and from then on plainly; any other provider is always asked
//! plainly.

use crate::common::chat_reply;
use std::io::Read as _;
use sven_test_support::http::{Response, Server};

use futures::StreamExt;
use serde_json::Value;
use sven_model::{CompletionRequest, Message};
use sven_model_drivers::{from_config, ModelConfig};

/// What a request arrived as: its `Content-Encoding`, the bytes on the wire
/// and the JSON body they decode to.
#[derive(Debug)]
struct Received {
    encoding: Option<String>,
    wire_bytes: usize,
    body: Value,
}

/// A server that answers every request with a short streamed reply; with
/// `advertise`, every answer says `Accept-Encoding: gzip`. With
/// `refuse_encoded`, a body sent encoded is answered 415, as a server that
/// takes none does.
fn serve(advertise: bool, refuse_encoded: bool) -> Server {
    Server::start(move |request| {
        let mut reply = if refuse_encoded && request.header("content-encoding").is_some() {
            Response::json(415, r#"{"error":{"message":"send the body unencoded"}}"#)
        } else {
            Response::sse(chat_reply("ok"))
        };
        if advertise {
            reply = reply.header("Accept-Encoding", "gzip");
        }
        reply
    })
}

/// What each request the server saw arrived as, oldest first.
fn received(server: &Server) -> Vec<Received> {
    server
        .requests()
        .iter()
        .map(|request| {
            let encoding = request
                .header("content-encoding")
                .map(str::to_ascii_lowercase);
            let plain = match encoding.as_deref() {
                Some("gzip") => {
                    let mut out = Vec::new();
                    flate2::read::GzDecoder::new(request.body.as_slice())
                        .read_to_end(&mut out)
                        .unwrap();
                    out
                }
                _ => request.body.clone(),
            };
            Received {
                encoding,
                wire_bytes: request.body.len(),
                body: serde_json::from_slice(&plain).unwrap_or(Value::Null),
            }
        })
        .collect()
}

fn config(provider: &str, server: &Server) -> ModelConfig {
    ModelConfig {
        provider: provider.into(),
        name: "some-model".into(),
        base_url: Some(format!("{}/v1", server.url())),
        api_key: Some("k".into()),
        ..ModelConfig::default()
    }
}

/// A long conversation, as the steps of a task make one.
fn request() -> CompletionRequest {
    let history: Vec<Message> = (0..40)
        .flat_map(|i| {
            [
                Message::user(format!("step {i}: run the tests and report what failed")),
                Message::assistant(format!(
                    "ran them; test_{i} failed: assertion left == right"
                )),
            ]
        })
        .collect();
    CompletionRequest {
        messages: history,
        ..CompletionRequest::default()
    }
}

async fn ask(provider: &dyn sven_model::ModelProvider) {
    let mut stream = provider.complete(request()).await.expect("answered");
    while let Some(event) = stream.next().await {
        event.expect("streams");
    }
}

#[tokio::test]
async fn a_request_to_the_sven_service_goes_compressed_once_it_says_it_takes_them() {
    let server = serve(true, false);
    let provider = from_config(&config("sven", &server)).unwrap();
    ask(provider.as_ref()).await;
    ask(provider.as_ref()).await;
    let [first, second] = received(&server).try_into().unwrap();
    assert_eq!(first.encoding, None, "before it said so");
    assert_eq!(second.encoding.as_deref(), Some("gzip"));
    assert_eq!(second.body, first.body, "the same request, decoded");
    let plain = serde_json::to_vec(&second.body).unwrap().len();
    assert!(
        second.wire_bytes * 4 < plain,
        "{} on the wire for {plain}",
        second.wire_bytes
    );
}

#[tokio::test]
async fn a_service_that_never_says_it_takes_compressed_bodies_is_asked_plainly() {
    let server = serve(false, false);
    let provider = from_config(&config("sven", &server)).unwrap();
    ask(provider.as_ref()).await;
    ask(provider.as_ref()).await;
    let encodings: Vec<_> = received(&server).into_iter().map(|r| r.encoding).collect();
    assert_eq!(encodings, [None, None]);
}

#[tokio::test]
async fn a_server_that_refuses_an_encoded_body_is_asked_plainly_from_then_on() {
    let server = serve(true, true);
    let provider = from_config(&config("sven", &server)).unwrap();
    for _ in 0..3 {
        ask(provider.as_ref()).await;
    }
    let [first, compressed, again, later] = received(&server).try_into().unwrap();
    assert_eq!(first.encoding, None);
    assert_eq!(compressed.encoding.as_deref(), Some("gzip"));
    assert_eq!(again.encoding, None, "asked again plainly");
    assert_eq!(again.body, compressed.body, "the same request");
    assert_eq!(later.encoding, None, "and plainly from then on");
}

#[tokio::test]
async fn any_other_provider_is_asked_plainly() {
    let server = serve(true, false);
    let provider = from_config(&config("openai", &server)).unwrap();
    ask(provider.as_ref()).await;
    ask(provider.as_ref()).await;
    let encodings: Vec<_> = received(&server).into_iter().map(|r| r.encoding).collect();
    assert_eq!(encodings, [None, None]);
}
