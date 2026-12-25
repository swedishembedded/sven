// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec (SL-SPEC-002 DIA-1, DIA-2, DIA-8): the person's report is a
//! `reported` flag in the journal with their note, and with diagnostics on,
//! the session's diagnostic fork runs when the turn ends, on the session's
//! own model, and keeps the report beside the journal; nothing of it reaches
//! the conversation.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::controller::{SessionController, SessionOptions, SessionSpec};
use sven_bootstrap::{Config, RuntimeContext};
use sven_diagnostics::{DiagnosticsMode, FindingClass, DIAGNOSTICS_THREAD};
use sven_journal::{Body, DiagnosticKind, Journal, Writer};
use sven_machines::AgentEvent;
use sven_model::{Message, ModelProvider, ResponseEvent};
use sven_model_mock::CallbackProvider;
use sven_vocab::AgentMode;
use tokio::sync::mpsc;

const CONVERSATION: &str = "dia-01";
/// A hang guard, never a pass condition: every wait below ends on an outcome.
const HANG: Duration = Duration::from_secs(600);

/// Answers the conversation with "done", and the diagnosis with one finding
/// about the first flag it is shown.
fn model() -> CallbackProvider {
    CallbackProvider::new(|req| {
        let system = req.messages.first().and_then(Message::as_text);
        let text = if system == Some(sven_diagnostics::prompt::SYSTEM_PROMPT) {
            let shown = req.messages.last().and_then(Message::as_text).unwrap_or("");
            let flag = shown
                .lines()
                .find(|l| l.contains("| diagnostic_flag"))
                .and_then(|l| l.strip_prefix('['))
                .and_then(|l| l.split(']').next())
                .unwrap_or("none")
                .to_string();
            serde_json::json!({"findings": [{
                "key": "wrong-answer", "class": "defect", "title": "the answer was wrong",
                "system": "agent", "observed": "the person reported a wrong answer",
                "expected": "a right answer", "evidence": [flag],
                "missing": ["what the right answer was"], "uncertainty": "low"
            }]})
            .to_string()
        } else {
            "done".to_string()
        };
        vec![ResponseEvent::TextDelta(text), ResponseEvent::Done]
    })
}

async fn open(journals: &Path) -> (SessionController, mpsc::Receiver<AgentEvent>, Journal) {
    let mut config = Config::default();
    config.model.provider = "mock".into();
    config.model.name = "callback".into();
    config.diagnostics.mode = DiagnosticsMode::Draft;
    let (events, rx) = mpsc::channel(4096);
    let mut options = SessionOptions::new(Arc::new(config), RuntimeContext::empty(), events);
    options.provider_factory = Some(Box::new(|_, _| {
        Some(Box::new(model()) as Box<dyn ModelProvider>)
    }));
    let journal = Journal::open(journals, CONVERSATION, Writer::host("host")).unwrap();
    options.journal = Some(journal.clone());
    let spec = SessionSpec::for_mode(
        AgentMode::Agent,
        sven_model_drivers::ModelConfig {
            provider: "mock".into(),
            name: "callback".into(),
            ..Default::default()
        },
    );
    let (session, _mcp) = SessionController::open(options, spec, Vec::new())
        .await
        .unwrap();
    (session, rx, journal)
}

#[tokio::test]
async fn a_report_is_flagged_with_its_note_and_diagnosed_when_the_turn_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (session, mut rx, journal) = open(dir.path()).await;

    session.report("the answer was wrong".into()).await.unwrap();
    let flagged = journal.entries().unwrap().into_iter().find(|e| {
        matches!(&e.body, Body::DiagnosticFlag { flag: DiagnosticKind::Reported, detail, .. }
            if detail == "the answer was wrong")
    });
    let flagged = flagged.expect("the report is a flag with the person's note");

    session.post("What is 2 + 2?".into()).await.unwrap();
    tokio::time::timeout(HANG, async {
        while let Some(event) = rx.recv().await {
            if matches!(event, AgentEvent::TurnComplete) {
                return;
            }
        }
    })
    .await
    .expect("the turn ends");
    let reader = journal.reader();
    let report = tokio::time::timeout(HANG, async {
        loop {
            if let Ok(report) = sven_diagnostics::load(&reader) {
                if report.revision > 0 {
                    return report;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the diagnosis keeps a report");

    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].class, FindingClass::Defect);
    assert_eq!(report.findings[0].evidence, vec![flagged.id().to_string()]);
    assert_eq!(report.revisions[0].model, "callback-mock-model");
    let entries = journal.entries().unwrap();
    assert!(entries.iter().any(
        |e| matches!(&e.body, Body::ThreadForked { thread, .. } if thread == DIAGNOSTICS_THREAD)
    ));
    let history = format!("{:?}", session.history());
    assert!(
        !history.contains("wrong-answer"),
        "nothing of the diagnosis reaches the conversation: {history}"
    );
}

/// SL-SPEC-004 TUI-21: marking a file reviewed is a note in the journal,
/// with the version the person saw.
#[tokio::test]
async fn a_file_marked_reviewed_is_a_note_in_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (session, _rx, journal) = open(dir.path()).await;
    session
        .mark_reviewed("src/a.rs".into(), Some("ab".into()))
        .await
        .unwrap();
    assert!(journal.entries().unwrap().iter().any(|e| matches!(
        &e.body,
        Body::Reviewed { path, sha256: Some(sha) } if path == "src/a.rs" && sha == "ab"
    )));
}
