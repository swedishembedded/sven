// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 SAV-6): the copy of the conversation's loop is one
//! document computed from the record, so every surface copies the same
//! bytes: the revision's text with each filled input written as its value;
//! nothing is copied for a plan that does not compile or a value the record
//! keeps elsewhere.
//!
//! Swedish Embedded AB implements solutions for handing a proven agent
//! process on as one document anyone can run, for its clients. If your team
//! needs expertise in portable agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use sven_harness_spec::HarnessBundle;
use sven_interaction::{fill_values, loop_yaml, template_fills, Model, Source};
use sven_journal::{Body, Content, Entry, Writer, MAIN_THREAD};
use sven_vocab::loop_plan::ValueSource;

const PLAN: &str = "api_version: \"2\"\nname: copy\nagent: { context: conversation }\nexecution: { limits: { model_turns: 20 } }\ninputs:\n  topic: { type: string, description: \"What to work on\" }\n  count: { type: number, description: \"How many\" }\nworkflow:\n  - { name: one, task: \"Work on {{ inputs.topic }}.\" }\n";

fn entry(seq: u64, body: Body) -> Entry {
    Entry {
        conversation: "c1".into(),
        thread: MAIN_THREAD.into(),
        seq,
        writer: Writer::host("h1"),
        at_ms: seq,
        answer_id: None,
        body,
    }
}

fn revision(seq: u64, text: Option<Content>) -> Entry {
    entry(
        seq,
        Body::LoopRevisionAccepted {
            loop_id: "c1".into(),
            revision: 1,
            digest: "d".into(),
            previous_digest: None,
            by: None,
            operations: Vec::new(),
            bundle: text,
            outline: None,
            source: None,
            source_digest: None,
        },
    )
}

fn filled(seq: u64, field: &str, value: Content) -> Entry {
    entry(
        seq,
        Body::LoopFilled {
            field: field.into(),
            value,
            source: ValueSource::Person,
            found_at: None,
            run: None,
            step: None,
        },
    )
}

fn model(entries: &[Entry]) -> Model {
    let mut model = Model::main(Source::Record);
    model.apply_entries(entries);
    model
}

#[test]
fn the_copy_holds_each_filled_input_as_its_value_and_compiles() {
    let m = model(&[
        revision(1, Some(Content::text(PLAN))),
        filled(2, "topic", Content::text("\"logging\"")),
    ]);
    let text = loop_yaml(m.snapshot()).expect("copies");
    let plan = HarnessBundle {
        document: text,
        ..HarnessBundle::default()
    }
    .compile()
    .expect("compiles")
    .plan;
    let inputs = plan.inputs.unwrap();
    assert_eq!(inputs["topic"].default, Some(serde_json::json!("logging")));
    assert_eq!(
        inputs["count"].default, None,
        "an unfilled field stays declared"
    );
}

#[test]
fn nothing_is_copied_without_a_loop_without_its_text_or_with_a_value_kept_elsewhere() {
    assert!(loop_yaml(model(&[]).snapshot())
        .unwrap_err()
        .contains("no loop"));
    let no_text = model(&[revision(1, None)]);
    assert!(loop_yaml(no_text.snapshot()).unwrap_err().contains("text"));
    let kept = model(&[
        revision(1, Some(Content::text(PLAN))),
        filled(
            2,
            "topic",
            Content::Stored {
                digest: "a".repeat(64),
                bytes: 9,
            },
        ),
    ]);
    assert!(loop_yaml(kept.snapshot()).unwrap_err().contains("topic"));
    // A template is checked against every value, so a value the record
    // keeps elsewhere is a refusal, not a field the check leaves out.
    assert!(fill_values(kept.snapshot()).contains_key("topic"));
    assert!(template_fills(kept.snapshot())
        .unwrap_err()
        .contains("topic"));
    let broken = model(&[revision(1, Some(Content::text("name: x\nworkflow: []\n")))]);
    assert!(loop_yaml(broken.snapshot()).is_err());
}
