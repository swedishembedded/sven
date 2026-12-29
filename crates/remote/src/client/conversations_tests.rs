// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A host's calls about its own conversations, against the scripted server
//! of the sign-in tests.

use std::collections::{HashMap, VecDeque};

use sven_control::remote::NewConversation;
use uuid::Uuid;

use crate::client::RemoteClient;
use crate::login::tests::{json, mock, Canned, Mock};

const ENVIRONMENT: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";
const CONVERSATION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

/// A path the scripted server answers, which must outlive the test.
fn path(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// A client attached as run `run`, and the server it talks to answering
/// `routes` besides the attach.
async fn attached(run: Uuid, routes: Vec<(&'static str, Canned)>) -> (RemoteClient, Mock) {
    let mut table: HashMap<&'static str, VecDeque<Canned>> = HashMap::from([(
        "/api/environment",
        VecDeque::from([json(
            200,
            &format!(r#"{{"environment_id":"{ENVIRONMENT}"}}"#),
        )]),
    )]);
    for (route, canned) in routes {
        table.entry(route).or_default().push_back(canned);
    }
    let server = mock(table);
    let mut client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    client
        .attach_environment("/work", run, sven_control::HostOffers::default())
        .await
        .unwrap();
    (client, server)
}

fn scoped(run: Uuid) -> String {
    format!("environment={ENVIRONMENT}&run={run}")
}

#[tokio::test]
async fn the_hosts_conversations_are_listed_for_its_environment_and_run() {
    let run = Uuid::new_v4();
    let first = path(format!("/api/conversations?{}", scoped(run)));
    let second = path(format!("/api/conversations?{}&cursor=c2", scoped(run)));
    let (client, server) = attached(
        run,
        vec![
            (
                first,
                json(
                    200,
                    &format!(
                        r#"{{"conversations":[{{"id":"{CONVERSATION}","title":"Fix CI","running":true}}],"next_cursor":"c2"}}"#
                    ),
                ),
            ),
            (second, json(200, r#"{"conversations":[]}"#)),
        ],
    )
    .await;

    let page = client.list_conversations(None).await.unwrap();
    assert_eq!(page.conversations[0].id.to_string(), CONVERSATION);
    assert!(page.conversations[0].running);
    assert_eq!(page.next_cursor.as_deref(), Some("c2"));
    let last = client.list_conversations(Some("c2")).await.unwrap();
    assert!(last.conversations.is_empty());
    assert_eq!(last.next_cursor, None);

    // The machine's key went as a bearer token.
    let heads = server.heads.lock().unwrap();
    assert!(heads
        .iter()
        .filter(|h| h.contains("/api/conversations"))
        .all(|h| h
            .to_ascii_lowercase()
            .contains("authorization: bearer machine-key")));
}

#[tokio::test]
async fn the_archive_is_asked_for_and_each_conversation_says_if_it_is_in_it() {
    use sven_control::remote::ArchiveView;
    let run = Uuid::new_v4();
    let archived = path(format!(
        "/api/conversations?{}&archive=archived",
        scoped(run)
    ));
    let (client, _server) = attached(
        run,
        vec![(
            archived,
            json(
                200,
                &format!(
                    r#"{{"conversations":[{{"id":"{CONVERSATION}","title":"Old","state":"archived"}}]}}"#
                ),
            ),
        )],
    )
    .await;
    let page = client
        .search_conversations(None, None, ArchiveView::Archived)
        .await
        .unwrap();
    assert!(page.conversations[0].archived());
    let plain: sven_control::remote::ConversationSummary =
        serde_json::from_str(&format!(r#"{{"id":"{CONVERSATION}"}}"#)).unwrap();
    assert!(!plain.archived(), "a server with no archive says nothing");
}

#[tokio::test]
async fn a_conversation_starts_with_the_id_the_host_chose() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, server) = attached(
        run,
        vec![(
            route,
            json(
                201,
                &format!(r#"{{"id":"{CONVERSATION}","title":null,"model":"m"}}"#),
            ),
        )],
    )
    .await;
    let id: Uuid = CONVERSATION.parse().unwrap();
    let started = client
        .create_conversation(&NewConversation {
            id: Some(id),
            ..NewConversation::default()
        })
        .await
        .unwrap();
    assert_eq!(started.id, id);
    let bodies = server.bodies.lock().unwrap();
    let sent = bodies.last().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(sent).unwrap(),
        serde_json::json!({ "id": CONVERSATION })
    );
}

#[tokio::test]
async fn a_refused_start_says_the_servers_reason() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![(route, json(402, r#"{"error":"the account has no credit"}"#))],
    )
    .await;
    let e = client
        .create_conversation(&NewConversation::default())
        .await
        .unwrap_err();
    assert!(
        format!("{e:#}").contains("the account has no credit"),
        "{e:#}"
    );
}

#[tokio::test]
async fn listing_before_the_host_attached_is_refused_without_asking() {
    let server = mock(HashMap::new());
    let client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    assert!(client.list_conversations(None).await.is_err());
    assert!(server
        .seen
        .lock()
        .unwrap()
        .iter()
        .all(|(p, _)| !p.starts_with("/api/conversations")));
}

#[tokio::test]
async fn a_message_names_its_request_and_answers_the_answer_it_opened() {
    let id: Uuid = CONVERSATION.parse().unwrap();
    let answer = Uuid::new_v4();
    let route = path(format!("/api/conversations/{id}/messages"));
    let server = mock(HashMap::from([(
        route,
        VecDeque::from([json(202, &format!(r#"{{"message_id":"{answer}"}}"#))]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    let request = Uuid::new_v4();
    let opened = client
        .send_to_conversation(id, "hello", &[], request)
        .await
        .unwrap();
    assert_eq!(opened, Some(answer));
    let bodies = server.bodies.lock().unwrap();
    let sent: serde_json::Value = serde_json::from_str(bodies.last().unwrap()).unwrap();
    assert_eq!(sent["request_id"], serde_json::json!(request));
    assert_eq!(sent["text"], "hello");
}

/// The literal body of a steering message, as a server reads it.
#[tokio::test]
async fn a_steering_message_says_so() {
    let id: Uuid = CONVERSATION.parse().unwrap();
    let route = path(format!("/api/conversations/{id}/messages"));
    let server = mock(HashMap::from([(
        route,
        VecDeque::from([json(202, r#"{}"#)]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    let request: Uuid = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10".parse().unwrap();
    client
        .steer_conversation(id, "use the other file", request)
        .await
        .unwrap();
    let bodies = server.bodies.lock().unwrap();
    let sent: serde_json::Value = serde_json::from_str(bodies.last().unwrap()).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "text": "use the other file",
            "request_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10", "steer": true })
    );
}

#[tokio::test]
async fn the_model_catalogue_is_relayed_as_the_server_wrote_it() {
    let catalogue = r#"{"models":["a","b"],"defaultModel":"a","autoMode":true}"#;
    let server = mock(HashMap::from([(
        "/api/models",
        VecDeque::from([json(200, catalogue)]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "machine-key").unwrap();
    assert_eq!(
        client.models().await.unwrap(),
        serde_json::from_str::<serde_json::Value>(catalogue).unwrap()
    );
}

#[tokio::test]
async fn an_id_held_by_someone_else_is_not_mistaken_for_a_lost_environment() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![(
            route,
            json(
                409,
                r#"{"error":"that id is not available","code":"id_unavailable"}"#,
            ),
        )],
    )
    .await;
    let e = client
        .create_conversation(&NewConversation {
            id: Some(Uuid::new_v4()),
            ..NewConversation::default()
        })
        .await
        .unwrap_err();
    assert!(
        e.downcast_ref::<crate::client::EnvironmentTaken>()
            .is_none(),
        "{e:#}"
    );
}

#[tokio::test]
async fn a_server_that_lets_this_computer_start_no_conversations_says_so() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let not_found = || json(404, r#"{"error":"not found"}"#);
    let (client, _server) = attached(
        run,
        vec![
            (route, not_found()),
            (route, not_found()),
            ("/api/models", not_found()),
        ],
    )
    .await;
    let listed = client.list_conversations(None).await.unwrap_err();
    let started = client
        .create_conversation(&NewConversation::default())
        .await
        .unwrap_err();
    let models = client.models().await.unwrap_err();
    for e in [listed, started, models] {
        assert!(
            e.downcast_ref::<crate::client::ConversationsUnavailable>()
                .is_some(),
            "{e:#}"
        );
        assert!(e.to_string().contains("older than sven"), "{e:#}");
        assert!(!e.to_string().contains("not turned on"), "{e:#}");
    }
}

const FEATURE_OFF: &str = "Starting and listing conversations from your computer is not turned on for your account on this server. An administrator turns it on under Admin → Features → Agent work (Computers start their own conversations).";

fn feature_off() -> Canned {
    json(
        403,
        &format!(
            r#"{{"error":"{FEATURE_OFF}","code":"feature_off","feature":"machine-conversations"}}"#
        ),
    )
}

#[tokio::test]
async fn a_feature_that_is_off_is_the_servers_reason_not_a_refused_token() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![
            (route, feature_off()),
            (route, feature_off()),
            ("/api/models", feature_off()),
        ],
    )
    .await;
    let listed = client.list_conversations(None).await.unwrap_err();
    let started = client
        .create_conversation(&NewConversation::default())
        .await
        .unwrap_err();
    let models = client.models().await.unwrap_err();
    for e in [listed, started, models] {
        let refused = e
            .downcast_ref::<crate::client::ServerRefused>()
            .unwrap_or_else(|| panic!("not a ServerRefused: {e:#}"));
        assert_eq!(refused.status, 403);
        assert_eq!(refused.code.as_deref(), Some("feature_off"));
        assert_eq!(e.to_string(), FEATURE_OFF);
        assert!(e.downcast_ref::<crate::client::TokenRefused>().is_none());
    }
}

#[tokio::test]
async fn a_bare_403_is_still_a_refused_token_and_a_401_carries_the_servers_sentence() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![
            (route, json(403, r#"{"error":"forbidden"}"#)),
            (
                route,
                json(
                    401,
                    r#"{"error":"not a connected machine's key","code":"not_a_machine_key"}"#,
                ),
            ),
        ],
    )
    .await;
    let bare = client.list_conversations(None).await.unwrap_err();
    assert!(bare.downcast_ref::<crate::client::TokenRefused>().is_some());
    let keyed = client.list_conversations(None).await.unwrap_err();
    let refused = keyed.downcast_ref::<crate::client::TokenRefused>().unwrap();
    assert_eq!(
        refused.server_said.as_deref(),
        Some("not a connected machine's key")
    );
    assert!(keyed.to_string().contains("sven auth login"), "{keyed}");
    assert!(
        keyed.to_string().contains("not a connected machine's key"),
        "{keyed}"
    );
}

#[tokio::test]
async fn a_404_that_carries_a_code_is_the_servers_reason_not_an_older_server() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![(
            route,
            json(404, r#"{"error":"not found","code":"not_found"}"#),
        )],
    )
    .await;
    let e = client.list_conversations(None).await.unwrap_err();
    let refused = e.downcast_ref::<crate::client::ServerRefused>().unwrap();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (404, Some("not_found"))
    );
    assert!(e
        .downcast_ref::<crate::client::ConversationsUnavailable>()
        .is_none());
}

#[tokio::test]
async fn a_replaced_run_is_the_servers_sentence() {
    let run = Uuid::new_v4();
    let route = path(format!("/api/conversations?{}", scoped(run)));
    let (client, _server) = attached(
        run,
        vec![(
            route,
            json(
                409,
                r#"{"error":"another sven rc took over this environment","code":"environment_superseded"}"#,
            ),
        )],
    )
    .await;
    let e = client.list_conversations(None).await.unwrap_err();
    let taken = e.downcast_ref::<crate::client::EnvironmentTaken>().unwrap();
    assert_eq!(taken.0, "another sven rc took over this environment");
}
