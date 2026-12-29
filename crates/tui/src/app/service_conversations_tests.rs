// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the account's conversations in the terminal (SL-SPEC-004
//! TUI-26), with a recording stand-in for the server: signed in, the library
//! lists them beside the saved ones; opening one attaches the terminal to it,
//! so the server's agent answers and what the person types goes there; the
//! terminal keeps no file of it, and changes to it are refused here.
//!
//! Swedish Embedded AB implements solutions for following one conversation
//! from every surface, for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use futures::FutureExt as _;
use sven_frontend::agent::AgentRequest;
use sven_machines::AgentEvent;

use crate::app::service_conversations::{ServiceConversation, ServiceConversations, ServicePlace};
use crate::app::{AgentTask, App};
use crate::keys::Action;

/// The server: one conversation, and what its attached agents were sent.
#[derive(Default)]
struct StandIn {
    attached: Mutex<Vec<String>>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl ServiceConversations for StandIn {
    fn list(&self) -> BoxFuture<'static, Result<Vec<ServiceConversation>, String>> {
        async {
            Ok(vec![ServiceConversation {
                id: "0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0".into(),
                title: "Pump firmware review".into(),
                updated_at: chrono::Utc::now(),
                archived: false,
            }])
        }
        .boxed()
    }

    fn archive(&self, _id: &str, _archived: bool) -> BoxFuture<'static, Result<(), String>> {
        async { Ok(()) }.boxed()
    }

    fn places(&self) -> BoxFuture<'static, Result<Vec<ServicePlace>, String>> {
        async { Err("this stand-in offers no places".to_string()) }.boxed()
    }

    fn start_in(&self, _place: &str) -> BoxFuture<'static, Result<ServiceConversation, String>> {
        async { Err("this stand-in starts nothing".to_string()) }.boxed()
    }

    fn attach(&self, id: &str) -> Option<AgentTask> {
        self.attached.lock().unwrap().push(id.to_string());
        let sent = Arc::clone(&self.sent);
        Some(Box::new(
            move |mut requests, events: tokio::sync::mpsc::Sender<AgentEvent>, _questions| {
                async move {
                    // A turn written in the web app, ended, as the server's record gives it.
                    let _ = events
                        .send(AgentEvent::UserMessage("written in the web app".into()))
                        .await;
                    let _ = events.send(AgentEvent::TurnComplete).await;
                    while let Some(request) = requests.recv().await {
                        if let AgentRequest::Submit { content, .. }
                        | AgentRequest::Resubmit {
                            new_user_content: content,
                            ..
                        } = request
                        {
                            sent.lock().unwrap().push(content);
                        }
                    }
                }
                .boxed()
            },
        ))
    }
}

#[tokio::test]
async fn the_library_lists_the_server_s_conversations_and_opening_one_attaches_to_it() {
    let server = Arc::new(StandIn::default());
    let (mut app, _rx) = App::for_testing();
    app.service_conversations =
        Some(Arc::clone(&server) as crate::app::service_conversations::SharedServiceConversations);
    app.screen_text(160, 40);
    app.dispatch_action(Action::OpenLibrary);
    app.settle_background().await;
    let screen = app.screen_text(160, 40);
    assert!(
        screen.contains("Pump firmware review"),
        "listed beside the saved ones\n{screen}"
    );

    app.dispatch_action(Action::SessionPickerSelect);
    app.settle_background().await;
    let id = app.sessions.active_id.clone();
    assert_eq!(
        id.as_str(),
        "0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0",
        "its pane is in use"
    );
    assert!(app.is_server_session(&id));
    assert_eq!(
        *server.attached.lock().unwrap(),
        [id.as_str().to_string()],
        "attached once"
    );

    // The server's agent answers; what is typed goes to it.
    for _ in 0..50 {
        tokio::task::yield_now().await;
        app.drain_agent_events_for_test();
        if app.screen_text(160, 40).contains("written in the web app") && !app.is_agent_busy() {
            break;
        }
    }
    assert!(app.screen_text(160, 40).contains("written in the web app"));
    app.inject_input("and the tests?");
    app.dispatch_action(Action::Submit);
    for _ in 0..50 {
        tokio::task::yield_now().await;
        if !server.sent.lock().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(*server.sent.lock().unwrap(), ["and the tests?"]);
    app.save_history_sync();
    assert!(
        !sven_session_store::session_path(id.as_str()).exists(),
        "no file of it here"
    );
}

/// SL-SPEC-012 RST-11 in connected mode: a pane of the restored state that
/// names a conversation of the server shows it, found by reading the list;
/// nothing is attached while its pane is not in use.
#[tokio::test]
async fn restore_brings_back_a_conversation_of_the_server_without_attaching_to_it() {
    use crate::app::restore::WindowsStart;
    use crate::app::window_state::WindowStore;
    let server = Arc::new(StandIn::default());
    let (mut app, _rx) = App::for_testing();
    app.service_conversations =
        Some(Arc::clone(&server) as crate::app::service_conversations::SharedServiceConversations);
    app.screen_text(160, 40);
    app.dispatch_action(Action::SplitStacked);
    let mut state = app.window_state();
    state.tabs[0].panes[1].conversation = Some("0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0".into());
    state.tabs[0].focus = 0;
    app.dispatch_action(Action::OnlyPane);

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".sven")).unwrap();
    let store = WindowStore::locate(dir.path(), None, None).unwrap();
    app.start_windows(WindowsStart {
        store,
        restored: Ok(Some(state)),
        layout: None,
        conversation_asked: false,
        missing: 0,
    })
    .await;
    assert_eq!(app.tab.len(), 2);
    let restored = sven_session_store::SessionId::from_string(
        "0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0".to_string(),
    );
    assert!(
        app.is_server_session(&restored),
        "registered as the server's"
    );
    assert!(
        app.screen_text(160, 40).contains("Pump firmware review"),
        "its pane shows it"
    );
    assert!(
        app.ui
            .toasts
            .iter()
            .all(|t| !t.message.contains("not here any more")),
        "nothing is missing"
    );
    assert!(
        server.attached.lock().unwrap().is_empty(),
        "nothing is attached to restore it"
    );
}
