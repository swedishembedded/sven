// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a host steers a running harness through `HarnessRun::steering`.
//! What it sends reaches the agent step's next model turn as the person's
//! message, an agent that answered before reading it is asked again, and
//! the steer is an input event of the run: its recording replays to the
//! same verdict without a model.
//!
//! Swedish Embedded AB implements solutions for correcting an autonomous
//! agent run without stopping it for its clients. If your team needs
//! expertise in supervised agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use serde_json::json;
use sven_model::{MessageContent, ResponseEvent, Role};
use sven_model_mock::{CallbackProvider, FailingMockProvider};
use sven_sdk::{Engine, RunOptions};

const DOC: &str = r#"
api_version: "2"
name: write
execution: { limits: { model_turns: 4 } }
workflow:
  - name: write
    task: "Write a greeting."
outputs:
  text: { type: string, value: "{{ tasks.write.output }}" }
"#;

#[tokio::test]
async fn a_steer_reaches_the_running_agent_and_replays_from_its_recording() {
    let steering: Arc<Mutex<Option<sven_sdk::HarnessSteering>>> = Arc::default();
    let users: Arc<Mutex<Vec<String>>> = Arc::default();
    let (slot, seen) = (Arc::clone(&steering), Arc::clone(&users));
    let provider = CallbackProvider::new(move |request| {
        let texts: Vec<String> = request
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .filter_map(|m| match &m.content {
                MessageContent::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let first = seen.lock().unwrap().is_empty();
        *seen.lock().unwrap() = texts;
        let answer = if first {
            // The person corrects the agent while it writes.
            let steering = slot.lock().unwrap().clone().expect("a steering handle");
            assert!(steering.steer("in Swedish, please"));
            "Hello"
        } else {
            "Hej"
        };
        vec![ResponseEvent::TextDelta(answer.into()), ResponseEvent::Done]
    });
    let engine = Engine::builder()
        .model_provider(Arc::new(provider) as Arc<_>)
        .build()
        .unwrap();
    let harness = engine.load_harness_from_str(DOC).unwrap();
    let mut run = harness.start(json!({})).unwrap().with_recording();
    *steering.lock().unwrap() = Some(run.steering());
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert!(
        matches!(&outcome.result, Some(Ok(v)) if v["text"] == "Hej"),
        "{:?}",
        outcome.result
    );
    assert_eq!(
        users.lock().unwrap().last().map(String::as_str),
        Some("in Swedish, please"),
        "the steer is the last user message the agent read"
    );

    let recording = run.recording().unwrap();
    let replay = Engine::builder()
        .model_provider(Arc::new(FailingMockProvider::new("replay must not ask")) as Arc<_>)
        .build()
        .unwrap()
        .load_harness_from_str(DOC)
        .unwrap()
        .replay(&recording)
        .unwrap();
    assert_eq!(replay.state, "Completed");
    assert_eq!(replay.trace, outcome.trace);
}

#[tokio::test]
async fn a_run_that_is_not_executing_takes_no_steer() {
    let engine = Engine::builder()
        .model_provider(Arc::new(FailingMockProvider::new("unused")) as Arc<_>)
        .build()
        .unwrap();
    let run = engine
        .load_harness_from_str(DOC)
        .unwrap()
        .start(json!({}))
        .unwrap();
    assert!(!run.steering().steer("too early"));
}
