// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The diagnostic fork (DIA-2 to DIA-7): one analysis of the flags a
//! conversation's report has not read, by the conversation's own model.
//!
//! It reads a snapshot of the journal and writes only the report: its own
//! request and answer go to the [`DIAGNOSTICS_THREAD`], opened by a
//! `thread_forked` entry, so nothing reaches the conversation's context. It
//! has no tools, so whatever the journal asks of it, the most it can do is
//! write text into the report, and that text is stripped of secrets before
//! it is kept. A failure of the fork is said on its own thread, never as a
//! flag, so it never starts another diagnosis.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sven_journal::{Body, Journal, JournalReader, Role};
use sven_model::{CompletionRequest, Message, ModelProvider};
use sven_roots::Durability;
use sven_turn::TurnLimits;

use crate::config::DiagnosticsMode;
use crate::prompt;
use crate::report::Report;
use crate::snapshot::{self, DIAGNOSTICS_THREAD};
use crate::submit::{Submission, SubmitError, Submitter};

/// The report's file, beside the journal.
const REPORT_FILE: &str = "report.json";
/// The submission a draft would make, beside the report.
const SUBMISSION_FILE: &str = "submission.json";
/// The directory, inside the conversation's, the two are kept in.
const DIAGNOSTICS_DIR: &str = "diagnostics";

/// What one analysis did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// No flag was waiting.
    Nothing,
    /// The report has a new revision.
    Revised {
        revision: u32,
        /// Findings the analysis proposed and the report kept.
        findings: usize,
    },
    /// The analysis failed; the report is as it was, and the flags wait for
    /// the next one.
    Failed(String),
}

/// One conversation's diagnostic fork.
pub struct Diagnosis {
    journal: Journal,
    model: Arc<dyn ModelProvider>,
    mode: DiagnosticsMode,
    limits: TurnLimits,
    submitter: Option<Arc<dyn Submitter>>,
}

/// Where `reader`'s conversation keeps its report.
#[must_use]
pub fn report_path(reader: &JournalReader) -> PathBuf {
    reader.dir().join(DIAGNOSTICS_DIR).join(REPORT_FILE)
}

/// Where `reader`'s conversation keeps the submission its report would make.
#[must_use]
pub fn submission_path(reader: &JournalReader) -> PathBuf {
    reader.dir().join(DIAGNOSTICS_DIR).join(SUBMISSION_FILE)
}

/// `reader`'s conversation's report, or a fresh one before its first
/// analysis.
///
/// # Errors
///
/// The report is there and cannot be read or is not a report.
pub fn load(reader: &JournalReader) -> std::io::Result<Report> {
    match std::fs::read(report_path(reader)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(Report::new(reader.conversation()))
        }
        Err(e) => Err(e),
    }
}

impl Diagnosis {
    /// The fork of `journal`'s conversation, analysing with `model` (the
    /// conversation's own, DIA-8) under `mode`.
    #[must_use]
    pub fn new(journal: Journal, model: Arc<dyn ModelProvider>, mode: DiagnosticsMode) -> Self {
        Self {
            journal,
            model,
            mode,
            limits: TurnLimits::default(),
            submitter: None,
        }
    }

    /// Bounds the model's answer as the conversation's turns are bounded.
    #[must_use]
    pub fn with_limits(mut self, limits: TurnLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Submits each new revision through `submitter` in automatic mode.
    #[must_use]
    pub fn with_submitter(mut self, submitter: Arc<dyn Submitter>) -> Self {
        self.submitter = Some(submitter);
        self
    }

    /// Analyses the flags the report has not read, if any. Never fails: a
    /// failure is the outcome, said on the diagnosis's own thread.
    pub async fn run(&self) -> Outcome {
        if self.mode == DiagnosticsMode::Off {
            return Outcome::Nothing;
        }
        // A server that does not want reports is asked before any model is.
        let based_on = match self.server_revision().await {
            Some(revision) => revision,
            None => return Outcome::Nothing,
        };
        let reader = self.journal.reader();
        let read = blocking({
            let reader = reader.clone();
            move || {
                let report = load(&reader)?;
                let snapshot = snapshot::take(&reader, report.analyzed_through)?;
                Ok((report, snapshot))
            }
        })
        .await;
        let (mut report, snapshot) = match read {
            Ok((report, Some(snapshot))) => (report, snapshot),
            Ok((_, None)) => return Outcome::Nothing,
            Err(e) => return Outcome::Failed(format!("the journal could not be read: {e}")),
        };
        let thread = self.journal.on_thread(DIAGNOSTICS_THREAD);
        let opened = self.open_thread(&thread, &reader).await;
        if let Err(e) = opened {
            return Outcome::Failed(format!("the diagnosis could not be journaled: {e}"));
        }
        let asked = format!(
            "Diagnosing {} flagged entries, through entry {}, with {}.",
            snapshot.flags,
            snapshot.through,
            self.model.model_name()
        );
        self.say(&thread, Role::Host, asked).await;

        let request = CompletionRequest {
            messages: vec![
                Message::system(prompt::SYSTEM_PROMPT),
                Message::user(prompt::request(&report, &snapshot)),
            ],
            stream: true,
            ..CompletionRequest::default()
        };
        let answer =
            match sven_turn::complete_text(self.model.as_ref(), request, self.limits.clone()).await
            {
                Ok(answer) => answer,
                Err(e) => {
                    return self
                        .failed(&thread, format!("the model failed: {e:#}"))
                        .await
                }
            };
        self.say(&thread, Role::Assistant, sven_sources::redact(&answer))
            .await;
        let found = match prompt::parse(&answer, &snapshot.seen) {
            Ok(found) => found,
            Err(why) => return self.failed(&thread, why).await,
        };
        let kept = found.len();
        report.revise(found, snapshot.through, self.model.model_name(), now_ms());
        for text in report.texts_mut() {
            *text = sven_sources::redact(text);
        }
        let revision = report.revision;
        let submission = Submission::of(&report, based_on);
        let conversation = report.conversation.clone();
        let written = blocking({
            let reader = reader.clone();
            let submission = submission.clone();
            move || write(&reader, &report, submission.as_ref())
        })
        .await;
        if let Err(e) = written {
            return self
                .failed(&thread, format!("the report could not be kept: {e}"))
                .await;
        }
        if let Some(submission) = submission {
            self.submit(&thread, &conversation, submission, revision)
                .await;
        }
        Outcome::Revised {
            revision,
            findings: kept,
        }
    }

    /// Opens the diagnosis's thread, once per conversation: a
    /// `thread_forked` entry after the last entry of the conversation's
    /// thread, keeping none of the diagnosis in it.
    async fn open_thread(&self, thread: &Journal, reader: &JournalReader) -> std::io::Result<()> {
        let parent = self.journal.thread();
        let thread = thread.clone();
        let reader = reader.clone();
        blocking(move || {
            let entries = reader.entries()?;
            if entries.iter().any(|e| e.thread == DIAGNOSTICS_THREAD) {
                return Ok(());
            }
            let after = entries
                .iter()
                .rev()
                .find(|e| e.thread == parent)
                .map(sven_journal::Entry::id);
            thread
                .record(Body::ThreadForked {
                    thread: DIAGNOSTICS_THREAD.to_string(),
                    from_thread: parent,
                    after,
                })
                .map(drop)
        })
        .await
    }

    async fn say(&self, thread: &Journal, role: Role, text: String) {
        let thread = thread.clone();
        if let Err(e) = blocking(move || thread.record(Body::message(role, text)).map(drop)).await {
            tracing::warn!("the diagnosis could not be journaled: {e}");
        }
    }

    /// Says on the diagnosis's thread why it failed (never as a flag: DIA-7).
    async fn failed(&self, thread: &Journal, why: String) -> Outcome {
        tracing::warn!("diagnosis failed: {why}");
        self.say(thread, Role::Host, format!("The diagnosis failed: {why}"))
            .await;
        Outcome::Failed(why)
    }

    /// The revision the server holds, 0 when none is asked; `None` when it
    /// does not want a report (reports off, or not offered): the flags wait.
    /// Only `automatic` talks to a server; a failure to ask does not stop
    /// the analysis, the report is kept and sent with a later one.
    async fn server_revision(&self) -> Option<u32> {
        let (DiagnosticsMode::Automatic, Some(submitter)) = (self.mode, &self.submitter) else {
            return Some(0);
        };
        match submitter.state(&self.journal.conversation()).await {
            Ok(state) if state.mode == DiagnosticsMode::Off => None,
            Ok(state) => Some(state.revision),
            Err(SubmitError::FeatureOff | SubmitError::FeedbackOff) => None,
            Err(e) => {
                tracing::warn!("diagnostics: the server could not be asked: {e}");
                Some(0)
            }
        }
    }

    /// Sends `submission` in automatic mode and says on the diagnosis's
    /// thread what became of it. A newer revision on the server is taken as
    /// the base once and the same request sent again; any other failure
    /// leaves the report a draft that the next analysis sends with its own.
    async fn submit(
        &self,
        thread: &Journal,
        conversation: &str,
        mut submission: Submission,
        revision: u32,
    ) {
        let (DiagnosticsMode::Automatic, Some(submitter)) = (self.mode, &self.submitter) else {
            return;
        };
        let mut sent = submitter.submit(conversation, &submission).await;
        if let Err(SubmitError::Stale { revision: newest }) = sent {
            submission.based_on = Some(newest);
            sent = submitter.submit(conversation, &submission).await;
        }
        let said = match sent {
            Ok(receipt) => format!(
                "Revision {revision} of the report was sent as the server's revision {}{}.",
                receipt.revision,
                if receipt.replayed {
                    " (already held)"
                } else {
                    ""
                }
            ),
            Err(e) => {
                format!("Revision {revision} of the report was not sent and stays a draft: {e}")
            }
        };
        self.say(thread, Role::Host, said).await;
    }
}

/// Keeps the report and, when it holds defects, the submission it would
/// make, each replaced whole.
fn write(
    reader: &JournalReader,
    report: &Report,
    submission: Option<&Submission>,
) -> std::io::Result<()> {
    let path = report_path(reader);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(report).map_err(std::io::Error::other)?;
    sven_roots::write_atomic(&path, &bytes, Durability::Durable)?;
    let Some(submission) = submission else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(submission).map_err(std::io::Error::other)?;
    sven_roots::write_atomic(&submission_path(reader), &bytes, Durability::Durable)
}

/// Runs blocking file work off the async workers.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(std::io::Error::other)?
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
