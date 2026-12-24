// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a report sends to a server that administers the system (DIA-6): the
//! report's defects alone, secrets stripped, never the conversation.
//!
//! A server that takes the host's `diagnostics` capability keeps
//! one report per conversation. Before an analysis [`Submitter::state`] says
//! whether the person wants reports at all and which revision the server
//! holds; after it [`Submitter::submit`] sends the findings, under a
//! `request_id` that is the same on every retry of the same analysis. How it
//! travels is the embedding application's; sven names no endpoint.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::DiagnosticsMode;
use crate::report::{Finding, Report, Uncertainty};

/// The most findings one submission carries.
pub const MAX_FINDINGS: usize = 50;

/// One finding as a server takes it: steps are sentences, each naming the
/// entry it was seen in; limits are the server's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireFinding {
    pub key: String,
    pub system: String,
    pub version: String,
    pub observed: String,
    pub expected: String,
    pub steps: Vec<String>,
    pub evidence: Vec<String>,
    pub missing: Vec<String>,
    pub uncertainty: Uncertainty,
}

/// One submission of a conversation's report: the defects it holds after an
/// analysis. A server merges findings by key (one report per conversation,
/// DIA-5), so a later submission updates, and a replayed one changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submission {
    /// Names this analysis; the same on every retry of it.
    pub request_id: String,
    /// The revision the server held when the analysis began, 0 for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<u32>,
    /// The highest journal entry the analysis read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_head: Option<u64>,
    pub findings: Vec<WireFinding>,
}

impl Submission {
    /// The submission of `report`'s defects, or `None` when it holds none.
    /// Task failures and expected refusals stay on the machine. The report's
    /// text was stripped of secrets when it was written. When more than
    /// [`MAX_FINDINGS`] defects are held, the most recently seen are sent.
    #[must_use]
    pub fn of(report: &Report, based_on: u32) -> Option<Self> {
        let mut defects: Vec<&Finding> = report.defects().collect();
        if defects.is_empty() {
            return None;
        }
        defects.sort_by_key(|f| std::cmp::Reverse(f.last_revision));
        defects.truncate(MAX_FINDINGS);
        Some(Self {
            request_id: request_id(
                &report.conversation,
                report.revision,
                report.analyzed_through,
            ),
            based_on: Some(based_on),
            journal_head: Some(report.analyzed_through),
            findings: defects.into_iter().map(wire).collect(),
        })
    }
}

/// A UUID-shaped name derived from the analysis it belongs to, so a retry
/// after a crash between sending and recording sends the same one.
fn request_id(conversation: &str, revision: u32, through: u64) -> String {
    let digest = Sha256::digest(format!("{conversation}\n{revision}\n{through}"));
    let h = hex::encode(&digest[..16]);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

fn clip(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

fn stated(text: &str) -> String {
    if text.trim().is_empty() {
        "not stated".to_string()
    } else {
        clip(text, 4000)
    }
}

fn wire(f: &Finding) -> WireFinding {
    WireFinding {
        key: f.key.clone(),
        system: clip(&f.system, 100),
        version: clip(&f.version, 100),
        observed: stated(&f.observed),
        expected: stated(&f.expected),
        steps: f
            .steps
            .iter()
            .map(|s| clip(&format!("{}: {}", s.entry, s.what), 1000))
            .collect(),
        evidence: f.evidence.iter().map(|e| clip(e, 200)).collect(),
        missing: f.missing.iter().map(|m| clip(m, 1000)).collect(),
        uncertainty: f.uncertainty,
    }
}

/// What a server holds of a conversation's report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerState {
    /// What the person wants done with reports; `Off` means do not analyse.
    pub mode: DiagnosticsMode,
    /// The newest revision the server holds, 0 for none.
    pub revision: u32,
}

/// What a server made of a submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub revision: u32,
    /// Whether administrators may read it.
    pub submitted: bool,
    /// The same `request_id` was seen before; nothing changed.
    pub replayed: bool,
}

/// Why a server did not take a report.
#[derive(Debug)]
pub enum SubmitError {
    /// The server does not offer reports to this person.
    FeatureOff,
    /// The person has switched reports off.
    FeedbackOff,
    /// The server holds a newer revision than the submission was based on.
    Stale { revision: u32 },
    /// It could not be sent or the server failed: worth another analysis's
    /// try, never worth losing the report for.
    Failed(anyhow::Error),
}

impl fmt::Display for SubmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureOff => f.write_str("the server does not take diagnostic reports"),
            Self::FeedbackOff => f.write_str("the person has switched diagnostic reports off"),
            Self::Stale { revision } => {
                write!(f, "the server already holds revision {revision}")
            }
            Self::Failed(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for SubmitError {}

/// Sends reports to a server that takes them. An
/// embedding application implements it over the transport it has.
#[async_trait::async_trait]
pub trait Submitter: Send + Sync {
    /// What the server holds for `conversation`.
    ///
    /// # Errors
    ///
    /// [`SubmitError::FeatureOff`] or a failure to ask.
    async fn state(&self, conversation: &str) -> Result<ServerState, SubmitError>;

    /// Sends `submission` for `conversation`.
    ///
    /// # Errors
    ///
    /// A refusal ([`SubmitError`]) or a failure to send.
    async fn submit(
        &self,
        conversation: &str,
        submission: &Submission,
    ) -> Result<Receipt, SubmitError>;
}
