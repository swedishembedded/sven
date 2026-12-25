// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 TUI-8, TUI-11: a tool result that names typed objects shows
//! them as cards under the tool's row, and opening the row shows each card
//! in full.

use sven_machines::AgentEvent;
use sven_vocab::{EntityField, EntityRef, ResultRecord, ToolCall};

use crate::app::chat_state::ChatFocus;
use crate::app::App;

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

#[tokio::test]
async fn a_result_s_objects_are_cards_under_its_tool() {
    let (mut app, _rx) = App::for_testing();
    event(&mut app, AgentEvent::UserMessage("which loops?".into())).await;
    event(
        &mut app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: "c1".into(),
            name: "loops".into(),
            args: serde_json::json!({}),
        }),
    )
    .await;
    let record = ResultRecord {
        entities: vec![EntityRef {
            kind: "loop".into(),
            id: "l1".into(),
            title: "Code review".into(),
            summary: "6 steps".into(),
            state: "ready".into(),
            label: String::new(),
            fields: vec![EntityField {
                label: "owner".into(),
                value: "platform".into(),
            }],
            actions: vec!["open".into()],
            link: Some("https://example.test/loops/l1".into()),
        }],
        ..ResultRecord::default()
    };
    event(
        &mut app,
        AgentEvent::ResultShown {
            call_id: "c1".into(),
            is_error: false,
            shown: "1 found".into(),
            raw: None,
            record: Some(Box::new(record)),
        },
    )
    .await;
    event(
        &mut app,
        AgentEvent::ToolCallFinished {
            call_id: "c1".into(),
            tool_name: "loops".into(),
            output: "1 found".into(),
            is_error: false,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
    app.build_display_from_segments();
    let drawn: Vec<String> = app.chat.lines.iter().map(ToString::to_string).collect();
    let card = drawn
        .iter()
        .find(|l| l.contains("Code review"))
        .unwrap_or_else(|| panic!("no card in {drawn:#?}"));
    assert!(
        card.contains("loop") && card.contains("6 steps") && card.contains("ready"),
        "{card}"
    );

    let tool = app
        .chat
        .segments()
        .iter()
        .position(|s| matches!(s, crate::chat::segment::ChatSegment::Message(m) if matches!(m.content, sven_model::MessageContent::ToolCall { .. })))
        .expect("the tool's segment");
    app.chat.focus = Some(ChatFocus::Segment(tool));
    app.open_chat_item();
    let opened: String = app
        .ui
        .inspector
        .as_ref()
        .expect("the tool opens")
        .pager
        .cloned_lines()
        .iter()
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(opened.contains("owner: platform"), "{opened}");
    assert!(
        opened.contains("link: https://example.test/loops/l1"),
        "{opened}"
    );
}
