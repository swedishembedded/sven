// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The journal's specification (SL-SPEC-002 section 4), as its tests: one
//! append-only record per conversation, entries that never change, large
//! content by digest, unknown kinds skipped, and the chat rebuilt from the
//! stored file alone.

use std::path::Path;
use std::sync::Arc;

use sven_journal::{
    chat, read, Body, ChatItem, Content, Entry, EntryId, Journal, Role, ThreadWhat, Writer,
    INLINE_LIMIT, MAIN_THREAD,
};
use sven_vocab::goal::{Goal, GoalStatus, GoalUpdate};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::{ModelWaitPhase, ReplyFinish, SampledCall, SampledReply, SessionEvent, ToolCall};

const CONVERSATION: &str = "0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f";

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("host-run-1"))
        .unwrap()
        .with_clock(Arc::new(|| 1_766_000_000_000))
}

fn reply(text: &str, calls: &[(&str, &str, &str)]) -> SessionEvent {
    SessionEvent::ReplyFiled(SampledReply {
        text: text.into(),
        reasoning: String::new(),
        calls: calls
            .iter()
            .map(|(id, name, arguments)| SampledCall {
                id: (*id).into(),
                name: (*name).into(),
                arguments: (*arguments).into(),
            })
            .collect(),
        sampled: None,
        finish: ReplyFinish::Stop,
    })
}

fn finished(call_id: &str, output: &str) -> SessionEvent {
    SessionEvent::ToolCallFinished {
        call_id: call_id.into(),
        tool_name: "shell".into(),
        output: output.into(),
        is_error: false,
        images: Vec::new(),
        artifacts: Vec::new(),
    }
}

/// One ordinary turn as the kernel streams it: deltas and progress around
/// the parts that complete.
fn a_turn() -> Vec<SessionEvent> {
    vec![
        SessionEvent::ModelWaiting {
            elapsed_secs: 3,
            phase: ModelWaitPhase::AwaitingFirstToken,
        },
        SessionEvent::TextDelta("Let me ".into()),
        SessionEvent::TextDelta("look.".into()),
        SessionEvent::TextComplete("Let me look.".into()),
        SessionEvent::ToolCallStarted(ToolCall {
            id: "call-1".into(),
            name: "shell".into(),
            args: serde_json::json!({"command": "ls"}),
        }),
        reply(
            "Let me look.",
            &[("call-1", "shell", r#"{"command":"ls"}"#)],
        ),
        SessionEvent::ToolProgress {
            call_id: "call-1".into(),
            message: "running".into(),
        },
        finished("call-1", "Cargo.toml\nsrc\n"),
        SessionEvent::TextDelta("Two entries.".into()),
        reply("Two entries.", &[]),
        SessionEvent::TurnComplete,
    ]
}

/// The chat as a person reads it, one line per item.
fn rendered(journal_root: &Path) -> Vec<String> {
    let entries = read(journal_root, CONVERSATION).unwrap();
    chat(&entries, MAIN_THREAD)
        .iter()
        .map(|item| match item {
            ChatItem::Message { role, content, .. } => format!("{role:?}: {}", text(content)),
            ChatItem::Tool {
                tool,
                arguments,
                result,
                ..
            } => format!(
                "{tool} {} -> {}",
                text(arguments),
                result
                    .as_ref()
                    .map_or("(running)".into(), |r| text(&r.output))
            ),
            ChatItem::Question { questions, .. } => format!("? {}", questions.join(" / ")),
            ChatItem::Compaction { summary, .. } => {
                format!(
                    "compacted: {}",
                    summary.as_ref().map(text).unwrap_or_default()
                )
            }
        })
        .collect()
}

fn text(content: &Content) -> String {
    match content {
        Content::Inline { text } => text.clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_turn_is_journaled_once_and_the_chat_is_rebuilt_from_the_stored_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal
        .record(Body::message(Role::User, "what is here?"))
        .unwrap();
    for event in a_turn() {
        journal.record_event(&event).unwrap();
    }
    drop(journal);

    // JNL-6: the stored file alone gives the chat.
    assert_eq!(
        rendered(dir.path()),
        [
            "User: what is here?",
            "Assistant: Let me look.",
            "shell {\"command\":\"ls\"} -> Cargo.toml\nsrc\n",
            "Assistant: Two entries.",
        ]
    );

    // JNL-1 and JNL-7: one entry per completed part, numbered from 1 with no
    // gap, each naming its conversation, thread, writer and time; no delta,
    // progress or waiting notice is an entry.
    let entries = read(dir.path(), CONVERSATION).unwrap();
    let kinds: Vec<&str> = entries.iter().map(|e| e.body.kind()).collect();
    assert_eq!(
        kinds,
        [
            "message",
            "message",
            "tool_call",
            "tool_result",
            "message",
            "turn_ended"
        ]
    );
    for (i, entry) in entries.iter().enumerate() {
        assert_eq!(entry.seq, i as u64 + 1);
        assert_eq!(entry.conversation, CONVERSATION);
        assert_eq!(entry.thread, MAIN_THREAD);
        assert_eq!(entry.writer, Writer::host("host-run-1"));
        assert_eq!(entry.at_ms, 1_766_000_000_000);
    }

    // Every entry is addressable by a stable id, and found by it.
    let id: EntryId = format!("{CONVERSATION}#3").parse().unwrap();
    assert_eq!(id, entries[2].id());
    let found = Journal::open(dir.path(), CONVERSATION, Writer::host("host-run-2"))
        .unwrap()
        .get(&id)
        .unwrap();
    assert_eq!(found.as_ref(), Some(&entries[2]));
}

#[test]
fn entries_never_change_and_a_reopened_journal_continues_the_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record(Body::message(Role::User, "first")).unwrap();
    drop(journal);
    let file = dir.path().join(CONVERSATION).join("journal.jsonl");
    let written = std::fs::read(&file).unwrap();

    // A crash in the middle of a write leaves a torn line; it is cut away,
    // and nothing whole is lost.
    let mut torn = written.clone();
    torn.extend_from_slice(br#"{"conversation":"0b5f"#);
    std::fs::write(&file, &torn).unwrap();

    let journal = Journal::open(dir.path(), CONVERSATION, Writer::host("host-run-2")).unwrap();
    let second = journal.record(Body::message(Role::User, "second")).unwrap();
    drop(journal);

    assert_eq!(second.seq, 2, "the next host run continues the numbering");
    let after = std::fs::read(&file).unwrap();
    assert!(
        after.starts_with(&written),
        "JNL-2: what was written stays as it was"
    );
    let entries = read(dir.path(), CONVERSATION).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].writer, Writer::host("host-run-2"));
}

#[test]
fn a_kind_of_a_later_release_is_skipped_and_this_releases_entries_read_as_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let conversation_dir = dir.path().join(CONVERSATION);
    std::fs::create_dir_all(&conversation_dir).unwrap();
    // Literal lines: one as this release writes a message, one of a kind a
    // later release adds.
    let lines = [
        r#"{"conversation":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","thread":"main","seq":1,"writer":{"kind":"host","id":"r1"},"at_ms":5,"body":{"kind":"message","role":"user","content":{"form":"inline","text":"hi"}}}"#,
        r#"{"conversation":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","thread":"main","seq":2,"writer":{"kind":"server","id":"s1"},"at_ms":6,"body":{"kind":"hologram_projected","angle":42}}"#,
    ];
    std::fs::write(
        conversation_dir.join("journal.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();

    let entries = read(dir.path(), CONVERSATION).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].body, Body::Unknown);
    assert_eq!(rendered(dir.path()), ["User: hi"]);
    // JNL-8: what this release writes is the literal line above.
    assert_eq!(serde_json::to_string(&entries[0]).unwrap(), lines[0]);

    // The next entry follows the unknown one; nothing is renumbered.
    let journal = open(dir.path());
    assert_eq!(
        journal
            .record(Body::message(Role::User, "again"))
            .unwrap()
            .seq,
        3
    );
}

/// A run's progress of a kind a later release adds (a harness event this
/// release does not know) reads as progress of an unknown event, not as a
/// damaged journal, and the entries after it are read.
#[test]
fn a_harness_event_of_a_later_release_is_progress_of_an_unknown_event() {
    let dir = tempfile::tempdir().unwrap();
    let conversation_dir = dir.path().join(CONVERSATION);
    std::fs::create_dir_all(&conversation_dir).unwrap();
    let lines = [
        r#"{"conversation":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","thread":"main","seq":1,"writer":{"kind":"host","id":"r1"},"at_ms":5,"body":{"kind":"run_progress","run":"run-1","event":{"event":"hologram_projected","angle":42}}}"#,
        r#"{"conversation":"0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f","thread":"main","seq":2,"writer":{"kind":"host","id":"r1"},"at_ms":6,"body":{"kind":"message","role":"user","content":{"form":"inline","text":"hi"}}}"#,
    ];
    std::fs::write(
        conversation_dir.join("journal.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();

    let entries = read(dir.path(), CONVERSATION).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].body,
        Body::RunProgress {
            run: "run-1".into(),
            event: sven_vocab::HarnessEvent::Unknown,
        }
    );
    assert_eq!(rendered(dir.path()), ["User: hi"]);
}

#[test]
fn large_content_is_stored_once_by_digest_and_referenced() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let output = "x".repeat(INLINE_LIMIT + 1);
    journal
        .record_event(&reply("", &[("call-9", "shell", "{}")]))
        .unwrap();
    journal.record_event(&finished("call-9", &output)).unwrap();
    journal.record_event(&finished("call-9", &output)).unwrap();

    let entries = read(dir.path(), CONVERSATION).unwrap();
    let Body::ToolResult { output: stored, .. } = &entries[1].body else {
        panic!("a tool result: {:?}", entries[1].body)
    };
    let Content::Stored { digest, bytes } = stored else {
        panic!("JNL-4: kept by digest, not inline: {stored:?}")
    };
    assert_eq!(*bytes, output.len() as u64);
    assert_eq!(journal.content(stored).unwrap().as_deref(), Some(&*output));
    let payloads: Vec<_> = std::fs::read_dir(dir.path().join(CONVERSATION).join("payloads"))
        .unwrap()
        .collect();
    assert_eq!(payloads.len(), 1, "the same content is stored once");
    let line_len = std::fs::read_to_string(dir.path().join(CONVERSATION).join("journal.jsonl"))
        .unwrap()
        .lines()
        .map(str::len)
        .max()
        .unwrap();
    assert!(
        line_len < 1024,
        "{line_len} bytes in one line, digest {digest}"
    );
}

#[test]
fn a_harness_run_is_journaled_as_run_step_attempt_gate_and_end() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let harness = |event| SessionEvent::Harness {
        run_id: "run-7".into(),
        event,
    };
    for event in [
        HarnessEvent::Started {
            plan_digest: "plan".into(),
            bundle_digest: None,
            input_digest: "in".into(),
        },
        HarnessEvent::StepStarted {
            step: "implement".into(),
            primitive: "agent".into(),
        },
        HarnessEvent::StepCompleted {
            step: "implement".into(),
            call_id: None,
            duration_ms: 12,
        },
        HarnessEvent::GateEvaluated {
            step: "tests".into(),
            passed: false,
            kind: "command".into(),
            exit_code: Some(1),
        },
        HarnessEvent::Published {
            step: "report".into(),
            task: "report".into(),
            files: vec![sven_vocab::harness::PublishedFile {
                path: "out/report.pdf".into(),
                digest: "sha256:ab".into(),
            }],
        },
        HarnessEvent::Completed {
            outcome: serde_json::json!({"ok": true}),
        },
    ] {
        journal.record_event(&harness(event)).unwrap();
    }
    let kinds: Vec<String> = read(dir.path(), CONVERSATION)
        .unwrap()
        .iter()
        .map(|e| e.body.kind().to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "run_started",
            "step_started",
            "attempt_ended",
            "gate_verdict",
            "artifact_published",
            "run_ended"
        ]
    );
}

#[test]
fn a_goal_is_journaled_as_set_changed_and_met() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let mut goal = Goal::new("g1".into(), "make the tests pass".into(), Some(5), None);
    let update = |goal: Option<Goal>| {
        SessionEvent::GoalUpdated(Box::new(GoalUpdate {
            goal,
            note: String::new(),
        }))
    };
    journal.record_event(&update(Some(goal.clone()))).unwrap();
    goal.turns_used = 1;
    journal.record_event(&update(Some(goal.clone()))).unwrap();
    goal.status = GoalStatus::Completed;
    journal.record_event(&update(Some(goal.clone()))).unwrap();
    journal.record_event(&update(None)).unwrap();
    let kinds: Vec<String> = read(dir.path(), CONVERSATION)
        .unwrap()
        .iter()
        .map(|e| e.body.kind().to_string())
        .collect();
    assert_eq!(
        kinds,
        ["goal_set", "goal_changed", "goal_met", "goal_cleared"]
    );
}

#[test]
fn a_forked_thread_reads_its_parent_up_to_the_fork_and_the_parent_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record(Body::message(Role::User, "one")).unwrap();
    let fork_point = journal.record(Body::message(Role::User, "two")).unwrap();
    journal.record(Body::message(Role::User, "three")).unwrap();
    journal
        .record(Body::ThreadForked {
            thread: "edit-1".into(),
            from_thread: MAIN_THREAD.into(),
            after: Some(fork_point.id()),
        })
        .unwrap();
    let edited = journal.on_thread("edit-1");
    edited
        .record(Body::message(Role::User, "two, differently"))
        .unwrap();

    let entries: Vec<Entry> = read(dir.path(), CONVERSATION).unwrap();
    let texts = |thread| -> Vec<String> {
        chat(&entries, thread)
            .iter()
            .map(|item| match item {
                ChatItem::Message { content, .. } => text(content),
                other => format!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(texts(MAIN_THREAD), ["one", "two", "three"]);
    assert_eq!(texts("edit-1"), ["one", "two", "two, differently"]);
}

#[test]
fn a_delegated_agents_turns_go_to_their_own_thread_linked_to_the_parent() {
    use sven_vocab::SubagentUpdate;
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let update = |update| SessionEvent::SubagentEvent {
        call_id: "task-1".into(),
        handle_id: "h1".into(),
        update,
    };
    for event in [
        reply("", &[("task-1", "task", "{}")]),
        SessionEvent::SubagentStarted {
            call_id: "task-1".into(),
            handle_id: "h1".into(),
            description: "look".into(),
            prompt: "find the bug".into(),
            workdir: None,
        },
        update(SubagentUpdate::TextDelta("let me ".into())),
        update(SubagentUpdate::TextDelta("look".into())),
        update(SubagentUpdate::ToolCallStarted {
            id: "c1".into(),
            name: "grep".into(),
            args: serde_json::json!({"pattern": "bug"}),
        }),
        update(SubagentUpdate::ToolCallFinished {
            id: "c1".into(),
            name: "grep".into(),
            output: "src/lib.rs:3".into(),
            is_error: false,
        }),
        update(SubagentUpdate::Finished {
            final_text: "it is in lib.rs".into(),
        }),
        finished("task-1", "it is in lib.rs"),
    ] {
        journal.record_event(&event).unwrap();
    }

    let entries = read(dir.path(), CONVERSATION).unwrap();
    let opened = entries.iter().find_map(|e| match &e.body {
        Body::ThreadOpened {
            thread,
            parent,
            what,
            opened_by,
            call,
            ..
        } => Some((
            thread.clone(),
            parent.clone(),
            *what,
            opened_by.clone(),
            call.clone(),
        )),
        _ => None,
    });
    let (thread, parent, what, opened_by, call) =
        opened.expect("the delegated agent's thread is opened by a thread_opened entry (NST-2)");
    assert_eq!(parent, MAIN_THREAD);
    assert_eq!(what, ThreadWhat::Agent);
    assert_eq!(opened_by, "look", "the title is the task's description");
    assert_eq!(
        call.as_deref(),
        Some("task-1"),
        "the tool call that opened it"
    );
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e.body, Body::ThreadForked { .. })),
        "a delegated agent's thread is no fork: it keeps none of its parent"
    );
    let delegated: Vec<String> = chat(&entries, &thread)
        .iter()
        .map(|item| match item {
            ChatItem::Message { role, content, .. } => format!("{role:?}: {}", text(content)),
            ChatItem::Tool { tool, result, .. } => format!(
                "{tool} -> {}",
                result.as_ref().map(|r| text(&r.output)).unwrap_or_default()
            ),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        delegated,
        [
            "User: find the bug",
            "Assistant: let me look",
            "grep -> src/lib.rs:3",
            "Assistant: it is in lib.rs"
        ]
    );
    let parent: Vec<String> = chat(&entries, MAIN_THREAD)
        .into_iter()
        .map(|item| match item {
            ChatItem::Tool { tool, .. } => tool,
            _ => "other".to_string(),
        })
        .collect();
    assert_eq!(parent, ["task"], "the parent keeps only its own call");
}

/// A front learns of an entry through the hook, whichever clone wrote it, and
/// only once the entry can be read back.
#[test]
fn every_append_tells_the_hook_after_the_entry_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let (told, seen) = std::sync::mpsc::channel();
    let reader = journal.reader();
    journal.on_appended(move || {
        told.send(reader.entries().unwrap().len()).unwrap();
    });
    journal.record(Body::message(Role::User, "one")).unwrap();
    journal
        .on_thread("side")
        .record(Body::message(Role::User, "two"))
        .unwrap();
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn the_end_of_a_turn_and_a_change_of_model_or_mode_are_entries() {
    use sven_vocab::AgentMode;
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal
        .record_event(&SessionEvent::ModelChanged("p/m2".into()))
        .unwrap();
    journal
        .record_event(&SessionEvent::ModeChanged(AgentMode::Plan))
        .unwrap();
    journal
        .record_event(&SessionEvent::TextDelta("Half an ans".into()))
        .unwrap();
    journal
        .record_event(&SessionEvent::Aborted {
            partial_text: "Half an ans".into(),
        })
        .unwrap();
    drop(journal);
    let bodies: Vec<Body> = read(dir.path(), CONVERSATION)
        .unwrap()
        .into_iter()
        .map(|e| e.body)
        .collect();
    assert_eq!(
        bodies,
        [
            Body::SettingsChanged {
                model: Some("p/m2".into()),
                mode: None,
                by: None
            },
            Body::SettingsChanged {
                model: Some("p/m2".into()),
                mode: Some("plan".into()),
                by: None
            },
            Body::TurnEnded {
                stopped: true,
                partial: Some(Content::text("Half an ans")),
                context: None,
            },
        ]
    );
}

#[test]
fn the_objects_a_result_names_are_kept_with_it() {
    use sven_vocab::{EntityRef, ResultRecord};
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let entity = EntityRef {
        kind: "loop".into(),
        id: "l1".into(),
        title: "Code review".into(),
        summary: String::new(),
        state: String::new(),
        label: String::new(),
        fields: Vec::new(),
        actions: Vec::new(),
        link: None,
    };
    journal
        .record_event(&SessionEvent::ResultShown {
            call_id: "c1".into(),
            is_error: false,
            shown: "1 loop".into(),
            raw: None,
            record: Some(Box::new(ResultRecord {
                entities: vec![entity.clone()],
                ..ResultRecord::default()
            })),
        })
        .unwrap();
    journal.record_event(&finished("c1", "1 loop")).unwrap();
    drop(journal);
    let entries = read(dir.path(), CONVERSATION).unwrap();
    let Body::ToolResult { entities, .. } = &entries[0].body else {
        panic!("{:?}", entries[0].body)
    };
    assert_eq!(entities, &vec![entity]);
}

#[test]
fn an_event_is_written_on_the_thread_the_caller_names_and_a_subagent_there_is_its_child() {
    use sven_vocab::SubagentUpdate;
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    for event in [
        SessionEvent::SubagentStarted {
            call_id: "task-1".into(),
            handle_id: "h1".into(),
            description: "look".into(),
            prompt: "find the bug".into(),
            workdir: None,
        },
        SessionEvent::SubagentEvent {
            call_id: "task-1".into(),
            handle_id: "h1".into(),
            update: SubagentUpdate::Finished {
                final_text: "done".into(),
            },
        },
    ] {
        journal.record_event_in("step-a", &event, |_| {}).unwrap();
    }
    let entries = read(dir.path(), CONVERSATION).unwrap();
    let parent = entries.iter().find_map(|e| match &e.body {
        Body::ThreadOpened { parent, .. } => Some(parent.clone()),
        _ => None,
    });
    assert_eq!(
        parent.as_deref(),
        Some("step-a"),
        "a subagent that a step's agent starts is a child of the step's thread (NST-4)"
    );
    assert!(
        entries.iter().all(|e| e.thread != "step-a"),
        "only the subagent's own thread is written to: {entries:?}"
    );
}

#[test]
fn a_thread_opened_entry_reads_back_and_an_older_reader_skips_it() {
    let body = Body::ThreadOpened {
        thread: "step-1".into(),
        parent: MAIN_THREAD.into(),
        what: ThreadWhat::Step,
        opened_by: "Refactor".into(),
        run: Some("r1".into()),
        step: Some("refactor".into()),
        item: Some("a.rs".into()),
        attempt: Some(1),
        call: None,
    };
    let json = serde_json::to_value(&body).unwrap();
    assert_eq!(json["kind"], "thread_opened");
    assert_eq!(json["what"], "step");
    assert_eq!(json["opened_by"], "Refactor");
    assert!(json.get("call").is_none(), "an absent fact is not written");
    assert_eq!(serde_json::from_value::<Body>(json).unwrap(), body);
}
