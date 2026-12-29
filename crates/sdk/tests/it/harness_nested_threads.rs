// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 NST-1 to NST-4, work package 14): the turns of a step
//! whose agent has a context of its own are written to a thread of their own
//! in the run's journal, opened by one `thread_opened` entry. The thread
//! `main` holds none of them, and the run's own entries stay where the run
//! writes.
//!
//! Swedish Embedded AB implements solutions for keeping the work of separate
//! agents findable inside one durable record, for its clients. If your team
//! needs expertise in agent work records then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::Arc;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::CallbackProvider;
use sven_sdk::journal::{
    is_conversation_id, read, Body, Entry, Journal, Role, ThreadWhat, Writer, MAIN_THREAD,
};
use sven_sdk::{Engine, RunConclusion, RunOptions};

const ONE_STEP: &str = r#"
api_version: "2"
name: one
inputs: {}
execution: { limits: { model_turns: 8 } }
workflow:
  - name: work
    task: "Do the work."
"#;

const TWO_ITEMS: &str = r#"
api_version: "2"
name: each
inputs: { modules: json }
execution: { limits: { model_turns: 20 } }
workflow:
  - name: each
    for_each: { source: { input: modules }, id: name, max_items: 10 }
    task: "Work on {{ item.name }}."
success:
  work_items: { all_completed: true }
"#;

/// Runs `harness` with a model that answers `separate agent: done`, and the
/// entries the run wrote.
async fn run(harness: &str, inputs: serde_json::Value) -> Vec<Entry> {
    let engine = Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(|_| {
            vec![
                ResponseEvent::TextDelta("separate agent: done".into()),
                ResponseEvent::Done,
            ]
        })) as Arc<_>)
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();
    let mut run = engine
        .load_harness_from_str(harness)
        .unwrap()
        .start(inputs)
        .unwrap()
        .with_journal(journal);
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    read(dir.path(), "conv").unwrap()
}

fn opened(entries: &[Entry]) -> Vec<(&Entry, &Body)> {
    entries
        .iter()
        .filter(|e| matches!(e.body, Body::ThreadOpened { .. }))
        .map(|e| (e, &e.body))
        .collect()
}

fn says_done(e: &Entry) -> bool {
    matches!(&e.body, Body::Message { role: Role::Assistant, content, .. }
        if format!("{content:?}").contains("separate agent: done"))
}

#[tokio::test]
async fn the_turns_of_a_step_with_its_own_context_are_a_thread_of_that_step() {
    let entries = run(ONE_STEP, json!({})).await;

    let opened = opened(&entries);
    assert_eq!(opened.len(), 1, "one step execution, one thread");
    let (
        entry,
        Body::ThreadOpened {
            thread,
            parent,
            what,
            run,
            step,
            item,
            ..
        },
    ) = opened[0]
    else {
        unreachable!()
    };
    assert_eq!((parent.as_str(), *what), (MAIN_THREAD, ThreadWhat::Step));
    assert_eq!((step.as_deref(), item.as_deref()), (Some("work"), None));
    assert!(run.is_some());
    assert!(
        is_conversation_id(thread),
        "a name that can be a directory: {thread}"
    );
    assert_eq!(&entry.thread, thread, "the entry is the thread's first");

    let on_thread: Vec<&Entry> = entries.iter().filter(|e| &e.thread == thread).collect();
    assert!(
        on_thread.iter().any(|e| says_done(e)),
        "the agent's reply is on its thread"
    );
    assert!(
        entries
            .iter()
            .filter(|e| e.thread == MAIN_THREAD)
            .all(|e| !says_done(e)),
        "the thread main holds no entry of the separate agent"
    );
    let main_kinds: Vec<&str> = entries
        .iter()
        .filter(|e| e.thread == MAIN_THREAD)
        .map(|e| e.body.kind())
        .collect();
    for kind in ["run_started", "step_started", "attempt_ended", "run_ended"] {
        assert!(
            main_kinds.contains(&kind),
            "the run's own entry {kind} stays on main: {main_kinds:?}"
        );
    }
}

#[tokio::test]
async fn each_item_of_an_own_body_has_a_thread_of_its_own() {
    let entries = run(
        TWO_ITEMS,
        json!({"modules": [{"name": "a"}, {"name": "b"}]}),
    )
    .await;

    let mut items: Vec<(String, String)> = opened(&entries)
        .into_iter()
        .filter_map(|(_, body)| match body {
            Body::ThreadOpened {
                thread,
                item: Some(item),
                what: ThreadWhat::Step,
                ..
            } => Some((item.clone(), thread.clone())),
            _ => None,
        })
        .collect();
    items.sort();
    let names: Vec<&str> = items.iter().map(|(item, _)| item.as_str()).collect();
    assert_eq!(names, ["a", "b"], "one thread for each item");
    assert_ne!(items[0].1, items[1].1, "the threads are told apart by name");
    for (item, thread) in &items {
        let own: Vec<&Entry> = entries.iter().filter(|e| &e.thread == thread).collect();
        assert_eq!(
            own.iter().filter(|e| says_done(e)).count(),
            1,
            "item {item}: its turns are on its own thread"
        );
    }
    assert!(
        entries
            .iter()
            .filter(|e| e.thread == MAIN_THREAD)
            .all(|e| !says_done(e)),
        "the thread main holds no entry of the separate agent"
    );
}
