// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The calls about the conversations of the host's own environment: listing
//! them, starting one here, and the server's catalogue of models a person
//! picks from, so a local front shows what the server's interface shows.

use sven_control::remote::{
    ArchiveView, ConversationPage, ConversationSummary, NewConversation, CONVERSATIONS_ENDPOINT,
};

use super::errors::{refusal_error, Subject};
use super::{RemoteClient, REQUEST_TIMEOUT};

/// The endpoint, relative to `control_url`, of the models a person of this
/// host picks from, as the server's own interface presents them.
const MODELS_ENDPOINT: &str = "models";

impl RemoteClient {
    /// The conversations of this host's environment, latest activity first,
    /// from `cursor` (none: the first page).
    ///
    /// # Errors
    ///
    /// The host is not attached, the token is refused, another run holds the
    /// environment, or the server cannot be asked.
    pub async fn list_conversations(
        &self,
        cursor: Option<&str>,
    ) -> anyhow::Result<ConversationPage> {
        self.search_conversations(cursor, None, ArchiveView::Active)
            .await
    }

    /// [`Self::list_conversations`], only those whose title contains `query`
    /// (the server's own search, case-insensitive), of the archive `view`.
    ///
    /// # Errors
    ///
    /// As [`Self::list_conversations`].
    pub async fn search_conversations(
        &self,
        cursor: Option<&str>,
        query: Option<&str>,
        view: ArchiveView,
    ) -> anyhow::Result<ConversationPage> {
        anyhow::ensure!(self.attached.is_some(), "the host is not attached yet");
        let mut request = self
            .http
            .get(self.url(CONVERSATIONS_ENDPOINT))
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT);
        if let Some(cursor) = cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        if let Some(query) = query.filter(|q| !q.trim().is_empty()) {
            request = request.query(&[("q", query)]);
        }
        // The default list is what a server without an archive answers too.
        if view != ArchiveView::Active {
            request = request.query(&[("archive", view.as_str())]);
        }
        let response = request.send().await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversations,
                "listing the conversations",
            )
            .await);
        }
        Ok(response.json().await?)
    }

    /// Starts a conversation on this host's environment, or, for an `id` the
    /// server already has for this host, answers that one again.
    ///
    /// # Errors
    ///
    /// The host is not attached, the token is refused, the server will not
    /// start one (its reason), or it cannot be asked.
    pub async fn create_conversation(
        &self,
        new: &NewConversation,
    ) -> anyhow::Result<ConversationSummary> {
        anyhow::ensure!(self.attached.is_some(), "the host is not attached yet");
        let response = self
            .http
            .post(self.url(CONVERSATIONS_ENDPOINT))
            .query(&self.environment_query())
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

    /// The server's catalogue of models a person of this host picks from,
    /// as its own interface presents them. Passed on as the server wrote it:
    /// the host does not choose for the person, it only relays the list.
    ///
    /// # Errors
    ///
    /// The token is refused, or the server cannot be asked.
    pub async fn models(&self) -> anyhow::Result<serde_json::Value> {
        let response = self
            .http
            .get(self.url(MODELS_ENDPOINT))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(response, Subject::Conversations, "the model list").await);
        }
        Ok(response.json().await?)
    }
}

#[cfg(test)]
#[path = "conversations_tests.rs"]
mod tests;
