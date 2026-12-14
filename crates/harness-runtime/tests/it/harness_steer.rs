// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Steering a harness run: what a person sends while the run works reaches
//! the next model turn of an agent step as a user turn labelled `steer`,
//! and an agent step does not end on an answer given before it read it.
//!
//! Swedish Embedded AB implements solutions for correcting an autonomous
//! agent run without stopping it for its clients. If your team needs
//! expertise in supervised agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use crate::common;

use common::{drive, start, turn};
use serde_json::{json, Value};
use sven_harness_runtime::HarnessState;
use sven_hsm::event::InternalEvent;
use sven_hsm::ids::ToolCallId;
use sven_hsm::{Effect, Event, ProposedToolCall, ToolCapability};

const THREAD: &str = "harness.worker";

const HARNESS: &str = r#"
api_version: "2"
name: worker
entry: do
limits: { max_steps: 100, max_model_turns: 20, max_tool_calls: 20 }
steps:
  do:
    agent:
      prompt: "Do the work"
      tools: [read_file]
      then: out
  out:
    return:
      value: "{{ steps.do.value }}"
"#;

fn steer(text: &str) -> Event {
    Event::Internal(InternalEvent::Custom {
        name: sven_vocab::turn::STEER_SIGNAL.into(),
        payload: json!({ "text": text }),
    })
}

fn llm_requests(effects: &[Effect]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|fx| match fx {
            Effect::CallLlm { request } => Some(request.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_steer_sent_while_a_tool_runs_is_the_next_turn_s_user_message() {
    let (mut m, mut ctx, mut state) = start(HARNESS, json!({}));
    let call = ProposedToolCall {
        call_id: ToolCallId::new(),
        name: "read_file".into(),
        args: json!({ "path": "a" }),
        capability: ToolCapability::ReadFile,
    };
    let id = call.call_id;
    let proposed = Event::LlmTurnComplete {
        thread: THREAD.into(),
        text: String::new(),
        tool_calls: vec![call],
    };
    let _ = drive(&mut m, &mut ctx, &mut state, proposed);
    assert!(drive(&mut m, &mut ctx, &mut state, steer("use main, not dev")).is_empty());
    assert!(drive(&mut m, &mut ctx, &mut state, steer(" and keep tests ")).is_empty());
    let fx = drive(
        &mut m,
        &mut ctx,
        &mut state,
        Event::ToolSucceeded {
            call_id: id,
            observation: json!("contents"),
        },
    );
    let requests = llm_requests(&fx);
    assert_eq!(requests.len(), 1, "{fx:?}");
    assert_eq!(
        requests[0]["instruction"],
        "use main, not dev\n\nand keep tests"
    );
    assert_eq!(requests[0]["origin"], "steer");

    // Delivered once: the turn after it carries no steering.
    let call = ProposedToolCall {
        call_id: ToolCallId::new(),
        name: "read_file".into(),
        args: json!({ "path": "b" }),
        capability: ToolCapability::ReadFile,
    };
    let id = call.call_id;
    let proposed = Event::LlmTurnComplete {
        thread: THREAD.into(),
        text: String::new(),
        tool_calls: vec![call],
    };
    let _ = drive(&mut m, &mut ctx, &mut state, proposed);
    let fx = drive(
        &mut m,
        &mut ctx,
        &mut state,
        Event::ToolSucceeded {
            call_id: id,
            observation: json!("more"),
        },
    );
    let next = &llm_requests(&fx)[0];
    assert!(next["origin"].is_null() && next["instruction"].as_str().unwrap_or("").is_empty());
}

#[test]
fn an_answer_given_before_the_steer_was_read_does_not_end_the_step() {
    let (mut m, mut ctx, mut state) = start(HARNESS, json!({}));
    let _ = drive(&mut m, &mut ctx, &mut state, steer("write it in Swedish"));
    let fx = drive(&mut m, &mut ctx, &mut state, turn(THREAD, "done"));
    assert_eq!(state, HarnessState::WaitingForModel);
    let requests = llm_requests(&fx);
    assert_eq!(requests.len(), 1, "{fx:?}");
    assert_eq!(requests[0]["instruction"], "write it in Swedish");
    assert_eq!(requests[0]["origin"], "steer");

    let _ = drive(&mut m, &mut ctx, &mut state, turn(THREAD, "klart"));
    assert_eq!(state, HarnessState::Completed);
}
