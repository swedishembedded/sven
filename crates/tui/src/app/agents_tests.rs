// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the session's subagents after the agents panel (SL-SPEC-012
//! AGT-1 to AGT-4, VER-W11): the chat's title says how many run, `Ctrl+w a`
//! opens the work view, the work view lists them and opens an agent's own
//! session, and a task's row in the chat shows its agent's tokens.
//!
//! Swedish Embedded AB implements solutions for supervising parallel
//! autonomous agents for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use sven_machines::AgentEvent;
use sven_vocab::SubagentUpdate;

use crate::app::App;
use crate::keys::Action;

async fn spawn(app: &mut App, handle: &str, description: &str) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(
        sid,
        AgentEvent::SubagentStarted {
            call_id: format!("call-{handle}"),
            handle_id: handle.into(),
            description: description.into(),
            prompt: format!("please {description}"),
            workdir: None,
        },
    )
    .await;
}

async fn update(app: &mut App, handle: &str, update: SubagentUpdate) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(
        sid,
        AgentEvent::SubagentEvent {
            call_id: format!("call-{handle}"),
            handle_id: handle.into(),
            update,
        },
    )
    .await;
}

async fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, mods)))
        .await;
}

/// AGT-1, AGT-3, AGT-4, AGT-2: with two agents running there is no panel
/// under the chat and the chat's title says "2 agents"; `Ctrl+w a` opens
/// the work view, which lists them, and Enter on one shows its session.
#[tokio::test]
async fn the_agents_are_named_in_the_title_and_opened_from_the_work_view() {
    let (mut app, _rx) = App::for_testing();
    spawn(&mut app, "buf_1", "review token validation").await;
    spawn(&mut app, "buf_2", "run the unit tests").await;
    let screen = app.screen_text(120, 30);
    assert!(screen.contains("Chat · 2 agents"), "{screen}");
    assert!(
        !screen.contains("Agents ·"),
        "no panel under the chat:\n{screen}"
    );

    key(&mut app, KeyCode::Char('w'), KeyModifiers::CONTROL).await;
    key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE).await;
    assert_eq!(
        app.focused_view_name(),
        "work",
        "Ctrl+w a opens the work view"
    );
    let screen = app.screen_text(120, 30);
    assert!(screen.contains("agent review token validation"), "{screen}");

    let parent = app.sessions.active_id.clone();
    // The agents are the work view's rows; the first is selected.
    app.view_action(Action::WorkOpenAgent).await;
    assert_ne!(
        app.sessions.active_id, parent,
        "the agent's own session shows"
    );
    assert!(app.chat_has_focus(), "in the chat");
    assert!(
        app.sessions
            .get(&app.sessions.active_id)
            .is_some_and(|e| e.parent_id.as_ref() == Some(&parent)),
        "a child of the session"
    );
}

/// A task's row in the chat shows how many tokens its agent used.
#[tokio::test]
async fn the_task_row_in_the_chat_shows_its_agent_s_tokens() {
    let (mut app, _rx) = App::for_testing();
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(
        sid.clone(),
        AgentEvent::ToolCallStarted(sven_vocab::ToolCall {
            id: "call-buf_1".into(),
            name: "task".into(),
            args: serde_json::json!({ "prompt": "run the unit tests" }),
        }),
    )
    .await;
    spawn(&mut app, "buf_1", "run the unit tests").await;
    update(
        &mut app,
        "buf_1",
        SubagentUpdate::TokensUsed {
            input_tokens: 12_000,
            output_tokens: 300,
        },
    )
    .await;
    app.build_display_from_segments();
    let row = app
        .chat
        .lines
        .iter()
        .map(|l| l.to_string())
        .find(|l| l.contains("task"))
        .expect("the task row");
    assert!(row.contains("12.3k tok"), "{row}");
}
