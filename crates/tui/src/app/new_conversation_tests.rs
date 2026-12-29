// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for starting a conversation that every surface shows, from the
//! terminal, in a place the person chooses (SL-SPEC-004 TUI-27), with a
//! recording stand-in for the server: the places come from the server;
//! choosing an environment makes the conversation there and attaches to it;
//! choosing this computer records from the first entry; without a sign-in the
//! command says how to sign in.
//!
//! Swedish Embedded AB implements solutions for starting agent work in the
//! place a person already trusts, from any surface, for its clients. If your
//! team needs expertise in terminal interfaces for agent runtimes then you
//! can procure our services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use futures::FutureExt as _;

use crate::app::service_conversations::{
    ServiceConversation, ServiceConversations, ServicePlace, SharedServiceConversations,
};
use crate::app::{AgentTask, App};

const PLACE: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";
const MADE: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

/// The server: two places, and what was asked of it.
#[derive(Default)]
struct StandIn {
    started_in: Mutex<Vec<String>>,
    attached: Mutex<Vec<String>>,
}

impl ServiceConversations for StandIn {
    fn places(&self) -> BoxFuture<'static, Result<Vec<ServicePlace>, String>> {
        async {
            Ok(vec![
                ServicePlace {
                    id: PLACE.into(),
                    name: "cloud box".into(),
                    detail: "cloud environment, running".into(),
                },
                ServicePlace {
                    id: "1c2d3e4f-5061-4728-8394-a5b6c7d8e9f0".into(),
                    name: "laptop (/work)".into(),
                    detail: "computer, offline".into(),
                },
            ])
        }
        .boxed()
    }

    fn start_in(&self, place: &str) -> BoxFuture<'static, Result<ServiceConversation, String>> {
        self.started_in.lock().unwrap().push(place.to_string());
        async {
            Ok(ServiceConversation {
                id: MADE.into(),
                title: "New chat".into(),
                updated_at: chrono::Utc::now(),
                archived: false,
            })
        }
        .boxed()
    }

    fn list(&self) -> BoxFuture<'static, Result<Vec<ServiceConversation>, String>> {
        async { Ok(Vec::new()) }.boxed()
    }

    fn archive(&self, _id: &str, _archived: bool) -> BoxFuture<'static, Result<(), String>> {
        async { Ok(()) }.boxed()
    }

    fn attach(&self, id: &str) -> Option<AgentTask> {
        self.attached.lock().unwrap().push(id.to_string());
        Some(Box::new(|mut requests, _events, _questions| {
            async move { while requests.recv().await.is_some() {} }.boxed()
        }))
    }
}

fn signed_in() -> (App, Arc<StandIn>) {
    let server = Arc::new(StandIn::default());
    let (mut app, _rx) = App::for_testing();
    app.service_conversations = Some(Arc::clone(&server) as SharedServiceConversations);
    app.screen_text(160, 40);
    (app, server)
}

fn toasts(app: &App) -> Vec<String> {
    app.ui.toasts.iter().map(|t| t.message.clone()).collect()
}

#[tokio::test]
async fn the_places_listed_are_the_servers_and_this_computer() {
    let (mut app, server) = signed_in();
    app.submit_user_input("/new --on");
    app.settle_background().await;
    let screen = app.screen_text(160, 40);
    assert!(screen.contains("cloud box"), "{screen}");
    assert!(screen.contains("laptop (/work)"), "{screen}");
    assert!(screen.contains("here"), "{screen}");
    assert!(
        server.started_in.lock().unwrap().is_empty(),
        "listing starts nothing"
    );
}

#[tokio::test]
async fn choosing_an_environment_makes_the_conversation_there_and_attaches_to_it() {
    let (mut app, server) = signed_in();
    let before = app.sessions.active_id.clone();
    app.submit_user_input("/new --on cloud box");
    app.settle_background().await;

    assert_eq!(*server.started_in.lock().unwrap(), [PLACE]);
    let active = app.sessions.active_id.clone();
    assert_ne!(active, before);
    assert_eq!(active.as_str(), MADE, "the conversation the server made");
    assert!(app.is_server_session(&active));
    assert_eq!(*server.attached.lock().unwrap(), [MADE]);
}

#[tokio::test]
async fn a_place_the_server_does_not_list_starts_nothing() {
    let (mut app, server) = signed_in();
    app.submit_user_input("/new --on mainframe");
    app.settle_background().await;
    assert!(server.started_in.lock().unwrap().is_empty());
    assert!(
        toasts(&app).iter().any(|t| t.contains("no place named")),
        "{:?}",
        toasts(&app)
    );
}

#[tokio::test]
async fn choosing_this_computer_opens_a_session_here_and_records_it_from_its_first_entry() {
    let (mut app, server) = signed_in();
    let before = app.sessions.active_id.clone();
    app.submit_user_input("/new --on here");
    app.settle_background().await;

    let active = app.sessions.active_id.clone();
    assert_ne!(active, before, "a new session");
    assert!(!app.is_server_session(&active), "it runs here");
    assert!(
        server.started_in.lock().unwrap().is_empty(),
        "nothing is made at the server: the recording makes the conversation"
    );
    // The session was asked to record itself before anything was said.
    assert!(
        app.agent
            .notice
            .as_deref()
            .is_some_and(|n| n.starts_with("sharing")),
        "{:?}",
        app.agent.notice
    );
}

#[tokio::test]
async fn without_a_sign_in_the_command_says_how_to_sign_in() {
    let (mut app, _rx) = App::for_testing();
    app.screen_text(160, 40);
    let before = app.sessions.active_id.clone();
    for line in ["/new --on here", "/new --on cloud box", "/new --on"] {
        app.submit_user_input(line);
    }
    app.settle_background().await;
    assert_eq!(app.sessions.active_id, before, "no session was opened");
    let said = toasts(&app);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(
        said.iter().all(|t| t.contains("sven auth login")),
        "{said:?}"
    );
}
