// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! An interactive client's presence renewals
//! ([`sven_control::presence::PRESENCE_ENDPOINT`]), and what each answer
//! means to the renewal loop ([`crate::presence`]).

use std::time::Duration;

use async_trait::async_trait;

use sven_control::presence::{
    PresenceGrant, PresenceRefusal, PresenceRenewal, OBSOLETE_GENERATION, PRESENCE_ENDPOINT,
};

use super::RemoteClient;

/// What the server made of a renewal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Granted(PresenceGrant),
    /// `409 obsolete_generation`: a newer connection of the instance holds it.
    Obsolete,
    /// `429`, with the `Retry-After` it gave.
    RateLimited(Duration),
    /// 404 or 405: a server without presence.
    Unsupported,
    /// A refusal retrying cannot change (401 `not_a_machine_key`, 400), by
    /// its code.
    Refused(String),
}

/// Where renewals go.
#[async_trait]
pub(crate) trait PresenceSink: Send + Sync {
    /// Posts `renewal`.
    ///
    /// # Errors
    ///
    /// The server could not be reached, or failed (5xx): worth trying again.
    async fn renew(&self, renewal: &PresenceRenewal) -> anyhow::Result<Answer>;
}

/// How long one renewal may take: far less than a lease, so a slow one is
/// given up and the next one is on time.
const RENEWAL_TIMEOUT: Duration = Duration::from_secs(10);

/// What a `429` without a readable `Retry-After` waits.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

#[async_trait]
impl PresenceSink for RemoteClient {
    async fn renew(&self, renewal: &PresenceRenewal) -> anyhow::Result<Answer> {
        let response = self
            .http
            .post(self.url(PRESENCE_ENDPOINT))
            .bearer_auth(&self.token)
            .timeout(RENEWAL_TIMEOUT)
            .json(renewal)
            .send()
            .await?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(DEFAULT_RETRY_AFTER, Duration::from_secs);
        match status {
            200..=299 if renewal.disconnect => Ok(Answer::Granted(PresenceGrant {
                renew_seconds: 0,
                lease_seconds: 0,
            })),
            200..=299 => Ok(Answer::Granted(response.json().await?)),
            404 | 405 => Ok(Answer::Unsupported),
            429 => Ok(Answer::RateLimited(retry_after)),
            500..=599 => anyhow::bail!("the server failed renewing presence ({status})"),
            _ => {
                let code = response
                    .json::<PresenceRefusal>()
                    .await
                    .map(|r| r.code)
                    .unwrap_or_default();
                if status == 409 && code == OBSOLETE_GENERATION {
                    Ok(Answer::Obsolete)
                } else {
                    Ok(Answer::Refused(if code.is_empty() {
                        status.to_string()
                    } else {
                        code
                    }))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use sven_control::presence::PresenceClient;
    use sven_test_support::http::{Response, Server};

    use super::*;

    fn renewal(disconnect: bool) -> PresenceRenewal {
        PresenceRenewal {
            client: PresenceClient::Cli,
            instance: "cli-0123abcd".into(),
            generation: 2,
            activity: true,
            disconnect,
        }
    }

    /// Each answer of the server's presence route, as it writes them, and
    /// what the loop is told.
    #[tokio::test]
    async fn each_answer_of_the_server_steers_the_loop() {
        let cases: Vec<(Response, Answer)> = vec![
            (
                Response::json(200, r#"{"renew_seconds":30,"lease_seconds":120}"#),
                Answer::Granted(PresenceGrant {
                    renew_seconds: 30,
                    lease_seconds: 120,
                }),
            ),
            (
                Response::json(
                    409,
                    r#"{"error":"a newer connection of this client holds its presence","code":"obsolete_generation"}"#,
                ),
                Answer::Obsolete,
            ),
            (
                Response::json(
                    429,
                    r#"{"error":"too many presence renewals","code":"too_many_requests"}"#,
                )
                .header("Retry-After", "17"),
                Answer::RateLimited(Duration::from_secs(17)),
            ),
            (
                Response::json(
                    401,
                    r#"{"error":"not a computer's key","code":"not_a_machine_key"}"#,
                ),
                Answer::Refused("not_a_machine_key".into()),
            ),
            (Response::new(404), Answer::Unsupported),
            (Response::new(400), Answer::Refused("400".into())),
        ];
        for (response, expected) in cases {
            let server = Server::start(move |_| response.clone());
            let client =
                RemoteClient::new(&format!("{}/api/workspace", server.url()), "key").unwrap();
            assert_eq!(client.renew(&renewal(false)).await.unwrap(), expected);
            let request = &server.requests()[0];
            assert_eq!(request.path, "/api/workspace/presence");
            assert_eq!(request.header("authorization"), Some("Bearer key"));
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(
                body,
                serde_json::json!({"client":"cli","instance":"cli-0123abcd","generation":2,"activity":true})
            );
        }
    }

    #[tokio::test]
    async fn a_failing_server_is_tried_again_and_a_goodbye_needs_no_grant() {
        let server = Server::start(|_| Response::new(503));
        let client = RemoteClient::new(&server.url(), "key").unwrap();
        assert!(client.renew(&renewal(false)).await.is_err());
        let server = Server::start(|_| Response::json(200, r#"{"disconnected":true}"#));
        let client = RemoteClient::new(&server.url(), "key").unwrap();
        assert!(matches!(
            client.renew(&renewal(true)).await.unwrap(),
            Answer::Granted(_)
        ));
    }
}
