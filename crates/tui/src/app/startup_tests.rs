// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that answer at once
// while the agent behind them starts, for its clients. If your team needs
// expertise in responsive agent terminals then you can procure our services
// by sending an email to info@swedishembedded.com.
//! SL-SPEC-012 VER-W15, the terminal's half (RSP-11, RSP-12): while the
//! session is built the first frame is drawn, a typed word is drawn, a sent
//! message goes into the agent's channel once and the status line says what
//! it waits for; when the session arrives the line clears and the slash
//! menu follows the servers' prompts. The session's half, with a held tool
//! server, is in `sven-frontend` (`agent/startup_tests.rs`); the full
//! terminal is not driven here, only the `App` that its loop drives.

use std::sync::Arc;

use sven_frontend::agent::AgentRequest;
use sven_mcp_client::{McpManager, McpPromptInfo};
use tokio::sync::mpsc;

use crate::app::view_host::Answer;
use crate::app::App;

const WIDTH: u16 = 140;
const HEIGHT: u16 = 30;

#[tokio::test]
async fn the_first_frame_and_typing_do_not_wait_for_the_session() {
    let (mut app, mut agent) = App::for_testing();
    app.startup.session_pending = true;

    let first = app.screen_text(WIDTH, HEIGHT);
    assert!(
        first.contains("Starting: model and tool servers"),
        "{first}"
    );

    app.inject_input("hello");
    assert!(app.screen_text(WIDTH, HEIGHT).contains("hello"));

    app.submit_the_box();
    // A first message also asks for the conversation's title; only the
    // message itself is counted.
    let mut submits = Vec::new();
    while let Ok(request) = agent.try_recv() {
        match request {
            AgentRequest::Submit { content, .. } => submits.push(content),
            AgentRequest::Resubmit {
                new_user_content, ..
            } => submits.push(new_user_content),
            _ => {}
        }
    }
    assert_eq!(submits, ["hello"], "sent once");
    assert!(
        app.screen_text(WIDTH, HEIGHT)
            .contains("your message waits for the model and tool servers"),
        "the message is shown as waiting"
    );

    let (tx, _rx) = mpsc::channel(1);
    app.session_built(None, &tx);
    assert!(!app.screen_text(WIDTH, HEIGHT).contains("Starting"));
}

#[tokio::test]
async fn the_slash_menu_follows_the_prompts_the_servers_offer() {
    let (mut app, _agent) = App::for_testing();
    app.startup.session_pending = true;
    let (events_tx, events) = mpsc::channel(8);
    let manager = McpManager::new(Default::default(), events_tx, false);
    let (agent_tx, _agent_rx) = mpsc::channel(8);

    app.session_built(Some((Arc::clone(&manager), events)), &agent_tx);
    assert!(app.mcp_manager.is_some());
    assert!(!app.startup.session_pending);

    // The first reading of the servers' prompts arrives as a message.
    let mut answers = app.background.rx.take().expect("the answers");
    let first = answers.recv().await.expect("the prompts of the servers");
    assert!(matches!(first, Answer::McpPrompts(ref p) if p.is_empty()));
    app.receive_background(first);
    assert!(app.prompt_commands.list.is_empty());

    // A server offered a prompt later: the same message carries it.
    let prompt = McpPromptInfo {
        slash_path: "held/review".into(),
        server_name: "held".into(),
        prompt_name: "review".into(),
        description: "Reviews.".into(),
        arguments: Vec::new(),
    };
    app.receive_background(Answer::McpPrompts(vec![prompt]));
    assert_eq!(app.prompt_commands.list.len(), 1);
}
