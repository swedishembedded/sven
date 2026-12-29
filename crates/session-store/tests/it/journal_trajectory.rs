// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for turning the record of an agent
// conversation into material a model can learn from, for its clients. If your
// team needs expertise in agent trajectories as training and evaluation data
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Spec: a thread of a journal is an ATIF trajectory that says what the model
//! saw and did, when, and with which prompt and tools; it marks what a fork
//! took over, leaves out what a loop run's agents did on `main` before nested threads
//! (a journal written earlier), keeps a nested thread's turns, names each gap,
//! and is the same document each time it is made.

use atif::{StepOrigin, TraceStep};
use serde_json::{json, Value};
use sven_journal::{read, Body, Content, Journal, JournalReader, Kept, Role, Writer};
use sven_session_store::journal_trajectory::{
    thread_trajectory, threads, GapKind, GapPart, ThreadTrajectory,
};
use sven_session_store::LongOutputs;
use sven_vocab::ledger::RequestBreakdown;
use sven_vocab::served_prompt::ServedPrompt;
use sven_vocab::{
    CompactionStrategyUsed, ReplyFinish, SampledCall, SampledReply, SessionEvent, SubagentUpdate,
};

const CONVERSATION: &str = "c1";

fn reply(reasoning: &str, text: &str, calls: &[(&str, &str)]) -> SessionEvent {
    SessionEvent::ReplyFiled(SampledReply {
        text: text.into(),
        reasoning: reasoning.into(),
        calls: calls
            .iter()
            .map(|(id, arguments)| SampledCall {
                id: (*id).into(),
                name: "shell".into(),
                arguments: (*arguments).into(),
            })
            .collect(),
        sampled: None,
        finish: ReplyFinish::Stop,
    })
}

fn result(call_id: &str, output: &str, is_error: bool) -> SessionEvent {
    SessionEvent::ToolCallFinished {
        call_id: call_id.into(),
        tool_name: "shell".into(),
        output: output.into(),
        is_error,
        images: Vec::new(),
        artifacts: Vec::new(),
    }
}

fn asked_with(system: &str) -> SessionEvent {
    asked_offering(system, &["shell"])
}

fn definition(name: &str) -> Value {
    json!({"name": name, "description": format!("Runs {name}."), "parameters": {}})
}

fn asked_offering(system: &str, tools: &[&str]) -> SessionEvent {
    SessionEvent::TokenUsage {
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        cache_read_total: 0,
        cache_write_total: 0,
        max_tokens: 0,
        max_output_tokens: 0,
        cost_usd: None,
        breakdown: Some(Box::new(RequestBreakdown {
            requested_model: Some("m1".into()),
            served: Some(ServedPrompt {
                sha256: "00".into(),
                system: Some(vec![system.into()]),
                tools: Some(tools.iter().map(|t| format!("digest of {t}")).collect()),
                tool_definitions: tools.iter().map(|t| definition(t)).collect(),
            }),
            ..RequestBreakdown::default()
        })),
    }
}

fn person(journal: &Journal, words: &str) {
    journal.record(Body::message(Role::User, words)).unwrap();
}

struct Recorded {
    dir: tempfile::TempDir,
    journal: Journal,
}

impl Recorded {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = std::sync::atomic::AtomicU64::new(1_766_000_000_000);
        let journal = Journal::open(dir.path(), CONVERSATION, Writer::host("run"))
            .unwrap()
            .with_clock(std::sync::Arc::new(move || {
                clock.fetch_add(1_000, std::sync::atomic::Ordering::Relaxed)
            }));
        Self { dir, journal }
    }

    fn events(&self, events: impl IntoIterator<Item = SessionEvent>) {
        for event in events {
            self.journal.record_event(&event).unwrap();
        }
    }

    fn thread(&self, thread: &str) -> Option<ThreadTrajectory> {
        let entries = read(self.dir.path(), CONVERSATION).unwrap();
        let reader = JournalReader::new(self.dir.path(), CONVERSATION);
        thread_trajectory(&entries, thread, &mut |_, content| reader.kept(content)).unwrap()
    }
}

fn said(step: &TraceStep) -> String {
    serde_json::to_value(&step.message)
        .unwrap()
        .as_str()
        .unwrap_or("(parts)")
        .to_string()
}

/// Each step as (source, words).
fn told(made: &ThreadTrajectory) -> Vec<(StepOrigin, String)> {
    made.trajectory
        .steps
        .iter()
        .map(|s| (s.source, said(s)))
        .collect()
}

#[test]
fn a_turn_reads_back_as_the_model_saw_it() {
    let recorded = Recorded::new();
    let long = "line\n".repeat(10_000);
    person(&recorded.journal, "what fails?");
    recorded.events([
        reply("look first", "Let me look.", &[("a", "{\"cmd\":\"make\"}")]),
        asked_with("be exact"),
        SessionEvent::ResultShown {
            call_id: "a".into(),
            shown: "line (cut)".into(),
            raw: Some(long.clone()),
            is_error: true,
            record: None,
        },
        result("a", &long, true),
        reply("", "The build fails.", &[]),
        SessionEvent::TurnComplete,
    ]);
    let made = recorded.thread("main").unwrap();
    atif::validate_trajectory(&made.trajectory).unwrap();

    assert_eq!(
        told(&made),
        [
            (StepOrigin::User, "what fails?".into()),
            (StepOrigin::Agent, "Let me look.".into()),
            (StepOrigin::Agent, "The build fails.".into()),
        ]
    );
    let acted = &made.trajectory.steps[1];
    assert_eq!(acted.reasoning_content.as_deref(), Some("look first"));
    assert_eq!(acted.model_name.as_deref(), Some("m1"));
    assert_eq!(acted.timestamp.as_deref(), Some("2025-12-17T19:33:21.000Z"));
    let acted = serde_json::to_value(acted).unwrap();
    assert_eq!(acted["tool_calls"][0]["arguments"], json!({"cmd": "make"}));
    let observed = &acted["observation"]["results"][0];
    assert_eq!(observed["content"], "line (cut)", "what the model saw");
    assert_eq!(observed["extra"]["sven"]["raw_output"], long);
    assert_eq!(observed["extra"]["is_error"], true);
    let mut sent = acted["metrics"]["extra"]["sven"].clone();
    let digests = sent.as_object_mut().unwrap().remove("tool_digests");
    assert_eq!(digests.unwrap().as_array().unwrap().len(), 1);
    assert_eq!(
        sent,
        json!({"system_prompt": ["be exact"], "tool_definitions": [definition("shell")]})
    );
    assert_eq!(
        acted["metrics"].as_object().unwrap().len(),
        1,
        "no token count, id or log-probability is made up"
    );
    let agent = &made.trajectory.agent;
    assert_eq!(agent.model_name.as_deref(), Some("m1"));
    assert_eq!(
        agent.tool_definitions.as_ref().unwrap(),
        &[atif::function_tool("shell", "Runs shell.", &json!({}))]
    );
    assert_eq!(made.gaps, []);

    let again = recorded.thread("main").unwrap();
    assert_eq!(made.trajectory, again.trajectory, "the same document");
}

/// Tools join a conversation as the model loads them and leave when a last
/// request offers none: a step is learned from with the tools it had.
#[test]
fn each_step_says_which_tools_it_was_offered() {
    let recorded = Recorded::new();
    person(&recorded.journal, "write it down");
    let call = |id: &str| reply("", "", &[(id, "{}")]);
    recorded.events([
        call("a"),
        asked_offering("s", &["tools"]),
        result("a", "loaded", false),
        call("b"),
        asked_offering("s", &["tools", "write"]),
        result("b", "written", false),
        call("c"),
        asked_offering("s", &["tools", "write"]),
        result("c", "written", false),
        reply("", "Done.", &[]),
        asked_offering("s", &[]),
        SessionEvent::TurnComplete,
    ]);
    let made = recorded.thread("main").unwrap().trajectory;
    let sent: Vec<Value> = made.steps[1..]
        .iter()
        .map(|step| {
            step.metrics
                .as_ref()
                .and_then(|m| m.extra.as_ref())
                .map_or(Value::Null, |extra| extra["sven"].clone())
        })
        .collect();
    let digests = |step: usize| sent[step]["tool_digests"].as_array().unwrap().clone();
    assert_eq!(digests(0).len(), 1);
    assert_eq!(sent[0]["tool_definitions"], json!([definition("tools")]));
    assert_eq!(
        digests(1)[0],
        digests(0)[0],
        "a digest names one definition"
    );
    assert_eq!(digests(1).len(), 2);
    assert_eq!(sent[1]["tool_definitions"], json!([definition("write")]));
    assert_eq!(sent[2], Value::Null, "nothing changed");
    assert_eq!(digests(3), Vec::<Value>::new());
    assert_eq!(sent[3].get("tool_definitions"), None);

    let all = made.agent.tool_definitions.unwrap();
    let names: Vec<&str> = all
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["tools", "write"],
        "every tool it had, as first offered"
    );
}

#[test]
fn a_compaction_and_a_fork_are_marked() {
    let recorded = Recorded::new();
    person(&recorded.journal, "one");
    recorded.events([reply("", "first", &[]), asked_with("s")]);
    recorded.events([SessionEvent::ContextCompacted {
        tokens_before: 900,
        tokens_after: 90,
        strategy: CompactionStrategyUsed::Fork,
        summary: Some("notes so far".into()),
        turn: 0,
    }]);
    person(&recorded.journal, "two");
    recorded.events([reply("", "second", &[])]);
    let main = recorded.thread("main").unwrap();
    let words: Vec<String> = main.trajectory.steps.iter().map(said).collect();
    assert_eq!(words[0..2], ["one", "first"]);
    let marker = serde_json::to_value(&main.trajectory.steps[2]).unwrap();
    assert_eq!(marker["extra"]["context_management"]["type"], "compaction");
    assert_eq!(words[3..], ["notes so far", "two", "second"]);

    // The person goes back to after their first exchange.
    let fork = recorded.journal.fork(2).unwrap();
    person(&recorded.journal, "two, otherwise");
    recorded.events([reply("", "other", &[])]);
    let forked = recorded.thread(&fork).unwrap();
    let copied: Vec<(String, bool)> = forked
        .trajectory
        .steps
        .iter()
        .map(|s| (said(s), s.is_copied_context == Some(true)))
        .collect();
    assert_eq!(
        copied,
        [
            ("one".into(), true),
            ("first".into(), true),
            ("two, otherwise".into(), false),
            ("other".into(), false)
        ]
    );
    assert_eq!(
        recorded.thread("main").unwrap().trajectory,
        main.trajectory,
        "the parent is not changed"
    );
}

#[test]
fn a_delegated_agent_has_its_own_and_a_loop_runs_agents_are_left_out() {
    let recorded = Recorded::new();
    recorded.journal.answering(Some("answer-1".into()));
    person(&recorded.journal, "delegate it");
    recorded.events([
        reply("", "", &[("t", "{}")]),
        SessionEvent::SubagentStarted {
            handle_id: "h1".into(),
            description: "d".into(),
            prompt: "count them".into(),
            call_id: "t".into(),
            workdir: None,
        },
        SessionEvent::SubagentEvent {
            handle_id: "h1".into(),
            call_id: "t".into(),
            update: SubagentUpdate::Finished {
                final_text: "three".into(),
            },
        },
    ]);
    // A run on the same thread, whose agents name no answer.
    let run = recorded.journal.on_thread("main");
    run.record(Body::RunStarted {
        run: "r1".into(),
        plan_digest: "p".into(),
        bundle_digest: None,
        input_digest: "i".into(),
    })
    .unwrap();
    run.record_event(&reply("", "the run's agent", &[]))
        .unwrap();
    recorded.events([result("t", "three", false), reply("", "Three.", &[])]);

    let main = recorded.thread("main").unwrap();
    assert_eq!(
        told(&main),
        [
            (StepOrigin::User, "delegate it".into()),
            (StepOrigin::Agent, String::new()),
            (StepOrigin::Agent, "Three.".into()),
        ]
    );
    let entries = read(recorded.dir.path(), CONVERSATION).unwrap();
    assert_eq!(threads(&entries), ["main", "agent-h1"]);
    let delegated = recorded.thread("agent-h1").unwrap();
    assert_eq!(
        told(&delegated),
        [
            (StepOrigin::User, "count them".into()),
            (StepOrigin::Agent, "three".into())
        ]
    );
    assert_eq!(delegated.gaps[0].kind, GapKind::NoRequestContext);
}

#[test]
fn a_nested_step_thread_is_a_trajectory_of_its_own_and_main_has_none_of_it() {
    let recorded = Recorded::new();
    recorded.journal.answering(Some("answer-1".into()));
    person(&recorded.journal, "run the loop");
    recorded.events([reply("", "Started.", &[])]);
    // The run's agent writes as the host, naming no answer, while the run
    // goes: on a thread of its own it is not left out (NST-6).
    let run = recorded.journal.on_thread("main");
    run.record(Body::RunStarted {
        run: "r1".into(),
        plan_digest: "p".into(),
        bundle_digest: None,
        input_digest: "i".into(),
    })
    .unwrap();
    let step = recorded.journal.on_thread("step-r1-work");
    step.record(Body::ThreadOpened {
        thread: "step-r1-work".into(),
        parent: "main".into(),
        what: sven_journal::ThreadWhat::Step,
        opened_by: "work".into(),
        run: Some("r1".into()),
        step: Some("work".into()),
        item: None,
        attempt: Some(1),
        call: None,
    })
    .unwrap();
    step.record(Body::message(Role::User, "Do the work."))
        .unwrap();
    step.record_event(&reply("", "The work is done.", &[]))
        .unwrap();

    let main = recorded.thread("main").unwrap();
    assert_eq!(
        told(&main),
        [
            (StepOrigin::User, "run the loop".into()),
            (StepOrigin::Agent, "Started.".into()),
        ],
        "main holds no turn of the separate agent"
    );
    let entries = read(recorded.dir.path(), CONVERSATION).unwrap();
    assert_eq!(threads(&entries), ["main", "step-r1-work"]);
    let nested = recorded.thread("step-r1-work").unwrap();
    assert_eq!(
        told(&nested),
        [
            (StepOrigin::User, "Do the work.".into()),
            (StepOrigin::Agent, "The work is done.".into()),
        ]
    );
}

#[test]
fn what_is_not_there_is_said_where_it_is_missing() {
    let recorded = Recorded::new();
    recorded
        .journal
        .record(Body::Message {
            role: Role::User,
            content: Content::text("see"),
            reasoning: None,
            attachments: vec![Content::text("data:image/png;base64,iVBORw0KGgo=")],
            origin: None,
            by: None,
            files: Vec::new(),
            mentions: Vec::new(),
        })
        .unwrap();
    recorded.events([
        reply("", "", &[("a", "{}")]),
        asked_with(&"rules ".repeat(5_000)),
        SessionEvent::ToolCallFinished {
            call_id: "a".into(),
            tool_name: "screenshot".into(),
            output: "x".repeat(20_000),
            is_error: false,
            images: vec![sven_vocab::ToolImage {
                media_type: "image/png".into(),
                data: "iVBORw0KGgoB".into(),
            }],
            artifacts: Vec::new(),
        },
        reply("", "done", &[]),
        SessionEvent::EventsDropped { count: 2 },
    ]);
    let whole = recorded.thread("main").unwrap();
    assert_eq!(
        whole.images.len(),
        2,
        "the person's and the tool's, as files"
    );
    let returned = serde_json::to_value(&whole.trajectory.steps[1]).unwrap();
    let shown = &returned["observation"]["results"][0]["content"];
    assert_eq!(shown[1]["source"]["path"], whole.images[1].path);
    assert_eq!(
        whole.gaps.iter().map(|g| g.kind).collect::<Vec<_>>(),
        [GapKind::EventsDropped]
    );

    let entries = read(recorded.dir.path(), CONVERSATION).unwrap();
    let absent = thread_trajectory(&entries, "main", &mut |_, content| {
        Ok(match content {
            Content::Inline { text } => Kept::Text(text.clone()),
            Content::Stored { digest, bytes } => Kept::Removed {
                digest: digest.clone(),
                bytes: *bytes,
            },
            other => panic!("{other:?}"),
        })
    })
    .unwrap()
    .unwrap();
    type Said<'a> = (GapKind, Option<GapPart>, Option<&'a str>, Option<u64>);
    let gaps: Vec<Said> = absent
        .gaps
        .iter()
        .map(|g| (g.kind, g.part, g.entry.as_deref(), g.step))
        .collect();
    let missing = |part, entry, step| {
        let kind = GapKind::ContentNotReceived;
        (kind, Some(part), Some(entry), Some(step))
    };
    assert_eq!(
        gaps,
        [
            missing(GapPart::Attachment, "c1#1", 1),
            // Of the reply it was sent for, not of what came after.
            missing(GapPart::SystemPrompt, "c1#3", 2),
            missing(GapPart::Shown, "c1#4", 2),
            missing(GapPart::Image, "c1#4", 2),
            (GapKind::EventsDropped, None, Some("c1#6"), Some(3)),
        ]
    );
    let result: Value = serde_json::to_value(&absent.trajectory.steps[1]).unwrap();
    assert_eq!(
        result["observation"]["results"][0]["content"],
        "[content not held by the record]"
    );
}

#[test]
fn a_thread_no_agent_answered_on_is_none() {
    let recorded = Recorded::new();
    person(&recorded.journal, "hello?");
    assert!(recorded.thread("main").is_none());
}

/// Call `id`, whose command wrote `output` and whose model saw its end.
fn long_result(recorded: &Recorded, id: &str, output: &str) {
    recorded
        .journal
        .record(Body::ToolResult {
            call_id: id.into(),
            tool: "shell".into(),
            is_error: false,
            output: Content::text(output),
            shown: Some(Content::text("the end")),
            images: Vec::new(),
            artifacts: Vec::new(),
            cut: None,
            file: None,
            failure: None,
            entities: Vec::new(),
        })
        .unwrap();
}

/// A long output is copied into the document from its file: the same bytes as
/// if it had been held, and a gap when it is damaged.
#[test]
fn a_long_output_is_in_the_document_whole_without_being_held() {
    let output: String = (0..60_000)
        .map(|i| format!("{i} \"quoted\" \\ h\u{f6}st\t\u{1}\u{8}\u{c}\u{1f}\u{7f}\r\n"))
        .collect();
    let recorded = Recorded::new();
    person(&recorded.journal, "build it");
    recorded.events([reply("", "", &[("k", "{}")])]);
    long_result(&recorded, "k", &output);
    let entries = read(recorded.dir.path(), CONVERSATION).unwrap();
    let reader = JournalReader::new(recorded.dir.path(), CONVERSATION);
    let outputs = LongOutputs::new(&reader);
    let made = || {
        thread_trajectory(&entries, "main", &mut |part, c| outputs.kept(part, c))
            .unwrap()
            .unwrap()
    };

    let marked = made();
    let held = serde_json::to_string(&marked.trajectory).unwrap();
    assert!(
        held.len() < 10_000,
        "the output is not held: {}",
        held.len()
    );
    let mut document = Vec::new();
    outputs.write(&marked.trajectory, &mut document).unwrap();
    let whole = recorded.thread("main").unwrap().trajectory;
    assert_eq!(
        whole.steps[1].observation.as_ref().unwrap().results[0].raw_output(),
        Some(output.as_str())
    );
    assert!(document == serde_json::to_vec(&whole).unwrap());

    let Body::ToolResult {
        output: Content::Stored { digest, .. },
        ..
    } = &entries[2].body
    else {
        panic!("{:?}", entries[2]);
    };
    std::fs::write(reader.payload_path(digest).unwrap(), "other").unwrap();
    let gaps = made().gaps;
    assert!(
        gaps.iter()
            .any(|g| g.kind == GapKind::ContentDamaged && g.part == Some(GapPart::Output)),
        "{gaps:?}"
    );
}

/// What a background command wrote, or one that was cut off before its call
/// was answered, is the output of its call; what the disk had no room for is
/// a gap.
#[test]
fn what_a_command_wrote_without_a_result_is_its_calls_output() {
    let recorded = Recorded::new();
    let wrote = |id: &str, output: &str, cut| {
        recorded
            .journal
            .record(Body::CommandOutput {
                call_id: id.into(),
                tool: "shell".into(),
                output: Content::text(output),
                cut,
            })
            .unwrap();
    };
    person(&recorded.journal, "go");
    recorded.events([reply("", "", &[("job", "{}"), ("cut", "{}")])]);
    recorded.events([result("job", "Started background job 1", false)]);
    wrote("cut", "half a build", None);
    recorded.events([result("cut", "stopped: the turn was cancelled", true)]);
    let room = sven_vocab::OutputCut {
        total_bytes: 99,
        kept_bytes: 9,
        rest: "not kept".into(),
    };
    wrote("job", "listening", Some(room));

    let made = recorded.thread("main").unwrap();
    let results = &made.trajectory.steps[1]
        .observation
        .as_ref()
        .unwrap()
        .results;
    let raw: Vec<Option<&str>> = results.iter().map(|r| r.raw_output()).collect();
    assert_eq!(raw, [Some("listening"), Some("half a build")]);
    let cut: Vec<_> = made
        .gaps
        .iter()
        .filter(|g| g.kind == GapKind::ToolOutputCut)
        .collect();
    assert_eq!(cut.len(), 1);
}
