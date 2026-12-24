// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec (SL-SPEC-002 DIA-5, DIA-6, D-13): an automatic diagnosis asks the
//! server before it spends a model call, sends only defects in the shape the
//! server takes, sends the same request again when the server holds a newer
//! revision, and keeps the report as a draft when it cannot be sent.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use sven_diagnostics::{
    load, Diagnosis, DiagnosticsMode, Outcome, Receipt, ServerState, Submission, SubmitError,
    Submitter,
};
use sven_journal::{Body, Journal, Writer};
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_vocab::{
    FailureOrigin, ReplyFinish, ResultRecord, SampledCall, SampledReply, SessionEvent,
};

/// A server that answers from a script and remembers what it was sent.
struct Server {
    state: Mutex<Result<ServerState, &'static str>>,
    answers: Mutex<Vec<Result<Receipt, SubmitError>>>,
    sent: Mutex<Vec<(String, Submission)>>,
}

impl Server {
    fn new(
        state: Result<ServerState, &'static str>,
        answers: Vec<Result<Receipt, SubmitError>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            answers: Mutex::new(answers),
            sent: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl Submitter for Server {
    async fn state(&self, _: &str) -> Result<ServerState, SubmitError> {
        match *self.state.lock().unwrap() {
            Ok(state) => Ok(state),
            Err("feature_off") => Err(SubmitError::FeatureOff),
            Err(other) => Err(SubmitError::Failed(anyhow::anyhow!(other))),
        }
    }

    async fn submit(
        &self,
        conversation: &str,
        submission: &Submission,
    ) -> Result<Receipt, SubmitError> {
        self.sent
            .lock()
            .unwrap()
            .push((conversation.to_string(), submission.clone()));
        self.answers.lock().unwrap().remove(0)
    }
}

fn receipt(revision: u32) -> Receipt {
    Receipt {
        revision,
        submitted: true,
        replayed: false,
    }
}

fn journal_with_failure(root: &Path) -> (Journal, String) {
    let journal = Journal::open(root, "c1", Writer::host("run-1")).unwrap();
    journal
        .record_event(&SessionEvent::ReplyFiled(SampledReply {
            text: String::new(),
            reasoning: String::new(),
            calls: vec![SampledCall {
                id: "k1".into(),
                name: "tracker".into(),
                arguments: "{}".into(),
            }],
            sampled: None,
            finish: ReplyFinish::Stop,
        }))
        .unwrap();
    journal
        .record_event(&SessionEvent::ResultShown {
            call_id: "k1".into(),
            is_error: true,
            shown: "transport closed".into(),
            raw: None,
            record: Some(Box::new(ResultRecord {
                failure: Some(FailureOrigin::System),
                ..ResultRecord::default()
            })),
        })
        .unwrap();
    journal
        .record_event(&SessionEvent::ToolCallFinished {
            call_id: "k1".into(),
            tool_name: "tracker".into(),
            output: "transport closed".into(),
            is_error: true,
            images: Vec::new(),
            artifacts: Vec::new(),
        })
        .unwrap();
    let id = journal
        .entries()
        .unwrap()
        .iter()
        .find(|e| matches!(&e.body, Body::ToolResult { call_id, .. } if call_id == "k1"))
        .map(|e| e.id().to_string())
        .unwrap();
    (journal, id)
}

fn model(evidence: &str) -> Arc<ScriptedMockProvider> {
    let findings = json!({"findings": [{
        "key": "connector-closed", "class": "defect", "title": "t", "system": "tracker",
        "observed": "the transport closed", "expected": "an issue is made",
        "steps": [{"entry": evidence, "what": "the call failed"}],
        "evidence": [evidence], "missing": ["the connector log"], "uncertainty": "medium"
    }]});
    Arc::new(ScriptedMockProvider::new(vec![vec![
        ResponseEvent::TextDelta(findings.to_string()),
        ResponseEvent::Done,
    ]]))
}

fn on(mode: DiagnosticsMode) -> ServerState {
    ServerState { mode, revision: 3 }
}

#[tokio::test]
async fn a_submission_has_the_shape_the_server_takes_and_a_stale_one_is_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let (journal, evidence) = journal_with_failure(dir.path());
    let server = Server::new(
        Ok(on(DiagnosticsMode::Automatic)),
        vec![Err(SubmitError::Stale { revision: 5 }), Ok(receipt(6))],
    );
    let diagnosis = Diagnosis::new(
        journal.clone(),
        model(&evidence),
        DiagnosticsMode::Automatic,
    )
    .with_submitter(server.clone());

    assert!(matches!(
        diagnosis.run().await,
        Outcome::Revised { revision: 1, .. }
    ));

    let sent = server.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].0, "c1");
    assert_eq!(sent[0].1.based_on, Some(3));
    assert_eq!(sent[1].1.based_on, Some(5), "based on the newer revision");
    assert_eq!(
        sent[0].1.request_id, sent[1].1.request_id,
        "the same request on a retry"
    );
    let mut body = serde_json::to_value(&sent[0].1).unwrap();
    body["request_id"] = json!("<id>");
    assert_eq!(
        body,
        json!({
            "request_id": "<id>",
            "based_on": 3,
            "journal_head": load(&journal.reader()).unwrap().analyzed_through,
            "findings": [{
                "key": "connector-closed",
                "system": "tracker",
                "version": env!("CARGO_PKG_VERSION"),
                "observed": "the transport closed",
                "expected": "an issue is made",
                "steps": [format!("{evidence}: the call failed")],
                "evidence": [evidence],
                "missing": ["the connector log"],
                "uncertainty": "medium"
            }]
        })
    );
}

#[tokio::test]
async fn nothing_is_analysed_while_the_server_does_not_want_reports() {
    for state in [Ok(on(DiagnosticsMode::Off)), Err("feature_off")] {
        let dir = tempfile::tempdir().unwrap();
        let (journal, evidence) = journal_with_failure(dir.path());
        let server = Server::new(state, Vec::new());
        let scripted = model(&evidence);
        let diagnosis = Diagnosis::new(
            journal.clone(),
            scripted.clone(),
            DiagnosticsMode::Automatic,
        )
        .with_submitter(server.clone());

        assert_eq!(diagnosis.run().await, Outcome::Nothing);
        assert!(
            scripted.last_request.lock().unwrap().is_none(),
            "no model call was made"
        );
        assert!(server.sent.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_report_that_cannot_be_sent_is_kept_as_a_draft() {
    let dir = tempfile::tempdir().unwrap();
    let (journal, evidence) = journal_with_failure(dir.path());
    let server = Server::new(
        Ok(on(DiagnosticsMode::Automatic)),
        vec![Err(SubmitError::Failed(anyhow::anyhow!(
            "connection refused"
        )))],
    );
    let diagnosis = Diagnosis::new(
        journal.clone(),
        model(&evidence),
        DiagnosticsMode::Automatic,
    )
    .with_submitter(server);

    assert!(matches!(diagnosis.run().await, Outcome::Revised { .. }));
    assert_eq!(load(&journal.reader()).unwrap().revision, 1);
    let said = format!("{:?}", journal.entries().unwrap().last().unwrap().body);
    assert!(
        said.contains("stays a draft") && said.contains("connection refused"),
        "{said}"
    );
}

#[tokio::test]
async fn a_draft_never_contacts_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let (journal, evidence) = journal_with_failure(dir.path());
    let server = Server::new(Ok(on(DiagnosticsMode::Off)), Vec::new());
    let diagnosis = Diagnosis::new(journal, model(&evidence), DiagnosticsMode::Draft)
        .with_submitter(server.clone());

    assert!(matches!(diagnosis.run().await, Outcome::Revised { .. }));
    assert!(server.sent.lock().unwrap().is_empty());
}
