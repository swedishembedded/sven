// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 sections 8.2, 9.2, 12.3, 32.4): a loop with `context:
//! conversation` takes its turns on a live agent, in its conversation. Driven
//! through the real SDK agent with a scripted model: every model request the
//! conversation makes is one scripted reply, so the tests read what the model
//! was asked and what it was held to.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in embeddable agent
//! sessions then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use sven_harness_runtime::TraceRecord;
use sven_model::{
    CompletionRequest, ModelFacts, ModelProvider, ResponseEvent, ResponseFormat, ResponseStream,
    StructuredOutput,
};
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{AgentTurns, CancelToken, Engine, RunConclusion, RunOptions};

const PLAN: &str = r#"
api_version: "2"
name: two-steps
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
workflow:
  - name: one
    task: "Do the first thing."
  - name: two
    task: "Do the second thing."
    done: "The second thing is done."
"#;

fn says(text: &str) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::TextDelta(text.to_string()),
        ResponseEvent::Done,
    ]
}

fn calls_loop(args: serde_json::Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: format!("call-{}", args),
            name: "loop".into(),
            arguments: args.to_string(),
        },
        ResponseEvent::Done,
    ]
}

fn reports_done(evidence: &str) -> Vec<ResponseEvent> {
    calls_loop(json!({"action": "report", "status": "done", "evidence": evidence}))
}

fn verdict(status: &str, evidence: &str, obstacle: &str) -> Vec<ResponseEvent> {
    says(
        &json!({"status": status, "evidence": evidence, "obstacle": obstacle, "needs": []})
            .to_string(),
    )
}

/// What the served model holds a request to, and every request it got.
struct Served {
    inner: ScriptedMockProvider,
    facts: ModelFacts,
    seen: Arc<Mutex<Vec<CompletionRequest>>>,
    /// Holds the first request until the test lets it go, and says when it
    /// arrived.
    hold: Option<Arc<Hold>>,
}

/// A request the test holds in the model.
struct Hold {
    arrived: tokio::sync::Notify,
    release: tokio::sync::Notify,
    first: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl ModelProvider for Served {
    fn name(&self) -> &str {
        "served"
    }
    fn model_name(&self) -> &str {
        "served-model"
    }
    fn model_facts(&self) -> ModelFacts {
        self.facts
    }
    async fn complete(&self, mut req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        // The model layer settles what the server is held to before sending.
        self.facts
            .apply_parts(&mut req.tools, &mut req.response_format);
        self.seen.lock().unwrap().push(req.clone());
        if let Some(hold) = &self.hold {
            if !hold.first.swap(true, std::sync::atomic::Ordering::SeqCst) {
                hold.arrived.notify_one();
                hold.release.notified().await;
            }
        }
        self.inner.complete(req).await
    }
}

struct World {
    engine: Engine,
    seen: Arc<Mutex<Vec<CompletionRequest>>>,
}

fn world(facts: ModelFacts, scripts: Vec<Vec<ResponseEvent>>) -> World {
    held_world(facts, scripts, None)
}

fn held_world(
    facts: ModelFacts,
    scripts: Vec<Vec<ResponseEvent>>,
    hold: Option<Arc<Hold>>,
) -> World {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Served {
        inner: ScriptedMockProvider::new(scripts),
        facts,
        seen: Arc::clone(&seen),
        hold,
    };
    let engine = Engine::builder()
        .model_provider(Arc::new(provider) as Arc<_>)
        .build()
        .expect("an engine builds");
    World { engine, seen }
}

fn strict_route() -> ModelFacts {
    ModelFacts {
        strict_tools: Some(true),
        structured_output: Some(StructuredOutput::Schema),
    }
}

fn plain_route() -> ModelFacts {
    ModelFacts {
        strict_tools: Some(false),
        structured_output: Some(StructuredOutput::None),
    }
}

impl World {
    /// Runs `PLAN` on a fresh agent to its end.
    async fn run_plan(&self) -> sven_sdk::HarnessOutcome {
        let harness = self.engine.load_harness_from_str(PLAN).expect("loads");
        let run = harness.start(json!({})).expect("starts");
        let agent = Arc::new(tokio::sync::Mutex::new(self.engine.agent("agent")));
        let turns = AgentTurns::for_run(agent, &run).await;
        let mut run = run.with_conversation_turns(Arc::new(turns));
        run.execute(RunOptions::new()).await.expect("executes")
    }

    /// Requests that asked for a constrained answer: the verdict turns.
    fn verdict_requests(&self) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| {
                matches!(
                    r.response_format,
                    Some(ResponseFormat::JsonSchema { .. } | ResponseFormat::JsonObject)
                )
            })
            .count()
    }

    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

#[tokio::test]
async fn a_valid_report_call_settles_each_step_and_no_verdict_turn_follows_on_either_route() {
    for facts in [strict_route(), plain_route()] {
        let world = world(
            facts,
            vec![
                reports_done("the first thing is done"),
                says("one done"),
                reports_done("the second thing is done"),
                says("two done"),
            ],
        );
        let outcome = world.run_plan().await;
        assert_eq!(outcome.conclusion, RunConclusion::Success, "{facts:?}");
        assert_eq!(world.verdict_requests(), 0, "{facts:?}");
        assert_eq!(world.requests(), 4);
    }
}

#[tokio::test]
async fn a_call_that_is_not_valid_is_answered_and_the_model_can_call_again_in_the_same_turn() {
    for facts in [strict_route(), plain_route()] {
        let world = world(
            facts,
            vec![
                calls_loop(json!({"action": "report", "status": "done", "evidence": ""})),
                reports_done("now with evidence"),
                says("one done"),
                reports_done("two"),
                says("ok"),
            ],
        );
        let outcome = world.run_plan().await;
        assert_eq!(outcome.conclusion, RunConclusion::Success, "{facts:?}");
        assert_eq!(world.verdict_requests(), 0, "{facts:?}");
        // The model read why its first call was refused.
        let seen = world.seen.lock().unwrap();
        let second = format!("{:?}", seen[1].messages);
        assert!(second.contains("evidence"), "{second}");
    }
}

#[tokio::test]
async fn a_working_turn_without_a_call_is_followed_by_exactly_one_verdict_turn_on_either_route() {
    for facts in [strict_route(), plain_route()] {
        let world = world(
            facts,
            vec![
                says("I did the first thing"),
                verdict("done", "the first thing is done", ""),
                reports_done("two"),
                says("ok"),
            ],
        );
        let outcome = world.run_plan().await;
        assert_eq!(outcome.conclusion, RunConclusion::Success, "{facts:?}");
        let held = world
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.response_format.clone())
            .collect::<Vec<_>>();
        match facts.structured_output {
            Some(StructuredOutput::Schema) => assert!(
                matches!(
                    held[1],
                    Some(ResponseFormat::JsonSchema { strict: true, .. })
                ),
                "the strict route holds the verdict to its schema: {held:?}"
            ),
            _ => assert_eq!(
                held[1], None,
                "a route with no constrained output asks in the prompt: {held:?}"
            ),
        }
        // Only the verdict turn was constrained.
        let constrained = held.iter().filter(|f| f.is_some()).count();
        assert_eq!(
            constrained,
            usize::from(facts.structured_output == Some(StructuredOutput::Schema))
        );
        let prompt = format!("{:?}", world.seen.lock().unwrap()[1].messages);
        assert!(prompt.contains("really done"), "{prompt}");
    }
}

/// Runs `PLAN` until the loop is Blocked, then cancels it; returns why.
async fn run_until_blocked(world: &World) -> String {
    let harness = world.engine.load_harness_from_str(PLAN).expect("loads");
    let run = harness.start(json!({})).expect("starts");
    let agent = Arc::new(tokio::sync::Mutex::new(world.engine.agent("agent")));
    let turns = AgentTurns::for_run(agent, &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let mut trace = run.subscribe_trace();
    let cancel = CancelToken::new();
    let bounds = RunOptions::new().cancel(cancel.clone());
    let watcher = tokio::spawn(async move {
        loop {
            match trace.recv().await {
                Ok(TraceRecord::Blocked { reason, .. }) => {
                    cancel.cancel();
                    return reason;
                }
                Ok(_) => {}
                Err(_) => return String::new(),
            }
        }
    });
    let outcome = run.execute(bounds).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Cancelled);
    watcher.await.unwrap()
}

#[tokio::test]
async fn a_blocked_report_blocks_the_loop_at_the_first_one() {
    let world = world(
        plain_route(),
        vec![
            calls_loop(json!({"action": "report", "status": "blocked",
                              "obstacle": "the repository is private"})),
            says("blocked"),
        ],
    );
    assert_eq!(run_until_blocked(&world).await, "the repository is private");
    assert_eq!(world.requests(), 2, "nothing is sent after a Blocked step");
}

#[tokio::test]
async fn with_no_constrained_output_answers_that_are_not_a_verdict_are_asked_again_twice_then_block(
) {
    let world = world(
        plain_route(),
        vec![
            says("working"),
            says("done, I think"),
            says("{\"status\": \"done\"}"),
            says("{\"status\": \"finished\", \"evidence\": \"x\", \"obstacle\": \"\", \"needs\": []}"),
        ],
    );
    assert_eq!(
        run_until_blocked(&world).await,
        "the model gave no valid verdict"
    );
    assert_eq!(
        world.requests(),
        4,
        "one working turn and the verdict turn asked three times"
    );
}

#[tokio::test]
async fn a_person_s_message_is_answered_before_the_loop_s_next_prompt_which_says_so() {
    // The person's message waits for the conversation when the loop's first
    // prompt is due: it is answered first, then the loop's prompts follow.
    let world = world(
        plain_route(),
        vec![
            says("Going fine."),
            reports_done("one"),
            says("one done"),
            reports_done("two"),
            says("two done"),
        ],
    );
    let harness = world.engine.load_harness_from_str(PLAN).expect("loads");
    let run = harness.start(json!({})).expect("starts");
    let agent = Arc::new(tokio::sync::Mutex::new(world.engine.agent("agent")));
    let turns = Arc::new(AgentTurns::for_run(agent, &run).await);
    let mut run = run.with_conversation_turns(Arc::clone(&turns) as Arc<_>);
    // Polled in this order: the person's message is queued before the run
    // takes its first prompt.
    let (answered, outcome) = tokio::join!(
        turns.send_person("how is it going?"),
        run.execute(RunOptions::new())
    );
    let answered = answered.expect("the person was answered");
    assert_eq!(
        outcome.expect("executes").conclusion,
        RunConclusion::Success
    );
    assert_eq!(answered.reply, "Going fine.");
    let seen = world.seen.lock().unwrap();
    let first = format!("{:?}", seen[0].messages);
    assert!(first.contains("how is it going?"), "{first}");
    assert!(
        !first.contains("Do the first thing."),
        "the loop waited: {first}"
    );
    let after = format!("{:?}", seen[1].messages);
    assert!(
        after.contains("The person wrote to you since the last step prompt."),
        "the loop's next prompt says so: {after}"
    );
    assert!(after.contains("Do the first thing."), "{after}");
}

fn hold() -> Arc<Hold> {
    Arc::new(Hold {
        arrived: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        first: std::sync::atomic::AtomicBool::new(false),
    })
}

/// Starts `PLAN`, pauses it while its first turn is in the model, lets the
/// turn end, and returns what the run left (its outcome and checkpoint).
async fn paused_in_the_first_turn(
    world: &World,
    hold: &Arc<Hold>,
) -> (
    sven_sdk::HarnessOutcome,
    sven_sdk::HarnessCheckpoint,
    sven_sdk::Harness,
    Arc<tokio::sync::Mutex<sven_sdk::Agent>>,
) {
    let harness = world.engine.load_harness_from_str(PLAN).expect("loads");
    let run = harness.start(json!({})).expect("starts");
    let agent = Arc::new(tokio::sync::Mutex::new(world.engine.agent("agent")));
    let turns = AgentTurns::for_run(Arc::clone(&agent), &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let suspend = CancelToken::new();
    let bounds = RunOptions::new().suspend_on(suspend.clone());
    let pausing = {
        let (hold, suspend) = (Arc::clone(hold), suspend);
        async move {
            hold.arrived.notified().await;
            // The person pauses while the model works on the step.
            suspend.cancel();
            hold.release.notify_one();
        }
    };
    let (outcome, ()) = tokio::join!(run.execute(bounds), pausing);
    let outcome = outcome.expect("executes");
    let checkpoint = run.checkpoint().expect("a paused run keeps its checkpoint");
    (outcome, checkpoint, harness, agent)
}

#[tokio::test]
async fn pause_lets_the_turn_in_flight_end_and_resume_goes_on_with_the_next_step() {
    let hold = hold();
    let world = held_world(
        plain_route(),
        vec![
            reports_done("the first thing is done"),
            says("one done"),
            reports_done("two"),
            says("two done"),
        ],
        Some(Arc::clone(&hold)),
    );
    let (outcome, checkpoint, harness, agent) = paused_in_the_first_turn(&world, &hold).await;
    assert_eq!(
        outcome.conclusion,
        RunConclusion::Timeout,
        "paused, not ended"
    );
    assert_eq!(
        world.requests(),
        2,
        "the turn in flight ended: both of its rounds ran"
    );
    assert!(outcome.result.is_none());
    // The loop sent nothing more while paused; resume goes on at step two.
    let run = harness.resume(checkpoint).expect("resumes");
    let turns = AgentTurns::for_run(agent, &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let outcome = run.execute(RunOptions::new()).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    let seen = world.seen.lock().unwrap();
    let third = format!("{:?}", seen[2].messages);
    assert!(third.contains("Do the second thing."), "{third}");
    assert!(!third.contains("was paused"), "{third}");
}

#[tokio::test]
async fn resume_of_a_step_that_was_in_the_middle_of_its_turns_sends_a_resume_prompt() {
    let hold = hold();
    let world = held_world(
        plain_route(),
        vec![
            says("partway there"),
            reports_done("the first thing is done"),
            says("one done"),
            reports_done("two"),
            says("two done"),
        ],
        Some(Arc::clone(&hold)),
    );
    let (outcome, checkpoint, harness, agent) = paused_in_the_first_turn(&world, &hold).await;
    assert_eq!(outcome.conclusion, RunConclusion::Timeout);
    assert_eq!(world.requests(), 1, "no verdict turn follows while paused");
    let run = harness.resume(checkpoint).expect("resumes");
    let turns = AgentTurns::for_run(agent, &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let outcome = run.execute(RunOptions::new()).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    let seen = world.seen.lock().unwrap();
    let resumed = format!("{:?}", seen[1].messages);
    assert!(
        resumed.contains("The loop was paused and continues with this step."),
        "{resumed}"
    );
}

#[tokio::test]
async fn a_run_with_no_conversation_makes_one_that_all_its_conversation_steps_share() {
    // The `sven harness run` case: nobody gave the run a conversation.
    let world = world(
        plain_route(),
        vec![
            reports_done("one"),
            says("one done"),
            reports_done("two"),
            says("two done"),
        ],
    );
    let harness = world.engine.load_harness_from_str(PLAN).expect("loads");
    let mut run = harness.start(json!({})).expect("starts");
    let outcome = run.execute(RunOptions::new()).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    let seen = world.seen.lock().unwrap();
    let last = format!("{:?}", seen[2].messages);
    assert!(
        last.contains("Do the first thing.") && last.contains("Do the second thing."),
        "the second step reads the first's turns: one conversation: {last}"
    );
}
