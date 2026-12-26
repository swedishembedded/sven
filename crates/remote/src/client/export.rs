// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for people to take their own agent
// records with them, for its clients. If your team needs expertise in data
// portability of agent platforms then you can procure our services by sending
// an email to info@swedishembedded.com.
//! Reading a person's own conversations from the server, for an export
//! ([`sven_control::export`]). Needs no attached host.

use std::path::Path;
use std::time::Duration;

use futures::StreamExt as _;
use sha2::{Digest as _, Sha256};
use sven_control::export::{
    export_journal_endpoint, export_payload_endpoint, export_runs_endpoint, ExportedConversations,
    ExportedRuns, EXPORT_ENDPOINT,
};
use sven_control::remote::JournalPage;
use tokio::io::AsyncWriteExt as _;
use uuid::Uuid;

use super::errors::{refusal_error, ServerRefused, Subject};
use super::{RemoteClient, REQUEST_TIMEOUT};

/// The longest wait a server may ask for before the next request.
const MAX_WAIT: Duration = Duration::from_secs(120);
/// How often a request the server cannot answer now is made.
const ATTEMPTS: u32 = 6;
/// The longest a payload's download may stand still.
const PAYLOAD_IDLE: Duration = Duration::from_secs(60);

/// The server has no export: it is older than it.
#[derive(Debug)]
pub struct ExportUnavailable;

impl std::fmt::Display for ExportUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this server is older than the export of conversations; update the server")
    }
}

impl std::error::Error for ExportUnavailable {}

impl RemoteClient {
    /// A page of the person's conversations, from `cursor`.
    ///
    /// # Errors
    ///
    /// [`ExportUnavailable`], the key is refused, or the server cannot be
    /// asked.
    pub async fn exported_conversations(
        &self,
        cursor: Option<&str>,
    ) -> anyhow::Result<ExportedConversations> {
        let query: Vec<_> = cursor
            .map(|c| ("cursor", c.to_string()))
            .into_iter()
            .collect();
        Ok(self
            .export_get(EXPORT_ENDPOINT, &query)
            .await?
            .json()
            .await?)
    }

    /// The entries of `conversation`'s journal after `after`, a page.
    ///
    /// # Errors
    ///
    /// The conversation is not the person's ([`ServerRefused`]), or as
    /// [`Self::exported_conversations`].
    pub async fn exported_journal(
        &self,
        conversation: Uuid,
        after: u64,
    ) -> anyhow::Result<JournalPage> {
        let query = [("after", after.to_string())];
        let endpoint = export_journal_endpoint(conversation);
        Ok(self.export_get(&endpoint, &query).await?.json().await?)
    }

    /// What was decided about `conversation`'s loop runs.
    ///
    /// # Errors
    ///
    /// As [`Self::exported_journal`].
    pub async fn exported_runs(&self, conversation: Uuid) -> anyhow::Result<ExportedRuns> {
        let endpoint = export_runs_endpoint(conversation);
        Ok(self.export_get(&endpoint, &[]).await?.json().await?)
    }

    /// Writes the bytes `digest` names in `conversation`'s journal to the
    /// new file `to`, checked against the digest as they arrive; `false`, and
    /// no file, when the server does not hold them.
    ///
    /// # Errors
    ///
    /// The bytes are not the ones the digest names, the file cannot be
    /// written, or as [`Self::exported_journal`].
    pub async fn exported_payload(
        &self,
        conversation: Uuid,
        digest: &str,
        to: &Path,
    ) -> anyhow::Result<bool> {
        let endpoint = export_payload_endpoint(conversation, digest);
        let response = match self.export_get(&endpoint, &[]).await {
            Ok(response) => response,
            Err(e) => {
                let absent = e
                    .downcast_ref::<ServerRefused>()
                    .is_some_and(|r| r.code.as_deref() == Some("payload_not_found"));
                return if absent { Ok(false) } else { Err(e) };
            }
        };
        let partial = to.with_extension("part");
        let mut file = tokio::fs::File::create(&partial).await?;
        let mut hash = Sha256::new();
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = tokio::time::timeout(PAYLOAD_IDLE, bytes.next()).await? {
            let chunk = chunk?;
            hash.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        anyhow::ensure!(
            format!("{:x}", hash.finalize()) == digest,
            "the server sent other bytes than {digest} names"
        );
        tokio::fs::rename(&partial, to).await?;
        Ok(true)
    }

    /// `GET endpoint`, asked again when the server says it cannot answer
    /// now, after the time it names.
    async fn export_get(
        &self,
        endpoint: &str,
        query: &[(&str, String)],
    ) -> anyhow::Result<reqwest::Response> {
        let mut attempt = 1;
        loop {
            let send = self
                .http
                .get(self.url(endpoint))
                .query(query)
                .bearer_auth(&self.token)
                .send();
            // The headers only: a payload may take long, and has its own bound.
            let response = tokio::time::timeout(REQUEST_TIMEOUT, send).await??;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if matches!(status.as_u16(), 429 | 503) && attempt < ATTEMPTS {
                let wait = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()?.parse().ok())
                    .map_or(Duration::from_secs(1 << attempt), Duration::from_secs);
                tokio::time::sleep(wait.min(MAX_WAIT)).await;
                attempt += 1;
                continue;
            }
            let error = refusal_error(response, Subject::Environment, "the export").await;
            let no_route = error
                .downcast_ref::<ServerRefused>()
                .is_some_and(|r| r.status == 404 && r.code.is_none());
            return Err(if no_route {
                ExportUnavailable.into()
            } else {
                error
            });
        }
    }
}
