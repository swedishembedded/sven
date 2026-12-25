// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The activity a host's events make, and how both are spelled on the wire.

use sven_vocab::{SessionEvent, SubagentUpdate, ToolCall};

use super::*;
use crate::{ControlEvent, SessionState};

const SESSION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

fn session() -> Uuid {
    Uuid::parse_str(SESSION).unwrap()
}

fn state(state: SessionState) -> ControlEvent {
    ControlEvent::SessionState {
        session_id: session(),
        state,
    }
}

fn said(event: SessionEvent) -> ControlEvent {
    ControlEvent::Session {
        session_id: session(),
        event,
        answer_id: None,
        part: None,
        offset: None,
    }
}

fn call(id: &str) -> ControlEvent {
    said(SessionEvent::ToolCallStarted(ToolCall {
        id: id.into(),
        name: "read_file".into(),
        args: serde_json::json!({"path": "secret.txt"}),
    }))
}

fn finished(id: &str, is_error: bool) -> ControlEvent {
    said(SessionEvent::ToolCallFinished {
        call_id: id.into(),
        tool_name: "read_file".into(),
        output: "contents".into(),
        is_error,
        images: Vec::new(),
        artifacts: Vec::new(),
    })
}

fn request_done() -> ControlEvent {
    said(SessionEvent::TokenUsage {
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        cache_read_total: 0,
        cache_write_total: 0,
        max_tokens: 0,
        max_output_tokens: 0,
        cost_usd: None,
        breakdown: Some(Box::default()),
    })
}

/// Feeds `events`, the n-th at n seconds, and answers every activity event
/// as `(kind, outcome, reason)`.
fn feed(
    tracker: &mut ActivityTracker,
    events: &[ControlEvent],
) -> Vec<(ActivityKind, Option<Outcome>, Option<FailureReason>)> {
    let mut all = Vec::new();
    for (n, event) in events.iter().enumerate() {
        all.extend(tracker.observe(event, 1000 * n as u64));
    }
    let seqs: Vec<u64> = all.iter().map(|a| a.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq grows: {seqs:?}");
    all.iter().map(|a| (a.kind, a.outcome, a.reason)).collect()
}

use ActivityKind as K;

#[test]
fn a_turn_with_a_tool_call_is_two_model_requests_around_the_call() {
    let mut tracker = ActivityTracker::new();
    let ok = Some(Outcome::Completed);
    let kinds = feed(
        &mut tracker,
        &[
            state(SessionState::Running),
            call("c1"),
            finished("c1", false),
            request_done(),
            said(SessionEvent::TurnComplete),
            state(SessionState::Idle),
        ],
    );
    assert_eq!(
        kinds,
        [
            (K::ExecutionStarted, None, None),
            (K::ModelRequestStarted, None, None),
            (K::ModelRequestEnded, ok, None),
            (K::ToolStarted, None, None),
            (K::ToolEnded, ok, None),
            (K::ModelRequestStarted, None, None),
            (K::ModelRequestEnded, ok, None),
            (K::ExecutionEnded, ok, None),
        ]
    );
}

#[test]
fn an_execution_has_its_number_and_duration() {
    let mut tracker = ActivityTracker::new();
    let mut all = tracker.observe(&state(SessionState::Running), 1_000);
    all.extend(tracker.observe(&state(SessionState::Idle), 4_500));
    let ended = all.last().unwrap();
    assert_eq!(
        (ended.kind, ended.duration_ms, ended.execution),
        (K::ExecutionEnded, Some(3_500), 1)
    );
    let again = tracker.observe(&state(SessionState::Running), 5_000);
    assert_eq!(again[0].execution, 2, "a new execution has a larger number");
    assert!(again[0].seq > ended.seq);
}

#[test]
fn a_stopped_turn_ends_cancelled_with_what_it_left_running() {
    let mut tracker = ActivityTracker::new();
    let cancelled = Some(Outcome::Cancelled);
    let kinds = feed(
        &mut tracker,
        &[
            state(SessionState::Running),
            call("c1"),
            said(SessionEvent::Aborted {
                partial_text: String::new(),
            }),
            state(SessionState::Idle),
        ],
    );
    assert_eq!(
        &kinds[4..],
        [
            (K::ToolEnded, cancelled, None),
            (K::ExecutionEnded, cancelled, None)
        ]
    );
}

#[test]
fn failures_carry_stable_reasons_never_the_errors_words() {
    let mut tracker = ActivityTracker::new();
    let failed = Some(Outcome::Failed);
    let events = [
        state(SessionState::Running),
        said(SessionEvent::Error(
            "provider said: rate limited for key sk-123".into(),
        )),
        state(SessionState::Idle),
    ];
    let kinds = feed(&mut tracker, &events);
    assert_eq!(
        &kinds[2..],
        [
            (
                K::ModelRequestEnded,
                failed,
                Some(FailureReason::ModelError)
            ),
            (K::ExecutionEnded, failed, Some(FailureReason::ModelError)),
        ]
    );
    let mut tracker = ActivityTracker::new();
    let kinds = feed(
        &mut tracker,
        &[
            state(SessionState::Running),
            call("c1"),
            finished("c1", true),
        ],
    );
    assert_eq!(
        kinds[4],
        (K::ToolEnded, failed, Some(FailureReason::ToolError))
    );
    let wire = serde_json::to_string(&tracker.observe(&state(SessionState::Idle), 9)).unwrap();
    assert!(
        !wire.contains("sk-123") && !wire.contains("read_file") && !wire.contains("secret"),
        "{wire}"
    );
}

#[test]
fn a_conversion_the_document_budget_refused_fails_with_its_own_reason() {
    let convert = |output: &str| {
        said(SessionEvent::ToolCallFinished {
            call_id: "d1".into(),
            tool_name: "document_convert".into(),
            output: output.into(),
            is_error: true,
            images: Vec::new(),
            artifacts: Vec::new(),
        })
    };
    let failed = Some(Outcome::Failed);
    for (output, reason) in [
        (
            format!(
                "{}the server allows 1 at once",
                sven_vocab::DOCUMENT_BUDGET_REFUSED
            ),
            FailureReason::DocumentBudget,
        ),
        (
            "The conversion failed: cannot read a.pdf".to_string(),
            FailureReason::ToolError,
        ),
    ] {
        let mut tracker = ActivityTracker::new();
        let kinds = feed(
            &mut tracker,
            &[state(SessionState::Running), call("d1"), convert(&output)],
        );
        assert_eq!(kinds[4], (ActivityKind::ToolEnded, failed, Some(reason)));
    }
    assert_eq!(
        serde_json::to_string(&FailureReason::DocumentBudget).unwrap(),
        r#""document_budget""#
    );
}

#[test]
fn sub_agents_and_waits_for_the_person_are_reported() {
    let mut tracker = ActivityTracker::new();
    let started = said(SessionEvent::SubagentStarted {
        call_id: "t1".into(),
        handle_id: "h1".into(),
        description: "d".into(),
        prompt: "p".into(),
        workdir: None,
    });
    let mut all = feed(
        &mut tracker,
        &[state(SessionState::Running), call("t1"), started],
    );
    let status = tracker.status(ClientKind::Machine, "9.1.0", 3, None);
    assert_eq!((status.subagents_active, status.executions_active), (1, 1));
    all.extend(
        tracker
            .observe(
                &said(SessionEvent::SubagentEvent {
                    call_id: "t1".into(),
                    handle_id: "h1".into(),
                    update: SubagentUpdate::Failed { reason: "x".into() },
                }),
                4,
            )
            .into_iter()
            .map(|a| (a.kind, a.outcome, a.reason)),
    );
    assert_eq!(
        &all[4..],
        [
            (K::SubagentStarted, None, None),
            (
                K::SubagentEnded,
                Some(Outcome::Failed),
                Some(FailureReason::SubagentError)
            ),
        ]
    );
    let asked = tracker.observe(
        &said(SessionEvent::Question {
            id: "q".into(),
            questions: vec!["?".into()],
            link: None,
        }),
        5,
    );
    assert_eq!(asked[0].kind, K::AwaitingInput);
    let approval = tracker.observe(
        &ControlEvent::ToolNeedsApproval {
            session_id: session(),
            call_id: "c".into(),
            tool_name: "shell".into(),
            args: serde_json::Value::Null,
            answer_id: None,
            run: None,
        },
        6,
    );
    assert_eq!(approval[0].kind, K::AwaitingInput);
}

#[test]
fn status_says_what_is_active_and_telemetry_is_not_activity() {
    let mut tracker = ActivityTracker::new();
    let idle = tracker.status(ClientKind::Hosted, "9.1.0", 1, None);
    assert_eq!(idle.active, ActiveFlags::default());
    assert_eq!(idle.last_meaningful_activity_ms, None);
    tracker.observe(&state(SessionState::Running), 10);
    tracker.observe(&call("c1"), 20);
    tracker.observe(
        &ControlEvent::TerminalOutput {
            terminal_id: "t".into(),
            seq: 1,
            data: String::new(),
        },
        30,
    );
    tracker.background(session(), true, 40);
    let busy = tracker.status(ClientKind::Hosted, "9.1.0", 50, None);
    assert_eq!(
        busy.active,
        ActiveFlags {
            agent_task: true,
            tool: true,
            terminal: true,
            background: true,
        }
    );
    assert_eq!(busy.last_meaningful_activity_ms, Some(40));
    // Periodic and bookkeeping traffic moves nothing.
    for event in [
        said(SessionEvent::ModelWaiting {
            elapsed_secs: 5,
            phase: sven_vocab::ModelWaitPhase::Connecting,
        }),
        ControlEvent::SessionList {
            sessions: Vec::new(),
        },
        ControlEvent::SlashCommands {
            commands: Vec::new(),
        },
    ] {
        assert!(tracker.observe(&event, 1_000).is_empty());
    }
    tracker.background(session(), true, 1_000);
    let later = tracker.status(ClientKind::Hosted, "9.1.0", 2_000, None);
    assert_eq!(later.last_meaningful_activity_ms, Some(40));
    tracker.observe(
        &ControlEvent::TerminalExited {
            terminal_id: "t".into(),
            code: Some(0),
            reason: None,
        },
        3_000,
    );
    tracker.background(session(), false, 3_000);
    tracker.observe(&state(SessionState::Idle), 3_000);
    assert_eq!(
        tracker
            .status(ClientKind::Hosted, "9.1.0", 4_000, None)
            .active,
        ActiveFlags::default()
    );
}

/// The exact JSON a server reads: spelled out, not produced by the code.
#[test]
fn activity_and_status_are_spelled_as_a_server_reads_them() {
    let mut tracker = ActivityTracker::new();
    tracker.observe(&state(SessionState::Running), 1_000);
    let ended = tracker.observe(&state(SessionState::Cancelled), 3_000);
    let event = ControlEvent::Activity(ended.last().unwrap().clone());
    assert_eq!(
        serde_json::to_string(&event).unwrap(),
        format!(
            r#"{{"type":"activity","session_id":"{SESSION}","execution":1,"seq":4,"at_ms":3000,"kind":"execution_ended","outcome":"cancelled","duration_ms":2000}}"#
        )
    );
    let interrupted =
        ControlEvent::Activity(tracker.interrupted(session(), Operation::Tool, false, 5));
    assert_eq!(
        serde_json::to_string(&interrupted).unwrap(),
        format!(
            r#"{{"type":"activity","session_id":"{SESSION}","execution":0,"seq":5,"at_ms":5,"kind":"interrupted","outcome":"interrupted","reason":"host_restart","operation":"tool","resumable":false}}"#
        )
    );
    let status = tracker.status(
        ClientKind::Machine,
        "9.1.0",
        6,
        Some(ProcessResources::Available {
            cpu_millicores: 250,
            memory_bytes: 1024,
            processes: 3,
        }),
    );
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"contract":1,"version":"9.1.0","client":"machine","observed_at_ms":6,"last_meaningful_activity_ms":3000,"active":{"agent_task":false,"tool":false,"terminal":false,"background":false},"executions_active":0,"subagents_active":0,"process":{"state":"available","cpu_millicores":250,"memory_bytes":1024,"processes":3}}"#
    );
    let unmeasured = ProcessResources::Unavailable {
        reason: "unsupported_platform".into(),
    };
    assert_eq!(
        serde_json::to_string(&unmeasured).unwrap(),
        r#"{"state":"unavailable","reason":"unsupported_platform"}"#
    );
}

/// A reader of this release reading a later one: a kind, outcome or reason
/// it does not know is read as unknown, never a reason to drop the event.
#[test]
fn a_later_releases_activity_still_parses() {
    let later: ControlEvent = serde_json::from_str(&format!(
        r#"{{"type":"activity","session_id":"{SESSION}","execution":1,"seq":2,"at_ms":3,"kind":"planning","outcome":"paused","reason":"quota","extra":1}}"#
    ))
    .unwrap();
    let ControlEvent::Activity(activity) = later else {
        panic!("{later:?}");
    };
    assert_eq!(
        (activity.kind, activity.outcome, activity.reason),
        (
            K::Unknown,
            Some(Outcome::Unknown),
            Some(FailureReason::Unknown)
        )
    );
}
