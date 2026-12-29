// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 UNB-3, 8.4): a person stops the step that runs. The turn
//! in flight ends, the step is Blocked with the reason "stopped by you", and
//! the loop rests as for any Blocked step: Try again goes on. It is not a
//! pause. Driven like `loop_conversation`.
//!
//! Swedish Embedded AB implements solutions for letting a person stop an
//! agent at the step it is working on and decide what happens next, for its
//! clients. If your team needs expertise in human oversight of agent
//! workflows then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::json;
use sven_harness_runtime::{resolve_payload, HarnessState};
use sven_vocab::loop_calls::LOOP_STOP_SIGNAL;
use sven_vocab::Resolution;

use crate::loop_conversation::{
    call_of, command_line, command_result, done, ended, signal, turn, walk_to_first_test, Run,
};

#[test]
fn a_stop_while_a_turn_runs_blocks_the_step_as_stopped_by_you_and_try_again_goes_on() {
    let mut run = Run::begin();
    let fx = run
        .send(signal(LOOP_STOP_SIGNAL, json!({})))
        .effects
        .clone();
    assert!(
        fx.is_empty(),
        "the host ends the turn; the machine sends nothing: {fx:?}"
    );
    assert_eq!(run.state, HarnessState::WaitingForModel);
    // The aborted turn ends. Its words, and a report the model made in the
    // same breath, decide nothing: no verdict turn follows.
    let fx = run
        .send(ended(
            "partway",
            true,
            vec![done("finished before the stop")],
        ))
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked, "rests, is not paused");
    let blocked = &run.run_state()["blocked"];
    assert_eq!(blocked["task"], "list");
    assert_eq!(blocked["reason"], "stopped by you");
    assert!(run.run_state().get("pausing").is_none());

    // Try again is a new attempt of the same step, as for any Blocked step.
    run.send(signal(
        sven_vocab::RESOLVE_SIGNAL,
        resolve_payload("list", Resolution::Redo, Some("alice")),
    ));
    assert_eq!(run.only_ask(), turn("step", "list", None));
    assert_eq!(run.request()["loop_turn"]["attempt"], 2);
    assert_eq!(run.state, HarnessState::WaitingForModel);
}

#[test]
fn a_stop_is_one_effect_and_a_turn_that_failed_after_it_is_still_stopped_by_you() {
    let mut run = Run::begin();
    run.send(signal(LOOP_STOP_SIGNAL, json!({})));
    run.send(signal(LOOP_STOP_SIGNAL, json!({})));
    run.send(sven_hsm::Event::LlmFailed {
        error: "the request was cut".into(),
    });
    assert_eq!(run.state, HarnessState::Blocked);
    assert_eq!(run.run_state()["blocked"]["reason"], "stopped by you");
    // Stopping a step that already rests Blocked changes nothing.
    let fx = run
        .send(signal(LOOP_STOP_SIGNAL, json!({})))
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
}

#[test]
fn a_stop_while_a_command_runs_changes_nothing() {
    let mut run = Run::begin();
    let test = walk_to_first_test(&mut run);
    let fx = run
        .send(signal(LOOP_STOP_SIGNAL, json!({})))
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::WaitingForTool);
    run.send(command_result(call_of(&test), 0));
    assert!(command_line(&run.only_ask()).starts_with("git commit"));
}
