// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a person does to a conversation of this host besides writing to it,
//! asked of the server on their behalf by a front: rename it, let its calls
//! run without asking, delete it, answer again, change a message, read what
//! it cost, and fetch a file of it. The server does each exactly as from its
//! own interface; only conversations that run on this host are found.

use sven_control::remote::SentMessage;
use uuid::Uuid;

use super::errors::{refusal_error, Subject};
use super::{RemoteClient, REQUEST_TIMEOUT};

/// The largest file a front fetches through the host.
pub const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;

/// A file of a conversation: its type and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationFile {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

fn conversation(id: Uuid) -> String {
    format!("conversations/{id}")
}

impl RemoteClient {
    async fn checked(
        &self,
        id: Uuid,
        response: reqwest::Response,
        what: &str,
    ) -> anyhow::Result<reqwest::Response> {
        if !response.status().is_success() {
            return Err(refusal_error(response, Subject::Conversation(id), what).await);
        }
        Ok(response)
    }

    /// Renames conversation `id`, and/or lets its calls run without asking
    /// (`auto_approve`).
    ///
    /// # Errors
    ///
    /// The token is refused, the conversation does not run on this host, the
    /// server refuses the change, or it cannot be asked.
    pub async fn update_conversation(
        &self,
        id: Uuid,
        title: Option<&str>,
        auto_approve: Option<bool>,
    ) -> anyhow::Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), title.into());
        }
        if let Some(auto) = auto_approve {
            body.insert("autoApprove".into(), auto.into());
        }
        anyhow::ensure!(!body.is_empty(), "nothing to change");
        let response = self
            .http
            .patch(self.url(&conversation(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&body)
            .send()
            .await?;
        self.checked(id, response, "changing the conversation")
            .await
            .map(drop)
    }

    /// Archives conversation `id`, or takes it out of the archive: out of the
    /// default list and kept, or back in it (SL-SPEC-014 ARC-3).
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`].
    pub async fn archive_conversation(&self, id: Uuid, archived: bool) -> anyhow::Result<()> {
        let response = self
            .http
            .patch(self.url(&conversation(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&serde_json::json!({"archived": archived}))
            .send()
            .await?;
        self.checked(id, response, "archiving the conversation")
            .await
            .map(drop)
    }

    /// Says that the import of conversation `id` is complete: a local
    /// session shared after it started, hidden until now, shows from now on.
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`].
    pub async fn mark_imported(&self, id: Uuid) -> anyhow::Result<()> {
        let response = self
            .http
            .patch(self.url(&conversation(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&serde_json::json!({"imported": true}))
            .send()
            .await?;
        self.checked(id, response, "finishing the import")
            .await
            .map(drop)
    }

    /// Deletes conversation `id` at the server (the host is told to close
    /// its session).
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`].
    pub async fn delete_conversation(&self, id: Uuid) -> anyhow::Result<()> {
        let response = self
            .http
            .delete(self.url(&conversation(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        self.checked(id, response, "deleting the conversation")
            .await
            .map(drop)
    }

    /// Answers the last message of conversation `id` again; the new answer's
    /// id (its turn's `answer_id`).
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`]; [`super::Busy`] while an answer is written
    /// or when there is nothing to answer again.
    pub async fn regenerate(&self, id: Uuid) -> anyhow::Result<Uuid> {
        let response = self
            .http
            .post(self.url(&format!("{}/regenerate", conversation(id))))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let response = self.checked(id, response, "answering again").await?;
        Ok(response.json::<SentMessage>().await?.message_id)
    }

    /// Replaces the person's message `message_id` of conversation `id` with
    /// `text`, dropping what followed it, and answers it; the new answer's id.
    ///
    /// # Errors
    ///
    /// As [`Self::regenerate`].
    pub async fn edit_message(
        &self,
        id: Uuid,
        message_id: &str,
        text: &str,
    ) -> anyhow::Result<Uuid> {
        let response = self
            .http
            .post(self.url(&format!("{}/edit", conversation(id))))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&serde_json::json!({ "message_id": message_id, "text": text }))
            .send()
            .await?;
        let response = self.checked(id, response, "changing the message").await?;
        Ok(response.json::<SentMessage>().await?.message_id)
    }

    /// What conversation `id` has cost, in millionths of a US dollar.
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`].
    pub async fn conversation_cost(&self, id: Uuid) -> anyhow::Result<u64> {
        let response = self
            .http
            .get(self.url(&format!("{}/cost", conversation(id))))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let response = self.checked(id, response, "reading the cost").await?;
        let body: serde_json::Value = response.json().await?;
        body.get("charged_micro_usd")
            .and_then(serde_json::Value::as_str)
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("the cost was not a number"))
    }

    /// File `file_id` of conversation `id`, at most [`MAX_FILE_BYTES`].
    ///
    /// # Errors
    ///
    /// As [`Self::update_conversation`]; the file is larger, or not complete.
    pub async fn conversation_file(
        &self,
        id: Uuid,
        file_id: &str,
    ) -> anyhow::Result<ConversationFile> {
        let response = self
            .http
            .get(self.url(&format!("{}/files/{file_id}", conversation(id))))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let mut response = self.checked(id, response, "fetching the file").await?;
        let media_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            anyhow::ensure!(
                bytes.len() + chunk.len() <= MAX_FILE_BYTES,
                "the file is larger than {} MiB",
                MAX_FILE_BYTES / 1024 / 1024
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(ConversationFile { media_type, bytes })
    }
}

#[cfg(test)]
#[path = "manage_tests.rs"]
mod tests;
