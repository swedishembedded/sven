// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! The journal calls a host makes ([`sven_control::remote::JOURNAL_ENDPOINT`]):
//! reading the entries the server holds for a conversation, uploading the
//! host's, and keeping a stored payload an entry names
//! ([`sven_control::remote::journal_payload_endpoint`]).

use sven_control::remote::{
    journal_payload_endpoint, JournalBatch, JournalPage, JournalReceipt, JOURNAL_ENDPOINT,
};
use uuid::Uuid;

use super::errors::{refusal_error, Subject};
use super::{RemoteClient, REQUEST_TIMEOUT};

/// The server keeps no journals from this host: it has no journal endpoint
/// (an older server: a 404 without a `code`, or 405), or it says this host
/// did not offer `journal`. The upload ends for the run; the journal stays
/// on the machine.
#[derive(Debug)]
pub struct JournalUnavailable(pub String);

impl std::fmt::Display for JournalUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server keeps no journal from this host: {}", self.0)
    }
}

impl std::error::Error for JournalUnavailable {}

/// What a journal read found.
#[derive(Debug)]
pub enum JournalRead {
    Page(JournalPage),
    /// The conversation does not run on this host's environment.
    NotHere,
}

impl RemoteClient {
    /// The entries the server holds for `conversation` after `after`.
    ///
    /// # Errors
    ///
    /// [`JournalUnavailable`], the run was replaced
    /// ([`super::EnvironmentTaken`]), or the server cannot be asked.
    pub async fn journal_page(
        &self,
        conversation: Uuid,
        after: u64,
    ) -> anyhow::Result<JournalRead> {
        let mut query = self.environment_query();
        query.push(("conversation", conversation.to_string()));
        query.push(("after", after.to_string()));
        let response = self
            .http
            .get(self.url(JOURNAL_ENDPOINT))
            .query(&query)
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return Ok(JournalRead::Page(response.json().await?));
        }
        let error = refusal_error(response, Subject::Environment, "the journal read").await;
        let not_here = error
            .downcast_ref::<super::ServerRefused>()
            .is_some_and(|r| r.code.as_deref() == Some("conversation_not_found"));
        if not_here {
            return Ok(JournalRead::NotHere);
        }
        Err(unavailable(error, status))
    }

    /// Uploads `batch`.
    ///
    /// # Errors
    ///
    /// [`JournalUnavailable`], the run was replaced
    /// ([`super::EnvironmentTaken`]), or the batch was not stored (send it
    /// again).
    pub async fn post_journal(&self, batch: &JournalBatch) -> anyhow::Result<JournalReceipt> {
        let response = self
            .http
            .post(self.url(JOURNAL_ENDPOINT))
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(batch)
            .send()
            .await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return Ok(response.json().await?);
        }
        let error = refusal_error(response, Subject::Environment, "the journal upload").await;
        Err(unavailable(error, status))
    }
}

impl RemoteClient {
    /// Stores `bytes` with the server as a payload of `conversation`'s
    /// journal under `digest` (their lowercase hex SHA-256); storing the same
    /// payload again changes nothing.
    ///
    /// # Errors
    ///
    /// [`JournalUnavailable`], the run was replaced
    /// ([`super::EnvironmentTaken`]), or the payload was not stored.
    pub async fn put_journal_payload(
        &self,
        conversation: Uuid,
        digest: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<()> {
        let mut query = self.environment_query();
        query.push(("conversation", conversation.to_string()));
        let response = self
            .http
            .put(self.url(&journal_payload_endpoint(digest)))
            .query(&query)
            .bearer_auth(&self.token)
            .timeout(PAYLOAD_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .send()
            .await?;
        let status = response.status().as_u16();
        if response.status().is_success() {
            return Ok(());
        }
        let error = refusal_error(response, Subject::Environment, "the payload upload").await;
        Err(unavailable(error, status))
    }
}

/// How long one payload upload (at most 16 MiB) may take.
const PAYLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// `error` as [`JournalUnavailable`] when it says the server keeps no journal
/// from this host.
fn unavailable(error: anyhow::Error, status: u16) -> anyhow::Error {
    let refused = error.downcast_ref::<super::ServerRefused>();
    let no_route = matches!(status, 404 | 405) && refused.is_some_and(|r| r.code.is_none());
    let not_offered = refused.is_some_and(|r| r.code.as_deref() == Some("journal_not_advertised"));
    if no_route || not_offered {
        return JournalUnavailable(error.to_string()).into();
    }
    error
}
