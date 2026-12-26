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
//! host's, and keeping a stored payload an entry names, whole or in parts
//! ([`sven_control::remote::journal_payload_endpoint`]).

use sven_control::remote::{
    journal_payload_endpoint, journal_payload_part_endpoint, JournalBatch, JournalPage,
    JournalReceipt, PayloadReceived, JOURNAL_ENDPOINT,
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

/// The server did not take a payload and will not in this run: it is older
/// than what was asked of it, or refused these bytes. They stay on the
/// machine.
#[derive(Debug)]
pub struct PayloadNotTaken(pub String);

impl std::fmt::Display for PayloadNotTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server did not take a payload: {}", self.0)
    }
}

impl std::error::Error for PayloadNotTaken {}

impl RemoteClient {
    /// Stores `bytes`, at most [`PAYLOAD_LIMIT`](sven_control::remote::PAYLOAD_LIMIT),
    /// with the server as a payload of `conversation`'s journal under `digest`
    /// (their lowercase hex SHA-256); storing the same payload again changes
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`PayloadNotTaken`], [`JournalUnavailable`], the run was replaced
    /// ([`super::EnvironmentTaken`]), or the server cannot take it now (send
    /// it again).
    pub async fn put_journal_payload(
        &self,
        conversation: Uuid,
        digest: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<()> {
        self.put_payload(&journal_payload_endpoint(digest), conversation, None, bytes)
            .await
            .map(drop)
    }

    /// Sends the part of the `total` bytes named `digest` that starts at
    /// `offset`, and answers where the server wants the next one: how
    /// many bytes it holds, which is `total` once it has them all.
    ///
    /// # Errors
    ///
    /// As [`Self::put_journal_payload`]; a server older than parts is
    /// [`PayloadNotTaken`].
    pub async fn put_journal_payload_part(
        &self,
        conversation: Uuid,
        digest: &str,
        offset: u64,
        total: u64,
        bytes: Vec<u8>,
    ) -> anyhow::Result<u64> {
        let endpoint = journal_payload_part_endpoint(digest, offset);
        let response = self
            .put_payload(&endpoint, conversation, Some(total), bytes)
            .await?;
        Ok(response.json::<PayloadReceived>().await?.received)
    }

    async fn put_payload(
        &self,
        endpoint: &str,
        conversation: Uuid,
        total: Option<u64>,
        bytes: Vec<u8>,
    ) -> anyhow::Result<reqwest::Response> {
        let mut query = self.environment_query();
        query.push(("conversation", conversation.to_string()));
        query.extend(total.map(|total| ("total", total.to_string())));
        let response = self
            .http
            .put(self.url(endpoint))
            .query(&query)
            .bearer_auth(&self.token)
            .timeout(PAYLOAD_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .send()
            .await?;
        if response.status().is_success() {
            return Ok(response);
        }
        let error = refusal_error(response, Subject::Environment, "the payload upload").await;
        Err(match error.downcast_ref::<super::ServerRefused>() {
            // This host does not say `journal`, so the server takes none.
            Some(r) if r.code.as_deref() == Some("journal_not_advertised") => {
                JournalUnavailable(error.to_string()).into()
            }
            // Too many requests or a server in trouble: the same bytes later.
            Some(r) if r.status < 500 && !matches!(r.status, 408 | 429) => {
                PayloadNotTaken(error.to_string()).into()
            }
            _ => error,
        })
    }
}

/// How long one payload request (at most 16 MiB) may take.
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
