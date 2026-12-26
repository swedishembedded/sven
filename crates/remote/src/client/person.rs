// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for getting every agent
// conversation out of a server for offline data processing for its clients.
// If your team needs expertise in agent conversation records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The reads of the person's own client: every conversation the person has
//! on the server ([`sven_control::remote::PERSON_CONVERSATIONS_ENDPOINT`]),
//! each one's journal and its stored payloads. Not fenced by an environment:
//! the key acts as the person, so only an unconfined computer key is
//! answered.

use sven_control::remote::{
    person_journal_endpoint, person_payload_endpoint, JournalPage, PersonConversationPage,
    PAYLOAD_LIMIT, PERSON_CONVERSATIONS_ENDPOINT,
};
use uuid::Uuid;

use super::errors::{refusal_error, Subject};
use super::{RemoteClient, REQUEST_TIMEOUT};

impl RemoteClient {
    /// A page of the person's conversations from `cursor` (none: the first).
    ///
    /// # Errors
    ///
    /// The key is refused or is not the person's own computer's, the server
    /// does not serve this read, or it cannot be asked.
    pub async fn person_conversations(
        &self,
        cursor: Option<&str>,
    ) -> anyhow::Result<PersonConversationPage> {
        let mut request = self
            .http
            .get(self.url(PERSON_CONVERSATIONS_ENDPOINT))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT);
        if let Some(cursor) = cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        let response = request.send().await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversations,
                "the list of the person's conversations",
            )
            .await);
        }
        Ok(response.json().await?)
    }

    /// The entries of the person's conversation `conversation` after `after`.
    ///
    /// # Errors
    ///
    /// The conversation is not the person's, the key is refused, or the
    /// server cannot be asked.
    pub async fn person_journal(
        &self,
        conversation: Uuid,
        after: u64,
    ) -> anyhow::Result<JournalPage> {
        let response = self
            .http
            .get(self.url(&person_journal_endpoint(conversation)))
            .query(&[("after", after.to_string())])
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversation(conversation),
                "the journal read",
            )
            .await);
        }
        Ok(response.json().await?)
    }

    /// The stored payload `digest` of the person's conversation, or `None`
    /// when the server does not hold it.
    ///
    /// # Errors
    ///
    /// The key is refused, the payload is larger than a payload can be
    /// ([`PAYLOAD_LIMIT`]), or the server cannot be asked.
    pub async fn person_payload(
        &self,
        conversation: Uuid,
        digest: &str,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let response = self
            .http
            .get(self.url(&person_payload_endpoint(conversation, digest)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversation(conversation),
                "the payload read",
            )
            .await);
        }
        let too_large =
            || anyhow::anyhow!("the payload {digest} is larger than {PAYLOAD_LIMIT} bytes");
        if response
            .content_length()
            .is_some_and(|n| n > PAYLOAD_LIMIT as u64)
        {
            return Err(too_large());
        }
        let bytes = response.bytes().await?;
        if bytes.len() > PAYLOAD_LIMIT {
            return Err(too_large());
        }
        Ok(Some(bytes.to_vec()))
    }
}
