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
    person_journal_endpoint, person_payload_endpoint, ConversationSummary, JournalPage,
    NewPersonConversation, PersonConversationPage, PersonPlaces, PAYLOAD_LIMIT,
    PERSON_CONVERSATIONS_ENDPOINT, PERSON_ENVIRONMENTS_ENDPOINT,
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

    /// The places the person can start a conversation in: their environments
    /// and the directories of their computers.
    ///
    /// # Errors
    ///
    /// The key is refused or is not the person's own computer's, the server
    /// does not serve this read, or it cannot be asked.
    pub async fn person_places(&self) -> anyhow::Result<PersonPlaces> {
        let response = self
            .http
            .get(self.url(PERSON_ENVIRONMENTS_ENDPOINT))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversations,
                "the list of the person's places",
            )
            .await);
        }
        Ok(response.json().await?)
    }

    /// Starts a conversation of the person in one of their places, with
    /// nothing said yet; for an `id` already started there, answers that one.
    ///
    /// # Errors
    ///
    /// The place is not the person's (the server's reason), the key is
    /// refused, the server does not serve this, or it cannot be asked.
    pub async fn start_person_conversation(
        &self,
        new: &NewPersonConversation,
    ) -> anyhow::Result<ConversationSummary> {
        let response = self
            .http
            .post(self.url(PERSON_CONVERSATIONS_ENDPOINT))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(new)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversations,
                "starting the conversation",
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

/// One event of a conversation's journal stream.
#[derive(Debug, Clone, PartialEq)]
pub enum JournalEvent {
    /// An entry, in order of its number.
    Entry(sven_journal::RawEntry),
    /// A piece of an answer being written, as its host placed it.
    Frame(sven_interaction::Frame),
}

/// The most one event of the journal stream may hold.
const MAX_JOURNAL_EVENT_BYTES: usize = 8 * 1024 * 1024;

/// How long the journal stream may stay silent: the server pings it.
const JOURNAL_STREAM_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// An event's data as an entry, a frame, or nothing to take (a ping, the
/// facts that wait for the host).
fn journal_event(data: &str) -> anyhow::Result<Option<JournalEvent>> {
    let value: serde_json::Value =
        serde_json::from_str(data).map_err(|e| anyhow::anyhow!("the journal stream: {e}"))?;
    if value.get("seq").is_some() && value.get("body").is_some() {
        return Ok(Some(JournalEvent::Entry(serde_json::from_value(value)?)));
    }
    if value.get("event").is_some() {
        return Ok(Some(JournalEvent::Frame(serde_json::from_value(value)?)));
    }
    Ok(None)
}

impl RemoteClient {
    /// The person's conversation `conversation` as it is written: its
    /// entries after `after`, then each new one and each piece of an answer
    /// being written, until the stream ends or falls silent.
    ///
    /// # Errors
    ///
    /// The conversation is not the person's, the key is refused, or the
    /// server cannot be asked.
    pub async fn person_journal_stream(
        &self,
        conversation: Uuid,
        after: u64,
    ) -> anyhow::Result<impl futures::Stream<Item = anyhow::Result<JournalEvent>> + Send + 'static>
    {
        use futures::StreamExt as _;
        let response = self
            .http
            .get(self.url(&format!("{}/stream", person_journal_endpoint(conversation))))
            .query(&[("after", after.to_string())])
            .bearer_auth(&self.token)
            .header("accept", "text/event-stream")
            .timeout(std::time::Duration::from_secs(24 * 3600))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversation(conversation),
                "the journal stream",
            )
            .await);
        }
        let mut decoder = sven_http::sse::Events::new(MAX_JOURNAL_EVENT_BYTES);
        Ok(super::environment::idle_bounded(
            response.bytes_stream(),
            JOURNAL_STREAM_IDLE,
            "the journal stream",
        )
        .flat_map(move |chunk| {
            let parsed: Vec<anyhow::Result<JournalEvent>> = match chunk {
                Err(e) => vec![Err(anyhow::anyhow!("the journal stream broke: {e}"))],
                Ok(bytes) => match decoder.push(&bytes) {
                    Err(e) => vec![Err(anyhow::anyhow!("the journal stream: {e}"))],
                    Ok(datas) => datas
                        .iter()
                        .filter_map(|d| journal_event(d).transpose())
                        .collect(),
                },
            };
            futures::stream::iter(parsed)
        }))
    }
}

#[cfg(test)]
#[path = "person_places_tests.rs"]
mod places_tests;
