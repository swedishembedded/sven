// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 sections 8 to 13, 32): a plan with `context:
//! conversation` takes its message turns on the conversation's agent, is
//! decided by the model's verdict or by its checks, and rests Blocked where
//! a run of its own would fail. Driven at the kernel boundary: a loop turn is
//! the `CallLlm` effect on the conversation's thread, and the host's answer
//! to it is the turn's end with the loop calls the model made.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use crate::common;
use sven_hsm::Machine;

use serde_json::{json, Value};
use sven_harness_runtime::{resolve_payload, HarnessMachine, HarnessState, RUN_STATE_FACT};
use sven_hsm::{Context, Effect, Event, ToolCallId};
use sven_vocab::loop_calls::{
    AnswerStatus, Fill, LoopCall, TurnEnd, Verdict, CONVERSATION_THREAD, LOOP_PAUSE_SIGNAL,
    LOOP_RESUME_SIGNAL, LOOP_TURN_SIGNAL,
};
use sven_vocab::loop_plan::ValueSource;
use sven_vocab::Resolution;

/// The plan of SL-SPEC-014 section 8.2: list the files, check for missed
/// ones, then for each file refactor, test, commit; last, the integration.
pub(crate) const PLAN: &str = r#"
api_version: "2"
name: refactor-each-file
agent: { context: conversation }
execution: { limits: { steps: 400, model_turns: 100, tool_calls: 100 } }
inputs:
  instruction: { type: string, default: "use the new logger" }
  test_command: { type: string, default: "cargo test" }
  integration_command: { type: string, default: "cargo test --all" }
variables:
  files: { type: json, description: "Paths to refactor, as a JSON array" }
workflow:
  - name: list
    description: List the files
    task: "List every file that uses the old logger. Set the field `files`."
    vars: { files: required }
  - name: recheck
    description: Check for missed files
    task: "Search again in another way. Add each missed file to `files`."
    vars: { files: write }
  - name: each
    description: Refactor each file
    for_each: { source: { variable: files } }
    do:
      - name: refactor
        task: "Apply this instruction to {{ item }}: {{ inputs.instruction }}"
      - name: test
        command: "{{ inputs.test_command }}"
        repair: { attempts: 2 }
      - name: commit
        command: [git, commit, -am, "refactor {{ item }}"]
  - name: integrate
    description: Validate the whole system
    command: "{{ inputs.integration_command }}"
    repair: { attempts: 2 }
"#;

/// One thing the machine asked the world for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Ask {
    /// A turn of the conversation's agent: the prompt kind and the step.
    Turn {
        kind: String,
        step: String,
        item: Option<String>,
    },
    /// A command through the gate tool: its call id and what it runs.
    Command { call: ToolCallId, line: String },
}

/// The inputs a host gives a run: the document's defaults applied.
pub(crate) fn inputs() -> Value {
    json!({
        "instruction": "use the new logger",
        "test_command": "cargo test",
        "integration_command": "cargo test --all",
    })
}

pub(crate) struct Run {
    pub(crate) m: HarnessMachine,
    pub(crate) ctx: Context,
    pub(crate) state: HarnessState,
    pub(crate) effects: Vec<Effect>,
}

impl Run {
    pub(crate) fn begin() -> Self {
        Self::begin_with(PLAN, inputs())
    }

    pub(crate) fn begin_with(yaml: &str, inputs: Value) -> Self {
        let mut m = HarnessMachine::new(common::data(yaml, inputs).expect("valid plan"));
        let mut ctx = Context::new();
        let mut state = m.initial();
        let effects = common::drive(&mut m, &mut ctx, &mut state, Event::user_message("start"));
        Self {
            m,
            ctx,
            state,
            effects,
        }
    }

    pub(crate) fn send(&mut self, event: Event) -> &Self {
        self.effects = common::drive(&mut self.m, &mut self.ctx, &mut self.state, event);
        self
    }

    pub(crate) fn asks(&self) -> Vec<Ask> {
        self.effects
            .iter()
            .filter_map(|fx| match fx {
                Effect::CallLlm { request } => {
                    assert_eq!(request["thread"], CONVERSATION_THREAD, "{request}");
                    let turn = &request["loop_turn"];
                    Some(Ask::Turn {
                        kind: turn["prompt"].as_str()?.to_string(),
                        step: turn["step"].as_str()?.to_string(),
                        item: turn["item"].as_str().map(str::to_string),
                    })
                }
                Effect::CallTool { call_id, args, .. } => Some(Ask::Command {
                    call: *call_id,
                    line: args["steps"][0]["argv"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default(),
                }),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn only_ask(&self) -> Ask {
        let asks = self.asks();
        assert_eq!(asks.len(), 1, "one ask expected: {:?}", self.effects);
        asks.into_iter().next().unwrap()
    }

    pub(crate) fn request(&self) -> Value {
        self.effects
            .iter()
            .find_map(|fx| match fx {
                Effect::CallLlm { request } => Some(request.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("a turn request in {:?}", self.effects))
    }

    pub(crate) fn run_state(&self) -> Value {
        self.ctx.fact(RUN_STATE_FACT).cloned().expect("run state")
    }
}

pub(crate) fn done(evidence: &str) -> LoopCall {
    LoopCall::Report {
        verdict: Verdict {
            status: AnswerStatus::Done,
            evidence: evidence.into(),
            obstacle: String::new(),
            needs: Vec::new(),
        },
    }
}

pub(crate) fn blocked(obstacle: &str) -> LoopCall {
    LoopCall::Report {
        verdict: Verdict {
            status: AnswerStatus::Blocked,
            evidence: String::new(),
            obstacle: obstacle.into(),
            needs: Vec::new(),
        },
    }
}

pub(crate) fn fill(name: &str, value: Value) -> LoopCall {
    LoopCall::Fill {
        fill: Fill {
            name: name.into(),
            value,
            source: ValueSource::Model,
            found_at: Some("grep".into()),
        },
    }
}

pub(crate) fn ended(text: &str, acted: bool, calls: Vec<LoopCall>) -> Event {
    Event::Internal(sven_hsm::event::InternalEvent::Custom {
        name: LOOP_TURN_SIGNAL.into(),
        payload: serde_json::to_value(TurnEnd {
            text: text.into(),
            stop: "concluded".into(),
            acted,
            calls,
        })
        .unwrap(),
    })
}

pub(crate) fn command_result(call: ToolCallId, exit_code: i64) -> Event {
    Event::ToolSucceeded {
        call_id: call,
        observation: json!({
            "exit_code": exit_code, "timed_out": false, "error": null,
            "stdout": "", "stderr": if exit_code == 0 { "" } else { "1 test failed" },
            "duration_ms": 5,
        })
        .to_string()
        .into(),
    }
}

pub(crate) fn signal(name: &str, payload: Value) -> Event {
    Event::Internal(sven_hsm::event::InternalEvent::Custom {
        name: name.into(),
        payload,
    })
}

pub(crate) fn turn(kind: &str, step: &str, item: Option<&str>) -> Ask {
    Ask::Turn {
        kind: kind.into(),
        step: step.into(),
        item: item.map(str::to_string),
    }
}

pub(crate) fn command_line(ask: &Ask) -> &str {
    match ask {
        Ask::Command { line, .. } => line,
        other => panic!("a command, not {other:?}"),
    }
}

pub(crate) fn call_of(ask: &Ask) -> ToolCallId {
    match ask {
        Ask::Command { call, .. } => *call,
        other => panic!("a command, not {other:?}"),
    }
}

/// Runs the plan to its end on three files, answering each ask; returns what
/// it asked, in order.
pub(crate) fn walk_three_files(run: &mut Run) -> Vec<String> {
    let mut seen = Vec::new();
    // list: the model fills the field and reports done in one turn.
    assert_eq!(run.only_ask(), turn("step", "list", None));
    seen.push("list".to_string());
    run.send(ended(
        "listed",
        true,
        vec![
            fill("files", json!(["a.rs", "b.rs", "c.rs"])),
            done("three files"),
        ],
    ));
    assert_eq!(run.only_ask(), turn("step", "recheck", None));
    seen.push("recheck".to_string());
    run.send(ended(
        "nothing missed",
        true,
        vec![done("no other file matches")],
    ));
    for file in ["a.rs", "b.rs", "c.rs"] {
        assert_eq!(run.only_ask(), turn("step", "refactor", Some(file)));
        seen.push(format!("refactor {file}"));
        run.send(ended(
            "refactored",
            true,
            vec![done("the file uses the new logger")],
        ));
        let test = run.only_ask();
        assert_eq!(
            command_line(&test).trim_end(),
            "bash -eo pipefail -c cargo test"
        );
        seen.push(format!("test {file}"));
        run.send(command_result(call_of(&test), 0));
        let commit = run.only_ask();
        assert_eq!(
            command_line(&commit),
            format!("git commit -am refactor {file}")
        );
        seen.push(format!("commit {file}"));
        run.send(command_result(call_of(&commit), 0));
    }
    let integrate = run.only_ask();
    assert_eq!(
        command_line(&integrate),
        "bash -eo pipefail -c cargo test --all"
    );
    seen.push("integrate".to_string());
    run.send(command_result(call_of(&integrate), 0));
    seen
}

#[test]
fn the_plan_of_section_8_2_runs_to_its_end_each_file_tested_and_committed_before_the_next() {
    let mut run = Run::begin();
    let seen = walk_three_files(&mut run);
    assert_eq!(
        seen,
        [
            "list",
            "recheck",
            "refactor a.rs",
            "test a.rs",
            "commit a.rs",
            "refactor b.rs",
            "test b.rs",
            "commit b.rs",
            "refactor c.rs",
            "test c.rs",
            "commit c.rs",
            "integrate"
        ]
    );
    assert_eq!(run.state, HarnessState::Completed);
    assert_eq!(run.m.outcome().expect("outcome")["status"], "completed");
}

#[test]
fn a_loop_prompt_carries_the_step_s_text_and_the_way_to_report() {
    let run = Run::begin();
    let request = run.request();
    let text = request["instruction"].as_str().unwrap();
    assert!(
        text.contains("List every file that uses the old logger"),
        "{text}"
    );
    assert!(
        text.contains("loop"),
        "the prompt names the loop call: {text}"
    );
    assert_eq!(request["loop_turn"]["attempt"], 1);
    assert_eq!(request["loop_turn"]["turn"], 1);
}

#[test]
fn a_failing_test_command_earns_a_repair_turn_and_then_blocks_after_the_repairs() {
    let mut run = Run::begin();
    let _ = walk_to_first_test(&mut run);
    let mut test = run.asks().remove(0);
    for _ in 1..=2 {
        run.send(command_result(call_of(&test), 1));
        assert_eq!(run.only_ask(), turn("repair", "test", Some("a.rs")),);
        let text = run.request()["instruction"].as_str().unwrap().to_string();
        assert!(
            text.contains("1 test failed"),
            "the failure is in the repair prompt: {text}"
        );
        run.send(ended("fixed it", true, vec![]));
        test = run.only_ask();
        assert!(command_line(&test).contains("cargo test"));
    }
    let fx = run.send(command_result(call_of(&test), 1)).effects.clone();
    assert!(
        fx.iter()
            .all(|e| !matches!(e, Effect::CallLlm { .. } | Effect::CallTool { .. })),
        "{fx:?}"
    );
    assert_eq!(run.state, HarnessState::Blocked, "rests, not failed");
    assert!(run.m.outcome().is_none());
    let blocked = &run.run_state()["blocked"];
    assert_eq!(blocked["task"], "test");
    assert!(
        blocked["reason"].as_str().unwrap().contains("test"),
        "{blocked}"
    );
}

pub(crate) fn walk_to_first_test(run: &mut Run) -> Ask {
    assert_eq!(run.only_ask(), turn("step", "list", None));
    run.send(ended(
        "listed",
        true,
        vec![fill("files", json!(["a.rs"])), done("one file")],
    ));
    run.send(ended("none", true, vec![done("no other file")]));
    run.send(ended("done", true, vec![done("uses the new logger")]));
    let test = run.only_ask();
    assert!(command_line(&test).contains("cargo test"));
    test
}

pub(crate) fn blocked_at_the_test() -> Run {
    let mut run = Run::begin();
    let mut test = walk_to_first_test(&mut run);
    for _ in 0..2 {
        run.send(command_result(call_of(&test), 1));
        run.send(ended("fixed it", true, vec![]));
        test = run.only_ask();
    }
    run.send(command_result(call_of(&test), 1));
    assert_eq!(run.state, HarnessState::Blocked);
    run
}

/// Spec RER-6: a run that rests Blocked stands between tasks, so a change of
/// its loop (a step to run again) ends it superseded at once.
#[test]
fn a_blocked_run_ends_superseded_at_once_when_it_is_told_its_loop_changed() {
    let mut run = blocked_at_the_test();
    assert_eq!(run.state, HarnessState::Blocked);
    run.send(signal(sven_vocab::SUPERSEDE_SIGNAL, json!({})));
    assert_eq!(run.state, HarnessState::Superseded);
}

#[test]
fn try_again_runs_the_blocked_step_as_a_new_attempt_and_the_loop_continues() {
    let mut run = blocked_at_the_test();
    run.send(signal(
        sven_vocab::RESOLVE_SIGNAL,
        resolve_payload("test", Resolution::Redo, Some("alice")),
    ));
    let test = run.only_ask();
    assert!(command_line(&test).contains("cargo test"));
    run.send(command_result(call_of(&test), 0));
    let commit = run.only_ask();
    assert!(command_line(&commit).starts_with("git commit"));
}

#[test]
fn a_person_can_mark_a_blocked_step_done_or_skip_it_and_nobody_else_can() {
    // The model's own call cannot resolve: only the resolve signal does, and
    // a turn that ends while Blocked changes nothing.
    let mut run = blocked_at_the_test();
    let fx = run
        .send(ended("I fixed it", true, vec![done("it passes now")]))
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
    run.send(signal(
        sven_vocab::RESOLVE_SIGNAL,
        resolve_payload("test", Resolution::Done, Some("alice")),
    ));
    let commit = run.only_ask();
    assert!(
        command_line(&commit).starts_with("git commit"),
        "{commit:?}"
    );
}

#[test]
fn a_message_step_with_a_valid_report_call_has_no_verdict_turn() {
    let mut run = Run::begin();
    run.send(ended(
        "listed",
        true,
        vec![fill("files", json!(["a.rs"])), done("one file")],
    ));
    assert_eq!(run.only_ask(), turn("step", "recheck", None));
}

#[test]
fn a_working_turn_without_a_valid_call_is_followed_by_exactly_one_verdict_turn() {
    let mut run = Run::begin();
    run.send(ended(
        "I listed them all",
        true,
        vec![fill("files", json!(["a.rs"]))],
    ));
    assert_eq!(run.only_ask(), turn("confirm", "list", None));
    let request = run.request();
    assert_eq!(
        request["schema"],
        Verdict::schema(),
        "the verdict turn is constrained"
    );
    let text = request["instruction"].as_str().unwrap();
    assert!(text.contains("really done"), "{text}");
    assert!(
        text.contains("status"),
        "the schema is in the text for models without it: {text}"
    );
    let answer = json!({"status": "done", "evidence": "the field has three files",
                        "obstacle": "", "needs": []});
    run.send(ended(&answer.to_string(), false, vec![]));
    assert_eq!(run.only_ask(), turn("step", "recheck", None));
}

#[test]
fn a_continue_verdict_goes_on_with_the_policy_s_next_prompt_and_never_blocks_by_itself() {
    let mut run = Run::begin();
    run.send(ended("working", true, vec![]));
    assert_eq!(run.only_ask(), turn("confirm", "list", None));
    let more = json!({"status": "continue", "evidence": "", "obstacle": "", "needs": []});
    run.send(ended(&more.to_string(), false, vec![]));
    assert_eq!(run.only_ask(), turn("continue", "list", None));
    assert_eq!(run.state, HarnessState::WaitingForModel);
}

#[test]
fn a_blocked_report_blocks_the_step_at_the_first_one() {
    let mut run = Run::begin();
    let fx = run
        .send(ended(
            "stuck",
            true,
            vec![blocked("the repository is private")],
        ))
        .effects
        .clone();
    assert!(fx.is_empty(), "no prompt follows a Blocked step: {fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
    let blocked = &run.run_state()["blocked"];
    assert_eq!(blocked["reason"], "the repository is private");
}

#[test]
fn a_blocked_verdict_turn_blocks_at_the_first_one_too() {
    let mut run = Run::begin();
    run.send(ended("no idea", true, vec![]));
    let verdict = json!({"status": "blocked", "evidence": "", "obstacle": "needs a token",
                         "needs": []});
    run.send(ended(&verdict.to_string(), false, vec![]));
    assert_eq!(run.state, HarnessState::Blocked);
    assert_eq!(run.run_state()["blocked"]["reason"], "needs a token");
}

#[test]
fn answers_that_are_not_a_valid_verdict_are_asked_again_two_times_and_then_block() {
    for bad in [
        "done, I think".to_string(),
        json!({"status": "done"}).to_string(),
        json!({"status": "finished", "evidence": "x", "obstacle": "", "needs": []}).to_string(),
        "{\"status\": \"done\", \"evid".to_string(),
    ] {
        let mut run = Run::begin();
        run.send(ended("working", true, vec![]));
        assert_eq!(run.only_ask(), turn("confirm", "list", None));
        run.send(ended(&bad, false, vec![]));
        assert_eq!(
            run.only_ask(),
            turn("confirm", "list", None),
            "ask again once"
        );
        let asked = run.request()["instruction"].as_str().unwrap().to_string();
        assert!(asked.contains("not a valid verdict"), "{asked}");
        run.send(ended(&bad, false, vec![]));
        assert_eq!(
            run.only_ask(),
            turn("confirm", "list", None),
            "ask again twice"
        );
        let fx = run.send(ended(&bad, false, vec![])).effects.clone();
        assert!(fx.is_empty(), "{fx:?}");
        assert_eq!(
            run.state,
            HarnessState::Blocked,
            "an invalid verdict never completes"
        );
        let blocked = &run.run_state()["blocked"];
        assert_eq!(blocked["reason"], "the model gave no valid verdict");
        assert_eq!(blocked["evidence"], bad);
    }
}

#[test]
fn three_turns_with_no_action_and_no_verdict_block_as_idle() {
    let mut run = Run::begin();
    for _ in 0..2 {
        run.send(ended("hmm", false, vec![]));
        run.send(ended(
            &json!({"status": "continue", "evidence": "", "obstacle": "", "needs": []}).to_string(),
            false,
            vec![],
        ));
        assert_eq!(run.only_ask(), turn("continue", "list", None));
    }
    run.send(ended("hmm", false, vec![]));
    run.send(ended(
        &json!({"status": "continue", "evidence": "", "obstacle": "", "needs": []}).to_string(),
        false,
        vec![],
    ));
    assert_eq!(run.state, HarnessState::Blocked);
    assert!(run.run_state()["blocked"]["reason"]
        .as_str()
        .unwrap()
        .contains("no action"));
}

#[test]
fn a_required_field_that_is_still_empty_earns_one_fill_turn_and_then_blocks() {
    let mut run = Run::begin();
    // The step reports done but never filled `files`.
    run.send(ended("listed", true, vec![done("I looked")]));
    assert_eq!(run.only_ask(), turn("fill", "list", None));
    let request = run.request();
    assert!(request["instruction"].as_str().unwrap().contains("files"));
    assert_eq!(
        request["schema"]["required"],
        json!(["values", "cannot_find"])
    );
    let answer = json!({"values": {"files": {"value": null, "where": ""}},
                        "cannot_find": ["files"]});
    run.send(ended(&answer.to_string(), false, vec![]));
    assert_eq!(run.state, HarnessState::Blocked);
    assert_eq!(
        run.run_state()["blocked"]["reason"],
        "needs a value for files"
    );
}

#[test]
fn a_fill_turn_applies_each_value_it_finds_with_the_source_model() {
    let mut run = Run::begin();
    run.send(ended("listed", true, vec![done("I looked")]));
    let answer = json!({"values": {"files": {"value": ["a.rs", "b.rs"], "where": "grep -r old_log"}},
                        "cannot_find": []});
    run.send(ended(&answer.to_string(), false, vec![]));
    assert_eq!(run.only_ask(), turn("step", "recheck", None));
    assert_eq!(
        run.run_state()["facts"]["var_files"],
        json!(["a.rs", "b.rs"])
    );
}

#[test]
fn a_run_with_a_required_input_missing_asks_for_it_instead_of_refusing() {
    let yaml = PLAN.replace(
        "  instruction: { type: string, default: \"use the new logger\" }",
        "  instruction: { type: string }",
    );
    let mut run = Run::begin_with(
        &yaml,
        json!({"test_command": "cargo test", "integration_command": "cargo test --all"}),
    );
    assert_eq!(run.only_ask(), turn("fill", "inputs", None));
    let text = run.request()["instruction"].as_str().unwrap().to_string();
    assert!(text.contains("instruction"), "{text}");
    run.send(ended(
        "",
        true,
        vec![fill("instruction", json!("use tracing"))],
    ));
    assert_eq!(run.only_ask(), turn("step", "list", None));
    assert_eq!(run.run_state()["inputs"]["instruction"], "use tracing");
}

#[test]
fn a_turn_that_fails_for_a_reason_outside_the_step_blocks_the_loop() {
    let mut run = Run::begin();
    let fx = run
        .send(Event::LlmFailed {
            error: "the provider refused: no credit".into(),
        })
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
    assert!(run.run_state()["blocked"]["reason"]
        .as_str()
        .unwrap()
        .contains("no credit"));
}

/// Spec VRD-3: the machine reads the turn's end itself. An end it cannot read
/// blocks the step with the reason; it is never ignored, which would leave the
/// run waiting for a turn that has already happened.
#[test]
fn a_turn_end_that_cannot_be_read_blocks_the_step_with_a_reason() {
    let mut run = Run::begin();
    let fx = run
        .send(signal(LOOP_TURN_SIGNAL, json!({"text": 7})))
        .effects
        .clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
    assert!(run.run_state()["blocked"]["reason"]
        .as_str()
        .unwrap()
        .contains("could not be read"));
}

/// Spec VRD-3: a report that is not a valid verdict when the machine reads it
/// again (here a `continue`, which only a verdict turn has) is no report.
#[test]
fn a_report_that_is_not_a_valid_verdict_is_no_report() {
    let mut run = Run::begin();
    let invalid = LoopCall::Report {
        verdict: Verdict {
            status: AnswerStatus::Continue,
            evidence: "more to do".into(),
            obstacle: String::new(),
            needs: Vec::new(),
        },
    };
    run.send(ended("working", true, vec![invalid]));
    assert_eq!(
        run.only_ask(),
        turn("confirm", "list", None),
        "no valid call: the verdict turn follows"
    );
}

#[test]
fn a_restart_in_a_turn_resumes_with_a_resume_prompt_for_the_same_step() {
    let mut run = Run::begin();
    run.send(ended(
        "listed",
        true,
        vec![fill("files", json!(["a.rs"])), done("one")],
    ));
    assert_eq!(run.only_ask(), turn("step", "recheck", None));
    let snap = run.m.snapshot(&run.ctx);
    let (m, ctx) = common::restore(PLAN, snap).expect("restores");
    let mut run = Run {
        m,
        ctx,
        state: HarnessState::WaitingForModel,
        effects: Vec::new(),
    };
    run.send(Event::LlmFailed {
        error: sven_harness_runtime::INTERRUPTED_OPERATION.into(),
    });
    assert_eq!(run.only_ask(), turn("resume", "recheck", None));
}

#[test]
fn a_restart_while_blocked_resumes_blocked_and_sends_nothing() {
    let run = blocked_at_the_test();
    let snap = run.m.snapshot(&run.ctx);
    let (m, ctx) = common::restore(PLAN, snap).expect("restores");
    let mut run = Run {
        m,
        ctx,
        state: HarnessState::Blocked,
        effects: Vec::new(),
    };
    let fx = run.send(Event::user_message("start")).effects.clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Blocked);
}

#[test]
fn a_restart_in_a_command_runs_the_command_again_from_its_start() {
    let mut run = Run::begin();
    let test = walk_to_first_test(&mut run);
    let snap = run.m.snapshot(&run.ctx);
    let (m, ctx) = common::restore(PLAN, snap).expect("restores");
    let mut run = Run {
        m,
        ctx,
        state: HarnessState::WaitingForTool,
        effects: Vec::new(),
    };
    run.send(Event::ToolFailed {
        call_id: call_of(&test),
        error: sven_harness_runtime::INTERRUPTED_OPERATION.into(),
    });
    let again = run.only_ask();
    assert!(command_line(&again).contains("cargo test"), "{again:?}");
}

#[test]
fn pause_lets_the_turn_in_flight_end_then_sends_nothing_and_resume_sends_a_resume_prompt() {
    let mut run = Run::begin();
    let fx = run
        .send(signal(LOOP_PAUSE_SIGNAL, json!({})))
        .effects
        .clone();
    assert!(fx.is_empty(), "pausing interrupts nothing: {fx:?}");
    assert_eq!(run.state, HarnessState::WaitingForModel);
    // The turn ends without a call: the verdict turn would follow, but a
    // paused loop sends nothing.
    let fx = run.send(ended("partway", true, vec![])).effects.clone();
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(run.state, HarnessState::Paused);
    // A restart while Paused: still Paused.
    let snap = run.m.snapshot(&run.ctx);
    let (m, ctx) = common::restore(PLAN, snap).expect("restores");
    let mut run = Run {
        m,
        ctx,
        state: HarnessState::Paused,
        effects: Vec::new(),
    };
    assert!(run.send(signal("other", json!({}))).effects.is_empty());
    run.send(signal(LOOP_RESUME_SIGNAL, json!({})));
    assert_eq!(run.only_ask(), turn("resume", "list", None));
    assert_eq!(run.state, HarnessState::WaitingForModel);
}

#[test]
fn a_pause_while_a_command_runs_rests_after_the_command_and_resume_goes_on_with_the_next_step() {
    let mut run = Run::begin();
    let test = walk_to_first_test(&mut run);
    run.send(signal(LOOP_PAUSE_SIGNAL, json!({})));
    run.send(command_result(call_of(&test), 0));
    assert!(run.asks().is_empty(), "{:?}", run.effects);
    assert_eq!(run.state, HarnessState::Paused);
    run.send(signal(LOOP_RESUME_SIGNAL, json!({})));
    assert!(command_line(&run.only_ask()).starts_with("git commit"));
}

#[test]
fn an_existing_document_without_context_asks_no_conversation_turn() {
    let own = PLAN.replace(
        "agent: { context: conversation }",
        "agent: { tools: [read_file] }",
    );
    let (_m, _ctx, state) = common::start(&own, inputs());
    assert_eq!(state, HarnessState::WaitingForModel);
}
