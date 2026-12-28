// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A host's own calls to its server: attaching to and letting go of the
//! environment of its directory, who its token belongs to, and the command
//! stream.

use std::time::Duration;

use futures::{Stream, StreamExt};
use sven_control::remote::{
    AttachRequest, Attached, CommandEnvelope, UsageReport, WhoAmI, USAGE_ENDPOINT,
};
use uuid::Uuid;

use super::errors::{refusal_error, Subject, UnreadableCommand};
use super::{RemoteClient, StreamLimits, COMMAND_STREAM, REQUEST_TIMEOUT};
use crate::usage::{Delivery, UsageSink};

#[async_trait::async_trait]
impl UsageSink for RemoteClient {
    async fn deliver(&self, report: &UsageReport) -> anyhow::Result<Delivery> {
        self.report_usage(report).await
    }
}

impl RemoteClient {
    /// Attaches this host to the environment of `path` for `run`, and from
    /// then on names it on the command stream and uploads.
    ///
    /// # Errors
    ///
    /// The token is refused, another live host holds the environment
    /// ([`EnvironmentTaken`](super::EnvironmentTaken)), or the server cannot be asked.
    pub async fn attach_environment(
        &mut self,
        path: &str,
        run: Uuid,
        offers: sven_control::HostOffers,
    ) -> anyhow::Result<Uuid> {
        self.attach(path, run, sven_control::host_capabilities(offers), None)
            .await
    }

    /// Attaches this terminal to an environment of its own for `session` in
    /// `path`, where the session's conversation is: the terminal holds that
    /// conversation's lease with `run`, as `sven rc` holds a folder's. It
    /// says only that it keeps its journal with the server
    /// ([`sven_control::JOURNAL_CAPABILITY`]): it takes no command, so the
    /// server sends it none.
    ///
    /// # Errors
    ///
    /// As [`Self::attach_environment`]; another live run of the same session
    /// is [`EnvironmentTaken`](super::EnvironmentTaken).
    pub async fn attach_terminal(
        &mut self,
        path: &str,
        run: Uuid,
        session: Uuid,
    ) -> anyhow::Result<Uuid> {
        self.attach(
            path,
            run,
            sven_control::JOURNAL_CAPABILITY.to_string(),
            Some(session),
        )
        .await
    }

    async fn attach(
        &mut self,
        path: &str,
        run: Uuid,
        capabilities: String,
        session: Option<Uuid>,
    ) -> anyhow::Result<Uuid> {
        let response = self
            .http
            .post(self.url("environment"))
            .bearer_auth(&self.token)
            // What this host honours: a turn marked `ask_every_tool` puts
            // every tool call to the server, so the server may send it one.
            .header(sven_control::HOST_CAPABILITIES_HEADER, capabilities)
            .timeout(REQUEST_TIMEOUT)
            .json(&AttachRequest {
                path: path.to_string(),
                run,
                session,
            })
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(
                refusal_error(response, Subject::Environment, "attaching the environment").await,
            );
        }
        let attached: Attached = response.json().await?;
        self.attached = Some((attached.environment_id, run));
        Ok(attached.environment_id)
    }

    /// Lets the environment go as this host stops, so `sven rc` started
    /// there again attaches at once. Best effort: a host that cannot say so
    /// is let go once it has been silent for a while.
    ///
    /// # Errors
    ///
    /// The server could not be told.
    pub async fn detach_environment(&self) -> anyhow::Result<()> {
        if self.attached.is_none() {
            return Ok(());
        }
        let response = self
            .http
            .delete(self.url("environment"))
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(
                refusal_error(response, Subject::Environment, "detaching the environment").await,
            );
        }
        Ok(())
    }

    /// Posts the load of this machine to the server, which answers whether
    /// it takes such reports at all (a server without the endpoint answers
    /// 404 or 405).
    ///
    /// # Errors
    ///
    /// The server could not be reached or refused the report.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // `usage.rs` measures on Linux alone
    pub(crate) async fn report_usage(&self, report: &UsageReport) -> anyhow::Result<Delivery> {
        let response = self
            .http
            .post(self.url(USAGE_ENDPOINT))
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(report)
            .send()
            .await?;
        match response.status().as_u16() {
            200..=299 => Ok(Delivery::Accepted),
            404 | 405 => Ok(Delivery::Unsupported),
            _ => Err(refusal_error(response, Subject::Environment, "reporting usage").await),
        }
    }

    /// `?environment=&run=` for the host's own requests, once attached.
    /// The environment this host attached to and the run it attached with.
    pub(crate) fn attached(&self) -> Option<(Uuid, Uuid)> {
        self.attached
    }

    pub(super) fn environment_query(&self) -> Vec<(&'static str, String)> {
        self.attached
            .map(|(environment, run)| {
                vec![
                    ("environment", environment.to_string()),
                    ("run", run.to_string()),
                ]
            })
            .unwrap_or_default()
    }

    /// Who the token belongs to.
    ///
    /// # Errors
    ///
    /// The token is refused (`401`/`403`), or the server cannot be asked.
    pub async fn whoami(&self) -> anyhow::Result<WhoAmI> {
        let response = self
            .http
            .get(self.url("whoami"))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(refusal_error(response, Subject::Environment, "whoami").await);
        }
        Ok(response.json().await?)
    }

    /// The commands after `after`, as they arrive. Ends when the server closes
    /// the stream; the caller reconnects from the last `seq` it took.
    ///
    /// # Errors
    ///
    /// The stream cannot be opened, or the token is refused.
    pub async fn commands(
        &self,
        after: u64,
    ) -> anyhow::Result<impl Stream<Item = anyhow::Result<CommandEnvelope>> + Send + 'static> {
        self.commands_within(after, COMMAND_STREAM).await
    }

    /// [`Self::commands`], held to `limits`: a stream that does not open in
    /// time is an error, and one that falls silent ends with one.
    pub(crate) async fn commands_within(
        &self,
        after: u64,
        limits: StreamLimits,
    ) -> anyhow::Result<impl Stream<Item = anyhow::Result<CommandEnvelope>> + Send + 'static> {
        let request = self
            .http
            .get(self.url("commands"))
            .query(&[("after", after)])
            .query(&self.environment_query())
            .bearer_auth(&self.token)
            .header("accept", "text/event-stream")
            .send();
        let response = tokio::time::timeout(limits.open, request)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "the command stream did not open within {} s",
                    limits.open.as_secs_f32()
                )
            })??;
        if !response.status().is_success() {
            return Err(refusal_error(response, Subject::Environment, "the command stream").await);
        }
        let mut decoder = sven_http::sse::Events::new(MAX_COMMAND_EVENT_BYTES);
        Ok(
            idle_bounded(response.bytes_stream(), limits.idle, "the command stream").flat_map(
                move |chunk| {
                    let parsed: Vec<anyhow::Result<CommandEnvelope>> = match chunk {
                        Err(e) => vec![Err(anyhow::anyhow!("the command stream broke: {e}"))],
                        Ok(bytes) => match decoder.push(&bytes) {
                            Err(e) => vec![Err(anyhow::anyhow!("the command stream: {e}"))],
                            Ok(payloads) => payloads
                                .into_iter()
                                .map(|data| decode_command(&data))
                                .collect(),
                        },
                    };
                    futures::stream::iter(parsed)
                },
            ),
        )
    }
}

/// `chunks`, ended by an error once `idle` passes without one: any chunk,
/// a keepalive comment included, proves the connection is alive.
pub(super) fn idle_bounded<B: Send + 'static>(
    chunks: impl Stream<Item = reqwest::Result<B>> + Send + 'static,
    idle: Duration,
    what: &'static str,
) -> impl Stream<Item = anyhow::Result<B>> + Send + 'static {
    futures::stream::unfold(Some(Box::pin(chunks)), move |chunks| async move {
        let mut chunks = chunks?;
        match tokio::time::timeout(idle, chunks.next()).await {
            Ok(Some(chunk)) => Some((chunk.map_err(anyhow::Error::from), Some(chunks))),
            Ok(None) => None,
            Err(_) => Some((
                Err(anyhow::anyhow!(
                    "{what} was silent for {} s",
                    idle.as_secs_f32()
                )),
                None,
            )),
        }
    })
}

/// The most one undelivered command event may hold.
const MAX_COMMAND_EVENT_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn decode_command(data: &str) -> anyhow::Result<CommandEnvelope> {
    serde_json::from_str(data).map_err(|e| {
        let seq = serde_json::from_str::<serde_json::Value>(data)
            .ok()
            .and_then(|value| value.get("seq")?.as_u64());
        UnreadableCommand {
            seq,
            reason: e.to_string(),
        }
        .into()
    })
}
