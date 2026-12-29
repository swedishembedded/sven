// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a front asks of the server about a conversation, against the
//! scripted server of the sign-in tests.

use std::collections::{HashMap, VecDeque};

use uuid::Uuid;

use crate::client::{Busy, ConversationNotFound, RemoteClient};
use crate::login::tests::{json, mock, Canned};

const ID: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

async fn client(routes: Vec<(String, Canned)>) -> (RemoteClient, crate::login::tests::Mock) {
    let mut table: HashMap<&'static str, VecDeque<Canned>> = HashMap::new();
    for (path, canned) in routes {
        table.entry(leak(path)).or_default().push_back(canned);
    }
    let server = mock(table);
    let client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    (client, server)
}

#[tokio::test]
async fn a_rename_and_auto_approve_go_as_the_server_takes_them() {
    let id: Uuid = ID.parse().unwrap();
    let (client, server) = client(vec![(
        format!("/api/conversations/{ID}"),
        json(
            200,
            &format!(r#"{{"id":"{ID}","title":"New","auto_approve":true}}"#),
        ),
    )])
    .await;
    client
        .update_conversation(id, Some("New"), Some(true))
        .await
        .unwrap();
    let head = server.heads.lock().unwrap().last().unwrap().clone();
    assert!(head.starts_with("PATCH "), "{head}");
    let body: serde_json::Value =
        serde_json::from_str(server.bodies.lock().unwrap().last().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"title": "New", "autoApprove": true})
    );
    assert!(
        client.update_conversation(id, None, None).await.is_err(),
        "nothing to change"
    );
}

#[tokio::test]
async fn archiving_and_unarchiving_go_as_the_server_takes_them() {
    let id: Uuid = ID.parse().unwrap();
    let (client, server) = client(vec![(
        format!("/api/conversations/{ID}"),
        json(200, &format!(r#"{{"id":"{ID}","state":"archived"}}"#)),
    )])
    .await;
    client.archive_conversation(id, true).await.unwrap();
    let body: serde_json::Value =
        serde_json::from_str(server.bodies.lock().unwrap().last().unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({"archived": true}));
}

#[tokio::test]
async fn regenerate_and_edit_answer_the_new_turn_and_say_when_busy() {
    let id: Uuid = ID.parse().unwrap();
    let answer = Uuid::new_v4();
    let (client, server) = client(vec![
        (
            format!("/api/conversations/{ID}/regenerate"),
            json(202, &format!(r#"{{"message_id":"{answer}"}}"#)),
        ),
        (
            format!("/api/conversations/{ID}/edit"),
            json(
                409,
                r#"{"error":"an answer is being written","code":"answer_in_progress"}"#,
            ),
        ),
    ])
    .await;
    assert_eq!(client.regenerate(id).await.unwrap(), answer);
    let e = client.edit_message(id, "m1", "again").await.unwrap_err();
    assert!(e.downcast_ref::<Busy>().is_some(), "{e:#}");
    let body: serde_json::Value =
        serde_json::from_str(server.bodies.lock().unwrap().last().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"message_id": "m1", "text": "again"})
    );
}

#[tokio::test]
async fn cost_delete_and_a_conversation_of_another_host() {
    let id: Uuid = ID.parse().unwrap();
    let (client, _server) = client(vec![(
        format!("/api/conversations/{ID}/cost"),
        json(200, r#"{"charged_micro_usd":"1250000"}"#),
    )])
    .await;
    assert_eq!(client.conversation_cost(id).await.unwrap(), 1_250_000);
    // Not this host's (the scripted server knows no DELETE route): not found.
    let e = client.delete_conversation(id).await.unwrap_err();
    assert!(e.downcast_ref::<ConversationNotFound>().is_some(), "{e:#}");
}

#[tokio::test]
async fn a_file_follows_the_redirect_to_its_store_without_the_key() {
    let id: Uuid = ID.parse().unwrap();
    let store = mock(HashMap::from([(
        "/store/f1",
        VecDeque::from([(200, "", "PNG".to_string())]),
    )]));
    let location: &'static str = leak(format!("location: {}/store/f1\r\n", store.base));
    let api = mock(HashMap::from([(
        leak(format!("/api/conversations/{ID}/files/f1")),
        VecDeque::from([(302, location, String::new())]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", api.base), "machine-key").unwrap();
    let file = client.conversation_file(id, "f1").await.unwrap();
    assert_eq!(file.bytes, b"PNG");
    // The machine's key never went to the store.
    let heads = store.heads.lock().unwrap();
    assert!(
        heads
            .iter()
            .all(|h| !h.to_ascii_lowercase().contains("authorization")),
        "{heads:?}"
    );
}
