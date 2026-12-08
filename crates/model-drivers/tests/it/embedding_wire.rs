// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the OpenAI-compatible embedder sends the texts of one call as one
//! `/v1/embeddings` request, returns one vector per text in the order asked
//! whatever order the server answers in, learns the vector length from the
//! first answer, and refuses an answer that cannot be used.
//!
//! Swedish Embedded AB implements solutions for retrieval over private agent
//! memory for its clients. If your team needs expertise in semantic search that
//! keeps tenants apart then you can procure our services by sending an email to
//! info@swedishembedded.com.

use crate::common::json_body;
use serde_json::{json, Value};
use sven_memory_api::{Embedder, MemoryError};
use sven_model_drivers::OpenAiEmbedder;
use sven_test_support::http::{Response, Server};

/// Serves each of `answers` to one request, in turn.
fn serve(answers: Vec<(u16, Value)>) -> Server {
    Server::sequence(
        answers
            .into_iter()
            .map(|(status, body)| Response::json(status, body))
            .collect(),
    )
}

fn answer(vectors: &[(usize, [f32; 3])]) -> Value {
    json!({"object": "list", "model": "m", "data": vectors.iter()
        .map(|(index, v)| json!({"object": "embedding", "index": index, "embedding": v}))
        .collect::<Vec<_>>()})
}

#[tokio::test]
async fn one_request_per_call_vectors_in_the_order_asked_and_dims_learned() {
    let server = serve(vec![
        (200, answer(&[(0, [1.0, 0.0, 0.0])])),
        // The server answers out of order.
        (200, answer(&[(1, [0.0, 1.0, 0.0]), (0, [1.0, 0.0, 0.0])])),
    ]);
    let embedder = OpenAiEmbedder::connect(format!("{}/v1", server.url()), None, "embed-model")
        .await
        .expect("the probe answers");
    assert_eq!(embedder.spec().dims, 3);
    assert_eq!(embedder.spec().model_id, "embed-model");
    let vectors = embedder
        .embed(&["first".into(), "second".into()])
        .await
        .expect("an answer");
    assert_eq!(vectors, vec![vec![1.0, 0.0, 0.0], vec![0.0, 1.0, 0.0]]);
    let call = json_body(&server.requests()[1]);
    assert_eq!(call["model"], "embed-model");
    assert_eq!(call["input"], json!(["first", "second"]));
}

#[tokio::test]
async fn an_unusable_answer_is_an_error_not_a_shorter_list() {
    let server = serve(vec![
        (200, answer(&[(0, [1.0, 0.0, 0.0])])),
        (200, answer(&[(0, [1.0, 0.0, 0.0])])),
        (500, json!({"error": {"message": "overloaded"}})),
    ]);
    let embedder = OpenAiEmbedder::connect(format!("{}/v1", server.url()), None, "m")
        .await
        .unwrap();
    let short = embedder.embed(&["a".into(), "b".into()]).await;
    assert!(
        matches!(short, Err(MemoryError::Unavailable(_))),
        "{short:?}"
    );
    let failed = embedder.embed(&["a".into()]).await;
    assert!(
        matches!(failed, Err(MemoryError::Unavailable(_))),
        "{failed:?}"
    );
}
