// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for finding where the time of a
// session's first answer goes for its clients. If your team needs expertise
// in latency engineering of agent hosts then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec: a traced turn accounts for its time. What a session does once, as
//! its first turn opens it (workspace, MCP servers, skills, tools, context),
//! and what every turn does (the request it builds, its close) are stages of
//! that turn, in the order they ran, each inside the turn and none of them
//! longer than it in sum.

use super::*;
use sven_turn::trace::{Stage, StageRecord};

/// What a session does once, in the order its opening does it, and the
/// request the turn builds after it. (`MemoryOpen` sits between the context
/// and the registry in a build that has the memory store.)
const OPENING: [Stage; 10] = [
    Stage::WorkspacePrepare,
    Stage::ModelProbe,
    Stage::McpConnect,
    Stage::McpWait,
    Stage::SkillsLoad,
    Stage::ContextBuild,
    Stage::ToolRegistry,
    Stage::SystemPrompt,
    Stage::KernelStart,
    Stage::PromptBuild,
];

fn input(answer: &str) -> answers::Input {
    answers::Input {
        text: "hello".into(),
        answer_id: Some(answer.into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        trace: None,
        invoke: None,
    }
}

/// Takes `answer` and forwards the session's events until its turn ends.
async fn run_turn(actor: &mut SessionActor, answer: &str) {
    actor.take(input(answer)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let event = tokio::time::timeout_at(deadline, actor.events_rx.recv())
            .await
            .expect("the turn ends in time")
            .expect("the session is alive");
        let over = matches!(event, AgentEvent::TurnComplete);
        actor.forward(event).await;
        if over {
            return;
        }
    }
}

/// The records of the turn that ended last, its own record last.
fn last_turn(actor: &SessionActor) -> Vec<StageRecord> {
    let records = actor.trace.records();
    let turn = records
        .iter()
        .rposition(|r| r.stage == Stage::Turn)
        .expect("a turn was recorded");
    let first = records[..turn]
        .iter()
        .rposition(|r| r.stage == Stage::Turn)
        .map_or(0, |previous| previous + 1);
    records[first..=turn].to_vec()
}

fn stages(records: &[StageRecord]) -> Vec<Stage> {
    records.iter().map(|r| r.stage).collect()
}

fn position(records: &[StageRecord], stage: Stage) -> usize {
    stages(records)
        .iter()
        .position(|s| *s == stage)
        .unwrap_or_else(|| panic!("no {stage:?} stage in {:?}", stages(records)))
}

fn hosted_actor(dir: &std::path::Path, url: &str) -> SessionActor {
    // Tools listed in full: the session waits for its servers, which is the
    // stage this spec accounts for.
    let (mut actor, uploaded) = uploading_session(dir, listed_in_full(url), 15_000);
    std::mem::forget(uploaded);
    actor.scripted_model = Some(mock_model());
    actor
}

#[tokio::test]
async fn a_first_turn_accounts_for_what_opening_the_session_cost_inside_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, url) = slow_mcp_server(Duration::from_millis(300));
    let mut actor = hosted_actor(dir.path(), &url);

    run_turn(&mut actor, "first").await;
    let records = last_turn(&actor);

    let order: Vec<usize> = OPENING.iter().map(|s| position(&records, *s)).collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "{:?}",
        stages(&records)
    );
    assert!(position(&records, Stage::PromptBuild) < position(&records, Stage::ModelRequest));
    assert!(position(&records, Stage::ModelRequest) < position(&records, Stage::TurnClose));

    let turn = records.last().unwrap();
    let mut sum = Duration::ZERO;
    for stage in &records[..records.len() - 1] {
        assert_eq!(stage.parent_span_id.as_deref(), Some(turn.span_id.as_str()));
        assert_eq!(stage.trace_id, turn.trace_id);
        assert!(stage.start_unix_ms + 1 >= turn.start_unix_ms, "{stage:?}");
        sum += stage.duration;
    }
    assert!(sum <= turn.duration, "{sum:?} within {:?}", turn.duration);
    let wait = records.iter().find(|r| r.stage == Stage::McpWait).unwrap();
    assert!(
        wait.duration >= Duration::from_millis(300),
        "the wait is the server's listing: {wait:?}"
    );
}

#[tokio::test]
async fn a_later_turn_repeats_only_what_every_turn_does() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, url) = slow_mcp_server(Duration::ZERO);
    let mut actor = hosted_actor(dir.path(), &url);

    run_turn(&mut actor, "first").await;
    run_turn(&mut actor, "second").await;

    assert_eq!(
        stages(&last_turn(&actor)),
        [
            Stage::PromptBuild,
            Stage::ModelRequest,
            Stage::TurnClose,
            Stage::Turn
        ]
    );
}
