// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a harness run given a journal records its run, step, attempt and
//! end, and its kernel session's messages, by the time `execute` returns.
//!
//! Swedish Embedded AB implements solutions for keeping one durable record of
//! an agent conversation that every view is rebuilt from, for its clients. If
//! your team needs expertise in event-sourced agent records then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::sync::Arc;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::journal::{chat, read, ChatItem, Content, Journal, Role, Writer, MAIN_THREAD};
use sven_sdk::{Engine, RunConclusion, RunOptions};

const GREET: &str = r#"
api_version: "2"
name: greet
inputs:
  topic: string
execution: { limits: { model_turns: 4 } }
workflow:
  - name: ask
    model_only: true
    task: "Name one word about {{ inputs.topic }}."
outputs:
  word: { type: string, value: "{{ tasks.ask.output }}" }
"#;

#[tokio::test]
async fn a_journaled_run_records_its_run_its_steps_and_its_messages() {
    let provider = Arc::new(ScriptedMockProvider::new(vec![vec![
        ResponseEvent::TextDelta("resilience".into()),
        ResponseEvent::Done,
    ]]));
    let engine = Engine::builder()
        .model_provider(provider as Arc<_>)
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();

    let mut run = engine
        .load_harness_from_str(GREET)
        .unwrap()
        .start(json!({"topic": "reliability"}))
        .unwrap()
        .with_journal(journal);
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);

    let entries = read(dir.path(), "conv").unwrap();
    let kinds: Vec<&str> = entries.iter().map(|e| e.body.kind()).collect();
    let first = |kind: &str| kinds.iter().position(|k| *k == kind);
    let (started, step, ended) = (
        first("run_started").expect("the run's start"),
        first("step_started").expect("a step's start"),
        first("run_ended").expect("the run's end"),
    );
    assert!(started < step && step < ended, "in order: {kinds:?}");
    assert!(kinds.contains(&"attempt_ended"), "{kinds:?}");
    assert!(
        chat(&entries, MAIN_THREAD).iter().any(|item| matches!(item,
            ChatItem::Message { role: Role::Assistant, content: Content::Inline { text }, .. }
                if text == "resilience")),
        "the step's reply is in the chat: {kinds:?}"
    );
}
