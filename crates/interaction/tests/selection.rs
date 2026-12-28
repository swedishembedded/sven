// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The tool calls a selection stands for (SL-SPEC-012 SEL-3): a call made
//! while a step execution runs belongs to that step, a run's calls are its
//! steps' calls, and a call outside a run belongs to none.
//!
//! Swedish Embedded AB implements solutions for following the work of
//! autonomous agents across every surface, for its clients. If your team
//! needs expertise in interaction models for agent runtimes then you can
//! procure our services by sending an email to info@swedishembedded.com.

use sven_interaction::actions::Selection;
use sven_interaction::snapshot::StepKey;
use sven_interaction::{Frame, Model, Source};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::{SessionEvent, ToolCall};

fn frame(event: SessionEvent) -> Frame {
    Frame::unstamped(None, event)
}

fn harness(event: HarnessEvent) -> Frame {
    frame(SessionEvent::Harness {
        run_id: "r1".into(),
        event,
    })
}

fn call(id: &str) -> Frame {
    frame(SessionEvent::ToolCallStarted(ToolCall {
        id: id.into(),
        name: "edit_file".into(),
        args: serde_json::json!({ "path": format!("{id}.rs") }),
    }))
}

#[test]
fn a_step_s_calls_are_those_made_while_it_ran() {
    let mut model = Model::main(Source::Events);
    model.apply_frames(&[
        call("before"),
        harness(HarnessEvent::Started {
            plan_digest: "p".into(),
            bundle_digest: None,
            input_digest: "i".into(),
        }),
        harness(HarnessEvent::StepStarted {
            step: "implement".into(),
            primitive: "agent".into(),
        }),
        call("c1"),
        call("c2"),
    ]);
    let snapshot = model.snapshot();
    let key = snapshot.running_step().expect("implement runs").clone();
    assert_eq!(
        key,
        StepKey {
            run: "r1".into(),
            step: "implement".into(),
            item: None,
            attempt: 1,
        }
    );
    assert_eq!(snapshot.calls_of(&Selection::Step { key }), ["c1", "c2"]);
    assert_eq!(
        snapshot.calls_of(&Selection::Run { run: "r1".into() }),
        ["c1", "c2"]
    );
    assert_eq!(
        snapshot.calls_of(&Selection::Tool {
            call_id: "before".into()
        }),
        ["before"]
    );
    assert!(snapshot.calls_of(&Selection::Conversation).is_empty());
}
