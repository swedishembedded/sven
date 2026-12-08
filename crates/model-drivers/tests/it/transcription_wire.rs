// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: `transcribe` posts one multipart request to `{base}/audio/transcriptions`
//! with the audio as `file`, the `model` and, when given, the `language`, under
//! the caller's bearer key; it returns the `text` of the answer, and names the
//! server's own `error.message` when the status is not a success.
//!
//! Swedish Embedded AB implements solutions for speech input to agent
//! interfaces for its clients. If your team needs expertise in streaming
//! speech recognition then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::json;
use sven_model_drivers::transcribe;
use sven_test_support::http::{Response, Server};

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[tokio::test]
async fn posts_file_model_and_language_and_returns_the_text() {
    let server = Server::reply(Response::json(
        200,
        json!({"text": "hello world", "usage": {"seconds": 1.5}}),
    ));
    let text = transcribe(
        &format!("{}/v1/", server.url()),
        "secret-key",
        "asr-model",
        Some("sv"),
        b"OggS-bytes".to_vec(),
    )
    .await
    .expect("a transcript");
    assert_eq!(text, "hello world");

    let request = server.requests().remove(0);
    assert_eq!(request.path, "/v1/audio/transcriptions");
    assert_eq!(request.header("authorization"), Some("Bearer secret-key"));
    assert!(request
        .header("content-type")
        .is_some_and(|t| t.starts_with("multipart/form-data")));
    assert!(contains(&request.body, "name=\"file\""));
    assert!(contains(&request.body, "audio/ogg"));
    assert!(contains(&request.body, "OggS-bytes"));
    assert!(contains(&request.body, "name=\"model\""));
    assert!(contains(&request.body, "asr-model"));
    assert!(contains(&request.body, "name=\"language\""));
}

#[tokio::test]
async fn language_is_omitted_when_not_given() {
    let server = Server::reply(Response::json(200, json!({"text": "x"})));
    transcribe(&format!("{}/v1", server.url()), "k", "m", None, vec![1])
        .await
        .unwrap();
    assert!(!contains(&server.requests()[0].body, "name=\"language\""));
}

#[tokio::test]
async fn a_refusal_names_the_status_and_the_servers_message() {
    let server = Server::reply(Response::json(
        402,
        json!({"error": {"message": "balance exhausted"}}),
    ));
    let err = transcribe(&format!("{}/v1", server.url()), "k", "m", None, vec![1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("402"), "{err}");
    assert!(err.contains("balance exhausted"), "{err}");
}

#[tokio::test]
async fn an_answer_without_text_is_an_error() {
    let server = Server::reply(Response::json(200, json!({"usage": {"seconds": 1.0}})));
    let err = transcribe(&format!("{}/v1", server.url()), "k", "m", None, vec![1]).await;
    assert!(err.is_err());
}
