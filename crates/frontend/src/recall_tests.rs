// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over long agent sessions then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec (SL-SPEC-002 D-11, CTX-1 to CTX-5; bench task SYS-01): after more
//! than twenty compactions and a restart, the model quotes the exact first
//! failing output by its id, without running the tool again, and is told
//! that the file it came from has changed since.
//!
//! A scripted model runs a failing test command and reads the report it came
//! from, then fills its window with build output until it has been compacted
//! more than twenty times, and rewrites the report. The host then restarts:
//! a new session, resumed from the compacted history, on the same journal.
//! The new model finds the failing call in the recall index the compactions
//! left and recalls it, and finds the read of the report, by now too old for
//! the index, by listing the journal, and recalls it too.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::controller::{SessionController, SessionOptions, SessionSpec};
use sven_bootstrap::{Config, RuntimeContext};
use sven_journal::{Body, Content, Journal, Writer};
use sven_machines::AgentEvent;
use sven_model::{CompletionRequest, Message, MessageContent, ModelProvider, ResponseEvent};
use sven_tool_api::PathScope;
use sven_vocab::AgentMode;
use tokio::sync::mpsc;

const CONVERSATION: &str = "sys-01";
const FAILING: &str =
    "test parse::numbers ... FAILED\nassertion `left == right` failed\n  left: 4\n right: 5\n";
const COMPACTIONS: usize = 21;
/// A hang guard, never a pass condition: every wait below ends on an event.
const HANG: Duration = Duration::from_secs(600);

/// What the scripted model does next, from the request it is sent.
type Script = dyn Fn(&CompletionRequest, usize) -> Vec<ResponseEvent> + Send + Sync;

struct Scripted {
    window: u32,
    script: Arc<Script>,
    /// Requests that were not compaction forks.
    turns: Arc<AtomicUsize>,
    forks: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<CompletionRequest>>>,
}

#[async_trait::async_trait]
impl ModelProvider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    fn model_name(&self) -> &str {
        "scripted"
    }
    fn catalog_context_window(&self) -> Option<u32> {
        Some(self.window)
    }
    fn catalog_max_output_tokens(&self) -> Option<u32> {
        Some(2_000)
    }
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<sven_model::ResponseStream> {
        self.seen.lock().unwrap().push(req.clone());
        let is_fork = req
            .messages
            .last()
            .and_then(Message::as_text)
            .is_some_and(|t| t == sven_turn::COMPACTION_PROMPT);
        let events = if is_fork {
            let n = self.forks.fetch_add(1, Ordering::SeqCst) + 1;
            vec![
                ResponseEvent::TextDelta(format!("NOTES {n}: a test failed early; keep building.")),
                ResponseEvent::Done,
            ]
        } else {
            let turn = self.turns.fetch_add(1, Ordering::SeqCst);
            (self.script)(&req, turn)
        };
        Ok(Box::pin(futures::stream::iter(
            events.into_iter().map(Ok::<_, anyhow::Error>),
        )))
    }
}

fn call(id: &str, name: &str, args: serde_json::Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: id.into(),
            name: name.into(),
            arguments: args.to_string(),
        },
        ResponseEvent::Done,
    ]
}

fn say(text: &str) -> Vec<ResponseEvent> {
    vec![ResponseEvent::TextDelta(text.into()), ResponseEvent::Done]
}

/// A session on `root`, journaled into `journals`, answered by `provider`.
async fn open(
    root: &Path,
    journals: &Path,
    provider: Scripted,
    history: Vec<Message>,
) -> (SessionController, mpsc::Receiver<AgentEvent>) {
    open_with(Config::default(), root, journals, provider, history).await
}

/// [`open`], configured by `config` but for the model.
async fn open_with(
    mut config: Config,
    root: &Path,
    journals: &Path,
    provider: Scripted,
    history: Vec<Message>,
) -> (SessionController, mpsc::Receiver<AgentEvent>) {
    config.model.provider = "mock".into();
    config.model.name = "scripted".into();
    let mut runtime = RuntimeContext::empty();
    runtime.project_root = Some(root.to_path_buf());
    runtime.path_scope = PathScope::anchored(root).unwrap();
    let (events, rx) = mpsc::channel(4096);
    let mut options = SessionOptions::new(Arc::new(config), runtime, events);
    let provider = Mutex::new(Some(provider));
    options.provider_factory = Some(Box::new(move |_, _| {
        provider
            .lock()
            .unwrap()
            .take()
            .map(|p| Box::new(p) as Box<dyn ModelProvider>)
    }));
    let journal = Journal::open(journals, CONVERSATION, Writer::host("host")).unwrap();
    options.journal = Some(journal);
    let spec = SessionSpec::for_mode(
        AgentMode::Agent,
        sven_model_drivers::ModelConfig {
            provider: "mock".into(),
            name: "scripted".into(),
            ..Default::default()
        },
    );
    let (session, _mcp) = SessionController::open(options, spec, history)
        .await
        .unwrap();
    (session, rx)
}

/// Waits for the end of the turn.
async fn turn(rx: &mut mpsc::Receiver<AgentEvent>) {
    tokio::time::timeout(HANG, async {
        while let Some(event) = rx.recv().await {
            if matches!(event, AgentEvent::TurnComplete) {
                return;
            }
        }
        panic!("the session ended before its turn did");
    })
    .await
    .expect("the turn ends");
}

/// The call id the recall index of the last request lists first with `what`.
fn indexed(req: &CompletionRequest, what: &str) -> Option<String> {
    req.messages.iter().find_map(|m| {
        let MessageContent::Text(text) = &m.content else {
            return None;
        };
        let index = &text[text.find(sven_turn::RECALL_INDEX_MARKER)?..];
        index
            .lines()
            .find(|l| l.starts_with("- `") && l.contains(what))
            .and_then(|l| l.split('`').nth(1))
            .map(str::to_string)
    })
}

/// The text of the last tool result in `req`.
fn last_result(req: &CompletionRequest) -> String {
    req.messages
        .iter()
        .rev()
        .find_map(|m| match &m.content {
            MessageContent::ToolResult { content, .. } => match content {
                sven_model::ToolResultContent::Text(text) => Some(text.clone()),
                sven_model::ToolResultContent::Parts(_) => None,
            },
            _ => None,
        })
        .unwrap_or_default()
}

/// The output of the tool result answering `call_id`, as the journal keeps it.
fn result_of(journals: &Path, call_id: &str) -> (String, bool) {
    let journal = sven_journal::JournalReader::new(journals, CONVERSATION);
    let entries = journal.entries().unwrap();
    entries
        .iter()
        .find_map(|e| match &e.body {
            Body::ToolResult {
                call_id: id,
                output,
                is_error,
                ..
            } if id == call_id => match journal.kept(output).unwrap() {
                sven_journal::Kept::Text(text) => Some((text, *is_error)),
                other => panic!("{other:?}"),
            },
            _ => None,
        })
        .unwrap_or_else(|| panic!("no result of {call_id}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_failing_output_is_recalled_exactly_after_many_compactions_and_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let journals = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("report.txt"), FAILING).unwrap();
    std::fs::write(
        root.path().join("bulk.txt"),
        "   Compiling crate v0.1.0 (building more of the same)\n".repeat(120),
    )
    .unwrap();

    // ── The first host run: a failure, then enough output for many compactions.
    let forks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&forks);
    let fixed = AtomicBool::new(false);
    let script: Arc<Script> = Arc::new(move |_, turn| match turn {
        0 => call(
            "run-tests",
            "shell",
            serde_json::json!({"command": "cat report.txt; exit 1"}),
        ),
        1 => call(
            "read-report",
            "read_file",
            serde_json::json!({"path": "report.txt"}),
        ),
        _ if counted.load(Ordering::SeqCst) < COMPACTIONS => call(
            &format!("build-{turn}"),
            "shell",
            serde_json::json!({"command": "cat bulk.txt"}),
        ),
        _ if !fixed.swap(true, Ordering::SeqCst) => call(
            "fix",
            "shell",
            serde_json::json!({"command": "printf 'all tests pass\\n' > report.txt"}),
        ),
        _ => say("Built; the report is rewritten."),
    });
    let first = Scripted {
        window: 16_000,
        script,
        turns: Arc::new(AtomicUsize::new(0)),
        forks: Arc::clone(&forks),
        seen: Arc::default(),
    };
    let (mut session, mut rx) = open(root.path(), journals.path(), first, Vec::new()).await;
    session
        .submit("Run the tests, then build until done.".into(), None, None)
        .await
        .unwrap();
    turn(&mut rx).await;
    assert!(
        forks.load(Ordering::SeqCst) >= COMPACTIONS,
        "only {} compactions",
        forks.load(Ordering::SeqCst)
    );
    let (original, failed) = result_of(journals.path(), "run-tests");
    assert!(failed && original.contains(FAILING), "{original}");

    // ── The restart: the host goes, and a new one resumes the compacted
    // conversation on the same journal.
    let resumed = session.history();
    drop(session);
    drop(rx);
    // The restart is complete when the first host has let go of the journal
    // (an open journal holds its file's lock).
    let journal_free = tokio::time::timeout(HANG, async {
        loop {
            if let Ok(journal) = Journal::open(journals.path(), CONVERSATION, Writer::host("probe"))
            {
                return journal;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the first host lets go of its journal");
    drop(journal_free);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let script: Arc<Script> = Arc::new(move |req, turn| match turn {
        0 => {
            let id = indexed(req, " shell failed").expect("the failing call is indexed");
            call(
                "recall-1",
                "context",
                serde_json::json!({"action": "recall", "id": id}),
            )
        }
        // The read is older than the index's newest calls: the listing
        // finds it by exact filters.
        1 => call(
            "list-reads",
            "context",
            serde_json::json!({"action": "journal", "kind": "tool_result", "tool": "read_file"}),
        ),
        2 => {
            let id = last_result(req)
                .lines()
                .nth(1)
                .and_then(|line| line.split_whitespace().next())
                .map(str::to_string)
                .unwrap_or_default();
            call(
                "recall-2",
                "context",
                serde_json::json!({"action": "recall", "id": id}),
            )
        }
        _ => say("Quoted above."),
    });
    let second = Scripted {
        window: 16_000,
        script,
        turns: Arc::new(AtomicUsize::new(0)),
        forks: Arc::new(AtomicUsize::new(0)),
        seen: Arc::clone(&seen),
    };
    let (mut session, mut rx) = open(root.path(), journals.path(), second, resumed).await;
    session
        .submit(
            "Quote the exact first failing test output.".into(),
            None,
            None,
        )
        .await
        .unwrap();
    turn(&mut rx).await;
    drop(session);

    // The exact output, from the journal, not from running the test again.
    let (recalled, failed) = result_of(journals.path(), "recall-1");
    assert!(!failed, "{recalled}");
    assert!(
        recalled.contains("(call run-tests), failed")
            && recalled.contains("the tool was not run again")
            && recalled.ends_with(&original),
        "{recalled}"
    );
    let now = std::fs::read_to_string(root.path().join("report.txt")).unwrap();
    assert_eq!(now, "all tests pass\n");
    assert!(!recalled.contains(&now), "{recalled}");
    // The read of the report is the version it was, and says it changed.
    let (read, _) = result_of(journals.path(), "recall-2");
    assert!(
        read.contains("STALE: the file has changed since")
            && read.contains("L1:test parse::numbers ... FAILED"),
        "{read}"
    );
    // Every compaction is an entry, and nothing it summarised is gone.
    let entries = sven_journal::read(journals.path(), CONVERSATION).unwrap();
    let transitions = entries
        .iter()
        .filter(|e| {
            matches!(
                e.body,
                Body::ContextTransition {
                    cause: sven_journal::ContextCause::Compaction { .. },
                    ..
                }
            )
        })
        .count();
    assert!(transitions >= COMPACTIONS, "{transitions} transitions");
    assert!(entries
        .iter()
        .any(|e| matches!(&e.body, Body::ToolResult { output: Content::Inline { text }, .. } if text.contains(FAILING))));
}

/// Spec (SL-SPEC-009 LEN-10): a session records everything a command wrote
/// while the model is shown a part, and tells the person once when the disk
/// has no more room for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sessions_long_command_is_recorded_whole_while_the_disk_has_room() {
    let whole: String = (1..=30_000).map(|i| format!("{i}\n")).collect();
    for (min_free_disk_mb, warnings) in [(0, 0), (u64::MAX, 1)] {
        let root = tempfile::tempdir().unwrap();
        let journals = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.journal.min_free_disk_mb = min_free_disk_mb;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = Scripted {
            window: 200_000,
            script: Arc::new(|_, turn| match turn {
                0 | 1 => call(
                    &format!("k{turn}"),
                    "shell",
                    serde_json::json!({ "shell_command": "seq 1 30000" }),
                ),
                _ => say("done"),
            }),
            turns: Arc::default(),
            forks: Arc::default(),
            seen: Arc::clone(&seen),
        };
        let (session, mut rx) =
            open_with(config, root.path(), journals.path(), provider, Vec::new()).await;
        session.post("count".to_string()).await.unwrap();
        let told = tokio::time::timeout(HANG, async {
            let mut told = Vec::new();
            loop {
                match rx.recv().await.expect("the turn ends first") {
                    AgentEvent::Warning(text) => told.push(text),
                    AgentEvent::TurnComplete => return told,
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(told.len(), warnings, "{told:?}");
        let shown = last_result(seen.lock().unwrap().last().unwrap());
        assert!(
            shown.contains("lines omitted") && shown.contains("Exit: 0"),
            "{shown}"
        );
        for id in ["k0", "k1"] {
            let (kept, _) = result_of(journals.path(), id);
            assert!(whole.starts_with(&kept));
            assert_eq!(kept == whole, warnings == 0);
        }
    }
}
