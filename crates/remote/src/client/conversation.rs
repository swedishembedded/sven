// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The calls a host makes for one conversation: its shared document, the
//! files and messages a person adds to it, the approvals they decide, and
//! the events the host uploads.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sven_control::remote::{
    conversation_approvals_endpoint, conversation_doc_endpoint,
    conversation_file_complete_endpoint, conversation_file_endpoint, conversation_files_endpoint,
    conversation_messages_endpoint, EventBatch, SentMessage,
};
use uuid::Uuid;

use super::errors::{refusal_error, Subject};
use super::upload::{complete_timeout, upload_timeout, UploadSource};
use super::{RemoteClient, REQUEST_TIMEOUT};

impl RemoteClient {
    /// The update that brings a replica of conversation `id`'s shared
    /// document, whose state vector is `state_vector`, up to the server's.
    ///
    /// # Errors
    ///
    /// The token is refused, the conversation is not one that runs on this
    /// host ([`super::ConversationNotFound`]), or the server cannot be asked.
    pub async fn sync_conversation(
        &self,
        id: Uuid,
        state_vector: &[u8],
    ) -> anyhow::Result<Vec<u8>> {
        let response = self
            .http
            .get(self.url(&conversation_doc_endpoint(id)))
            .query(&[("sv", URL_SAFE_NO_PAD.encode(state_vector))])
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(
                response,
                Subject::Conversation(id),
                "the conversation's document",
            )
            .await);
        }
        Ok(response.bytes().await?.to_vec())
    }

    /// Uploads `source` to conversation `id`'s files; its id. The bytes go
    /// straight to the store the server names, which is sent no key, and are
    /// streamed from the file `source` opened. A file declared and then not
    /// completed (the store refused it, the call failed or was given up) is
    /// taken back from the server, so it holds none of the person's room.
    ///
    /// # Errors
    ///
    /// The file cannot be read or changed while it was read, the token is
    /// refused, the conversation does not run on this host
    /// ([`super::ConversationNotFound`]), the server refuses the file (its reason),
    /// or the store does not take it.
    pub async fn upload_to_conversation(
        &self,
        id: Uuid,
        source: UploadSource,
    ) -> anyhow::Result<String> {
        self.declare_and_upload(id, source, false).await
    }

    /// Shares `source` with the person as a file of conversation `id`, as
    /// [`Self::upload_to_conversation`] does, declared as the agent's share:
    /// the server counts it apart from what the person attaches, and answers
    /// bytes it already holds under the same name with that file, so nothing
    /// is sent twice.
    ///
    /// # Errors
    ///
    /// As [`Self::upload_to_conversation`].
    pub async fn share_to_conversation(
        &self,
        id: Uuid,
        source: UploadSource,
    ) -> anyhow::Result<String> {
        self.declare_and_upload(id, source, true).await
    }

    async fn declare_and_upload(
        &self,
        id: Uuid,
        source: UploadSource,
        shared: bool,
    ) -> anyhow::Result<String> {
        Ok(self
            .declare_upload_versioned(id, source, shared, None)
            .await?
            .0)
    }

    /// [`Self::declare_and_upload`] that, given `versioned`, declares the file
    /// as a version of a path made by a step, and answers the version the
    /// server numbered for it once it has checked the bytes, when it says one. A file the
    /// conversation already holds at that path with those bytes answers its
    /// version without a second upload.
    pub(super) async fn declare_upload_versioned(
        &self,
        id: Uuid,
        source: UploadSource,
        shared: bool,
        versioned: Option<&super::versions::VersionedFile<'_>>,
    ) -> anyhow::Result<(String, Option<super::versions::PublishedVersion>)> {
        let (source, sha256) = source.hashed().await?;
        let name = source.name().to_owned();
        let size = source.size();
        // A query parameter, not a field: a server that does not know shares
        // refuses a declaration with fields it does not know, and ignores it.
        let endpoint = conversation_files_endpoint(id);
        let endpoint = if shared {
            format!("{endpoint}?origin=shared")
        } else {
            endpoint
        };
        let declared = self
            .http
            .post(self.url(&endpoint))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&super::versions::declaration(
                &name,
                source.mime_type(),
                size,
                &sha256,
                versioned,
            ))
            .send()
            .await?;
        let declared = refused_unless_ok(declared, id, "attaching the file").await?;
        let answer: serde_json::Value = declared.json().await?;
        let file_id = answer["file"]["uri"]
            .as_str()
            .and_then(|uri| uri.rsplit('/').next())
            .filter(|file_id| !file_id.is_empty())
            .ok_or_else(|| anyhow::anyhow!("the server named no file for {name}"))?
            .to_string();
        // Bytes the conversation already holds: that file, nothing to send.
        if shared && answer.get("upload").is_none() {
            let version = versioned
                .map(|_| super::versions::accept(&answer, &sha256))
                .transpose()?;
            return Ok((file_id, version.flatten()));
        }
        let mut pending = Abandoned::new(self.clone(), id, file_id.clone());
        let url = answer["upload"]["url"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("the server named no place to upload {name}"))?;
        let mut put = self
            .http
            .put(url)
            .timeout(upload_timeout(size))
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(source.body());
        for (header, value) in answer["upload"]["headers"]
            .as_object()
            .into_iter()
            .flatten()
        {
            if let Some(value) = value.as_str() {
                put = put.header(header.as_str(), value);
            }
        }
        let stored = put.send().await?;
        anyhow::ensure!(
            stored.status().is_success(),
            "uploading {name} answered {}",
            stored.status()
        );
        let completed = self
            .http
            .post(self.url(&conversation_file_complete_endpoint(id, &file_id)))
            .bearer_auth(&self.token)
            .timeout(complete_timeout(size))
            .json(&serde_json::json!({}))
            .send()
            .await?;
        let completed = refused_unless_ok(completed, id, "completing the upload").await?;
        pending.done();
        // Only a server that keeps versions answers one; the body of an older
        // server's completion is not read.
        let version = match versioned {
            Some(_) => {
                let answer = completed.json::<serde_json::Value>().await.ok();
                answer
                    .map(|answer| super::versions::accept(&answer, &sha256))
                    .transpose()?
                    .flatten()
            }
            None => None,
        };
        Ok((file_id, version))
    }

    /// Takes back file `file_id` of conversation `id`, declared and never
    /// completed. Best effort: the server also sweeps such files later.
    async fn abandon_upload(&self, id: Uuid, file_id: &str) {
        let taken = self
            .http
            .delete(self.url(&conversation_file_endpoint(id, file_id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await;
        if let Err(e) = taken {
            tracing::warn!("conversation {id}: an unfinished upload was not taken back: {e}");
        }
    }

    /// Adds `text` to conversation `id` as the person's next message, with
    /// the files `attachments` names (uploaded with
    /// [`Self::upload_to_conversation`]); the server then asks this host to
    /// answer it.
    ///
    /// # Errors
    ///
    /// The token is refused, the conversation does not run on this host
    /// ([`super::ConversationNotFound`]), it is answering already ([`super::Busy`]), the
    /// machine it runs on is not connected ([`super::Disconnected`]), or
    /// the server cannot be asked.
    ///
    /// `request_id` names this sending: posted again (a retry after a lost
    /// answer) it starts no second answer. Answers the id of the answer the
    /// server opened for the message (the `answer_id` of its turn), when the
    /// server says it.
    pub async fn send_to_conversation(
        &self,
        id: Uuid,
        text: &str,
        attachments: &[String],
        request_id: Uuid,
    ) -> anyhow::Result<Option<Uuid>> {
        self.send_with_model(id, text, attachments, request_id, None)
            .await
    }

    /// [`Self::send_to_conversation`], answered by `model`: the server makes
    /// it the conversation's model from this turn on, as when the person
    /// picks it in its own interface.
    ///
    /// # Errors
    ///
    /// As [`Self::send_to_conversation`].
    pub async fn send_with_model(
        &self,
        id: Uuid,
        text: &str,
        attachments: &[String],
        request_id: Uuid,
        model: Option<&str>,
    ) -> anyhow::Result<Option<Uuid>> {
        let mut body = serde_json::json!({ "text": text, "request_id": request_id });
        if let Some(model) = model {
            body["model"] = serde_json::json!(model);
        }
        // Named only when there are some: a server from before files takes
        // nothing but the text.
        if !attachments.is_empty() {
            body["attachments"] = serde_json::json!(attachments);
        }
        self.post_message(id, &body).await
    }

    /// Sends `text` into the turn running in conversation `id`, to steer it:
    /// the server hands it to the host as a steering input, which the turn
    /// takes at its next safe point and records as the person's message
    /// there. Answers the id of the answer it opened, as
    /// [`Self::send_to_conversation`] does.
    ///
    /// # Errors
    ///
    /// As [`Self::send_to_conversation`]; a server that does not steer
    /// refuses it as a message to a busy conversation.
    pub async fn steer_conversation(
        &self,
        id: Uuid,
        text: &str,
        request_id: Uuid,
    ) -> anyhow::Result<Option<Uuid>> {
        let body = serde_json::json!({ "text": text, "request_id": request_id, "steer": true });
        self.post_message(id, &body).await
    }

    /// Posts `body` as a message of conversation `id`.
    async fn post_message(
        &self,
        id: Uuid,
        body: &serde_json::Value,
    ) -> anyhow::Result<Option<Uuid>> {
        let response = self
            .http
            .post(self.url(&conversation_messages_endpoint(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(
                refusal_error(response, Subject::Conversation(id), "sending the message").await,
            );
        }
        Ok(response
            .json::<SentMessage>()
            .await
            .ok()
            .map(|sent| sent.message_id))
    }

    /// Allows (`approve`) or refuses tool call `call_id` waiting in
    /// conversation `id`. False when nothing waits for that decision any
    /// more (it was decided elsewhere, or the answer ended).
    ///
    /// # Errors
    ///
    /// The token is refused, or the server cannot be asked.
    pub async fn decide_approval(
        &self,
        id: Uuid,
        call_id: &str,
        approve: bool,
    ) -> anyhow::Result<bool> {
        let response = self
            .http
            .post(self.url(&conversation_approvals_endpoint(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(&serde_json::json!({ "callId": call_id, "approve": approve }))
            .send()
            .await?;
        if response.status().as_u16() == 404 {
            return Ok(false);
        }
        if !response.status().is_success() {
            return Err(
                refusal_error(response, Subject::Conversation(id), "deciding the call").await,
            );
        }
        Ok(true)
    }

    /// Uploads `batch`.
    ///
    /// # Errors
    ///
    /// Not stored; the caller sends the same batch again.
    pub async fn post_events(&self, batch: &EventBatch) -> anyhow::Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let compressed = self.compress_events.load(Relaxed);
        let mut response = self.send_events(batch, compressed).await?;
        if compressed && response.status() == reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE {
            self.compress_events.store(false, Relaxed);
            response = self.send_events(batch, false).await?;
        } else if !compressed && sven_model_drivers::compression::takes_gzip(response.headers()) {
            self.compress_events.store(true, Relaxed);
        }
        if !response.status().is_success() {
            return Err(refusal_error(response, Subject::Environment, "the event upload").await);
        }
        Ok(())
    }

    /// Sends `batch`, gzip-compressed when `compressed`.
    async fn send_events(
        &self,
        batch: &EventBatch,
        compressed: bool,
    ) -> anyhow::Result<reqwest::Response> {
        let request = self
            .http
            .post(self.url("events"))
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT);
        let request = if compressed {
            request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::CONTENT_ENCODING, "gzip")
                .body(sven_model_drivers::compression::gzip_json(batch)?)
        } else {
            request.json(batch)
        };
        Ok(request.send().await?)
    }
}

/// `response`, unless the server refused it: see [`refusal_error`].
async fn refused_unless_ok(
    response: reqwest::Response,
    id: Uuid,
    doing: &str,
) -> anyhow::Result<reqwest::Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    Err(refusal_error(response, Subject::Conversation(id), doing).await)
}

/// A declared upload that, dropped before [`Abandoned::done`] (an error, or
/// the call given up), is taken back from the server.
struct Abandoned {
    client: Option<RemoteClient>,
    id: Uuid,
    file_id: String,
}

impl Abandoned {
    fn new(client: RemoteClient, id: Uuid, file_id: String) -> Self {
        Self {
            client: Some(client),
            id,
            file_id,
        }
    }

    fn done(&mut self) {
        self.client = None;
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        let Some(client) = self.client.take() else {
            return;
        };
        let (id, file_id) = (self.id, std::mem::take(&mut self.file_id));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { client.abandon_upload(id, &file_id).await });
        }
    }
}
