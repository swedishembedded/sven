// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting agent work in the
// place a person already trusts, for its clients. If your team needs
// expertise in agent runtimes connected to a service then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The person's own client lists the places a conversation can start in and
//! starts one there (SL-SPEC-004 TUI-27), against the scripted server of the
//! sign-in tests.

use std::collections::{HashMap, VecDeque};

use sven_control::remote::{NewConversation, NewPersonConversation};
use uuid::Uuid;

use crate::client::RemoteClient;
use crate::login::tests::{json, mock};

const PLACE: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";
const CONVERSATION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

#[tokio::test]
async fn the_places_are_what_the_server_lists_for_the_persons_key() {
    let server = mock(HashMap::from([(
        "/api/person/environments",
        VecDeque::from([json(
            200,
            &format!(
                r#"{{"places":[{{"id":"{PLACE}","name":"cloud box","kind":"environment","online":true,"status":"running"}},
                   {{"id":"{CONVERSATION}","name":"laptop (/work)","kind":"machine","online":false,"status":null}}]}}"#
            ),
        )]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "person-key").unwrap();
    let listed = client.person_places().await.unwrap();
    assert_eq!(listed.places.len(), 2);
    assert_eq!(listed.places[0].name, "cloud box");
    assert_eq!(listed.places[0].status.as_deref(), Some("running"));
    assert!(!listed.places[1].online);
    let heads = server.heads.lock().unwrap();
    assert!(heads[0]
        .to_ascii_lowercase()
        .contains("authorization: bearer person-key"));
}

#[tokio::test]
async fn a_conversation_starts_in_a_place_under_the_id_the_client_chose() {
    let server = mock(HashMap::from([(
        "/api/person/conversations",
        VecDeque::from([json(
            201,
            &format!(r#"{{"id":"{CONVERSATION}","title":"New chat","model":"m"}}"#),
        )]),
    )]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "person-key").unwrap();
    let id: Uuid = CONVERSATION.parse().unwrap();
    let started = client
        .start_person_conversation(&NewPersonConversation {
            environment_id: PLACE.parse().unwrap(),
            new: NewConversation {
                id: Some(id),
                origin: Some("terminal".into()),
                ..NewConversation::default()
            },
        })
        .await
        .unwrap();
    assert_eq!(started.id, id);
    let bodies = server.bodies.lock().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(bodies.last().unwrap()).unwrap(),
        serde_json::json!({ "environment_id": PLACE, "id": CONVERSATION, "origin": "terminal" })
    );
}

#[tokio::test]
async fn a_server_without_places_says_to_update_it_and_one_that_refuses_says_why() {
    let server = mock(HashMap::from([
        (
            "/api/person/environments",
            VecDeque::from([json(404, "{}")]),
        ),
        (
            "/api/person/conversations",
            VecDeque::from([json(
                404,
                r#"{"error":"that is not one of your places","code":"place_not_found"}"#,
            )]),
        ),
    ]));
    let client = RemoteClient::new(&format!("{}/api", server.base), "person-key").unwrap();
    let old = client.person_places().await.unwrap_err();
    assert!(format!("{old:#}").contains("update the server"), "{old:#}");
    let refused = client
        .start_person_conversation(&NewPersonConversation {
            environment_id: PLACE.parse().unwrap(),
            new: NewConversation::default(),
        })
        .await
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("not one of your places"),
        "{refused:#}"
    );
}
