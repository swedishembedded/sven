// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for people to take their own agent
// records with them, for its clients. If your team needs expertise in data
// portability of agent platforms then you can procure our services by sending
// an email to info@swedishembedded.com.
//! What a server answers a person's own client that exports the person's
//! conversations.
//!
//! Every request is a `GET` under `{control_url}/export/conversations` with
//! the key `sven auth login` keeps, and names no person: the server takes the
//! person and the account from the key, answers only that person's
//! conversations, wherever they ran, and refuses a key held beside an agent
//! (a hosted host's, an app's). Nothing is changed by reading.
//!
//! - [`EXPORT_ENDPOINT`]`?cursor=`: [`ExportedConversations`], a page.
//! - [`export_journal_endpoint`]`?after=N`: a
//!   [`JournalPage`](crate::remote::JournalPage) of the conversation.
//! - [`export_runs_endpoint`]: [`ExportedRuns`], what people decided about
//!   the conversation's loop runs.
//! - [`export_payload_endpoint`]: the bytes a journal entry names by digest,
//!   whole whatever their size.
//!
//! A conversation that is not the person's, and a payload the server does not
//! hold, are 404 with a `code`. A server without the export answers a bare
//! 404.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The endpoint, relative to `control_url`, that lists the conversations a
/// person can export.
pub const EXPORT_ENDPOINT: &str = "export/conversations";

/// The endpoint of `conversation`'s journal, relative to `control_url`.
#[must_use]
pub fn export_journal_endpoint(conversation: Uuid) -> String {
    format!("{EXPORT_ENDPOINT}/{conversation}/journal")
}

/// The endpoint of what was decided about `conversation`'s loop runs.
#[must_use]
pub fn export_runs_endpoint(conversation: Uuid) -> String {
    format!("{EXPORT_ENDPOINT}/{conversation}/runs")
}

/// The endpoint of the bytes `digest` names in `conversation`'s journal.
#[must_use]
pub fn export_payload_endpoint(conversation: Uuid, digest: &str) -> String {
    format!("{EXPORT_ENDPOINT}/{conversation}/payloads/{digest}")
}

/// A page of the conversations a person can export, latest activity first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedConversations {
    /// An opaque reference of the person in the account: the same in every
    /// export, naming nobody.
    pub owner_ref: String,
    pub conversations: Vec<ExportedConversation>,
    /// Where the next page starts; none on the last.
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// One conversation of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedConversation {
    pub id: Uuid,
    pub title: String,
    /// The directory it worked in, when it ran on a person's computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
}

/// What was decided about a conversation's loop runs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExportedRuns {
    pub runs: Vec<ExportedRun>,
}

/// One loop run a decision was made about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedRun {
    /// The run as the journal names it.
    pub run: String,
    pub review: RunReview,
}

/// What became of a run's work at its review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunReview {
    pub decision: ReviewDecision,
    pub by: Reviewer,
    /// Why, in the person's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Whether the work was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Accepted,
    Rejected,
}

/// Who decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reviewer {
    Person,
    /// Nobody did before the review period ended.
    ReviewPeriod,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The literals a server writes.
    #[test]
    fn the_answers_parse_as_a_server_writes_them() {
        let id = "0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f";
        let page: ExportedConversations = serde_json::from_str(&format!(
            r#"{{"owner_ref":"ab","conversations":[{{"id":"{id}","title":"t","working_directory":"/w","later":1}},
            {{"id":"{id}","title":"hosted"}}],"next_cursor":null}}"#
        ))
        .unwrap();
        assert_eq!(
            page.conversations[0].working_directory.as_deref(),
            Some("/w")
        );
        assert_eq!(page.conversations[1].working_directory, None);
        let runs: ExportedRuns = serde_json::from_str(
            r#"{"runs":[{"run":"r1","review":{"decision":"rejected","by":"person","reason":"no"}},
            {"run":"r2","review":{"decision":"accepted","by":"review_period"}}]}"#,
        )
        .unwrap();
        assert_eq!(runs.runs[0].review.decision, ReviewDecision::Rejected);
        assert_eq!(runs.runs[1].review.by, Reviewer::ReviewPeriod);
        let id = Uuid::parse_str(id).unwrap();
        assert_eq!(
            export_payload_endpoint(id, "ab"),
            format!("export/conversations/{id}/payloads/ab")
        );
    }
}
