// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Pane facts that a fixture cannot pin: they depend on what the surface
//! knows, not on the journal (SL-SPEC-014 17.5).

use sven_interaction::actions::Capabilities;
use sven_interaction::{loop_pane, Model, Source};

/// A surface that knows the conversation holds a loop, and has not read its
/// journal yet, shows "Loading the plan", not nothing; once the journal is
/// read it shows no pane for a conversation without a plan.
#[test]
fn a_pane_says_it_is_loading_until_the_journal_is_read() {
    let mut model = Model::main(Source::Record);
    assert!(loop_pane(model.snapshot(), Capabilities::all()).is_none());
    model.loading(true);
    let pane = loop_pane(model.snapshot(), Capabilities::all()).expect("a loading pane");
    assert!(pane.header.loading);
    assert_eq!(pane.header.caption, "Loading the plan");
    assert!(!pane.header.main.available);
    assert!(pane.rows.is_empty());
    model.loading(false);
    assert!(loop_pane(model.snapshot(), Capabilities::all()).is_none());
}

/// Spec (SL-SPEC-014 STR-6): a running step offers a message to its agent
/// only where the host takes steering; elsewhere the action says why not.
#[test]
fn a_running_step_offers_a_message_only_where_the_host_takes_steering() {
    use sven_interaction::actions::Action;
    use sven_journal::{Entry, Writer, MAIN_THREAD};
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../fixtures/loop-running-for-each.json"
    ))
    .unwrap();
    let mut model = Model::main(Source::Record);
    for step in fixture["steps"].as_array().unwrap() {
        let entries: Vec<Entry> = step["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                let seq = e["seq"].as_u64().unwrap();
                Entry {
                    conversation: "c1".into(),
                    thread: e["thread"].as_str().unwrap_or(MAIN_THREAD).into(),
                    seq,
                    writer: Writer::host("h1"),
                    at_ms: 1_766_000_000_000 + seq,
                    answer_id: e["answer"].as_str().map(str::to_string),
                    body: serde_json::from_value(e["body"].clone()).unwrap(),
                }
            })
            .collect();
        model.apply_entries(&entries);
    }
    let steer = |caps: Capabilities| {
        let pane = loop_pane(model.snapshot(), caps).expect("a pane");
        let running = pane
            .rows
            .iter()
            .flat_map(|r| std::iter::once(r).chain(r.body.iter()))
            .find(|r| r.actions.iter().any(|a| a.action == Action::Steer))
            .expect("a row with a step to message")
            .clone();
        running
            .actions
            .into_iter()
            .find(|a| a.action == Action::Steer)
            .unwrap()
    };
    assert!(steer(Capabilities::all()).available);
    let without = steer(Capabilities {
        steer: false,
        ..Capabilities::all()
    });
    assert!(!without.available);
    assert!(without.reason.is_some());
}
