// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! A host's diagnostic report of a conversation on its server (capability
//! `diagnostics`, `docs/guides/diagnostics.md`): reading what the person
//! wants done with reports before an analysis, and sending its findings.
//! Only a conversation that runs on this host is found.

use async_trait::async_trait;
use serde::Deserialize;
use sven_control::remote::conversation_diagnostic_report_endpoint;
use sven_diagnostics::{DiagnosticsMode, Receipt, ServerState, Submission, SubmitError, Submitter};
use uuid::Uuid;

use super::{RemoteClient, REQUEST_TIMEOUT};

#[derive(Deserialize)]
struct Held {
    mode: DiagnosticsMode,
    #[serde(default)]
    report: Option<HeldReport>,
}

#[derive(Deserialize)]
struct HeldReport {
    revision: u32,
}

#[derive(Deserialize)]
struct Stored {
    report: StoredReport,
    #[serde(default)]
    replayed: bool,
}

#[derive(Deserialize)]
struct StoredReport {
    revision: u32,
    #[serde(default)]
    submitted: bool,
}

/// A server's refusal: `{error, code}`, and the newest `revision` of a
/// stale one.
#[derive(Deserialize, Default)]
struct Refusal {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    revision: Option<u32>,
}

impl RemoteClient {
    /// What the server holds of conversation `id`'s report, and whether its
    /// person wants reports ([`ServerState::mode`]).
    ///
    /// # Errors
    ///
    /// [`SubmitError::FeatureOff`] (`404 feature_off`) or a failure to ask.
    pub async fn diagnostic_report_state(&self, id: Uuid) -> Result<ServerState, SubmitError> {
        let response = self
            .http
            .get(self.url(&conversation_diagnostic_report_endpoint(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(failed)?;
        if !response.status().is_success() {
            return Err(refused(response).await);
        }
        let held: Held = response.json().await.map_err(failed)?;
        Ok(ServerState {
            mode: held.mode,
            revision: held.report.map_or(0, |r| r.revision),
        })
    }

    /// Sends `submission` for conversation `id`. The same `request_id` sent
    /// again answers the revision it made and changes nothing.
    ///
    /// # Errors
    ///
    /// [`SubmitError::FeatureOff`], [`SubmitError::FeedbackOff`],
    /// [`SubmitError::Stale`] (read again and send with the newer base), or a
    /// failure to send.
    pub async fn submit_diagnostic_report(
        &self,
        id: Uuid,
        submission: &Submission,
    ) -> Result<Receipt, SubmitError> {
        let response = self
            .http
            .put(self.url(&conversation_diagnostic_report_endpoint(id)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .json(submission)
            .send()
            .await
            .map_err(failed)?;
        if !response.status().is_success() {
            return Err(refused(response).await);
        }
        let stored: Stored = response.json().await.map_err(failed)?;
        Ok(Receipt {
            revision: stored.report.revision,
            submitted: stored.report.submitted,
            replayed: stored.replayed,
        })
    }
}

fn failed(e: impl Into<anyhow::Error>) -> SubmitError {
    SubmitError::Failed(e.into())
}

async fn refused(response: reqwest::Response) -> SubmitError {
    let status = response.status().as_u16();
    let body: Refusal = response.json().await.unwrap_or_default();
    match (status, body.code.as_deref()) {
        (404, Some("feature_off")) => SubmitError::FeatureOff,
        (409, Some("feedback_off")) => SubmitError::FeedbackOff,
        (409, Some("stale_report")) => match body.revision {
            Some(revision) => SubmitError::Stale { revision },
            None => failed(anyhow::anyhow!("the server named no newer revision")),
        },
        _ => failed(anyhow::anyhow!(
            "{} ({status})",
            body.error
                .unwrap_or_else(|| "the diagnostic report was refused".into())
        )),
    }
}

/// Sends one conversation's diagnostic reports to its server: the
/// [`Submitter`] a hosted session gets when its person lets reports go out.
pub struct ConversationReports {
    client: RemoteClient,
    conversation: Uuid,
}

impl ConversationReports {
    /// The reports of the conversation the server knows as `conversation`.
    #[must_use]
    pub fn new(client: RemoteClient, conversation: Uuid) -> Self {
        Self {
            client,
            conversation,
        }
    }
}

#[async_trait]
impl Submitter for ConversationReports {
    async fn state(&self, _journal_conversation: &str) -> Result<ServerState, SubmitError> {
        self.client.diagnostic_report_state(self.conversation).await
    }

    async fn submit(
        &self,
        _journal_conversation: &str,
        submission: &Submission,
    ) -> Result<Receipt, SubmitError> {
        self.client
            .submit_diagnostic_report(self.conversation, submission)
            .await
    }
}

#[cfg(test)]
mod tests {
    use sven_test_support::http::{Response, Server};

    use super::*;

    const ID: &str = "3f2b9c1e-0000-4000-8000-000000000001";

    fn client(server: &Server) -> RemoteClient {
        RemoteClient::new(&format!("{}/api/workspace", server.url()), "key").unwrap()
    }

    fn submission() -> Submission {
        serde_json::from_str(
            r#"{"request_id":"7d1c0f52-1111-4222-8333-444455556666","based_on":2,"journal_head":41,
                "findings":[{"key":"connector-closed","system":"tracker","version":"9.1.1",
                "observed":"closed","expected":"made","steps":["c#3: it failed"],
                "evidence":["c#3"],"missing":["log"],"uncertainty":"low"}]}"#,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn the_report_is_read_before_an_analysis() {
        let id: Uuid = ID.parse().unwrap();
        let held = [
            (
                r#"{"mode":"draft","report":{"id":"r1","revision":4,"submitted_revision":null,"status":"open","question":null,"findings":[]}}"#,
                ServerState {
                    mode: DiagnosticsMode::Draft,
                    revision: 4,
                },
            ),
            (
                r#"{"mode":"automatic","report":null}"#,
                ServerState {
                    mode: DiagnosticsMode::Automatic,
                    revision: 0,
                },
            ),
            (
                r#"{"mode":"off","report":null}"#,
                ServerState {
                    mode: DiagnosticsMode::Off,
                    revision: 0,
                },
            ),
        ];
        for (json, expected) in held {
            let server = Server::start(move |_| Response::json(200, json));
            assert_eq!(
                client(&server).diagnostic_report_state(id).await.unwrap(),
                expected
            );
            let request = &server.requests()[0];
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.path,
                format!("/api/workspace/conversations/{ID}/diagnostic-report")
            );
            assert_eq!(request.header("authorization"), Some("Bearer key"));
        }
    }

    #[tokio::test]
    async fn findings_are_put_as_the_server_takes_them() {
        let id: Uuid = ID.parse().unwrap();
        let server = Server::start(|_| {
            Response::json(
                200,
                r#"{"report":{"id":"r1","revision":5,"submitted":true},"replayed":true}"#,
            )
        });
        let receipt = client(&server)
            .submit_diagnostic_report(id, &submission())
            .await
            .unwrap();
        assert_eq!(
            receipt,
            Receipt {
                revision: 5,
                submitted: true,
                replayed: true
            }
        );
        let request = &server.requests()[0];
        assert_eq!(request.method, "PUT");
        assert_eq!(
            request.path,
            format!("/api/workspace/conversations/{ID}/diagnostic-report")
        );
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "request_id": "7d1c0f52-1111-4222-8333-444455556666",
                "based_on": 2,
                "journal_head": 41,
                "findings": [{
                    "key": "connector-closed", "system": "tracker", "version": "9.1.1",
                    "observed": "closed", "expected": "made",
                    "steps": ["c#3: it failed"], "evidence": ["c#3"],
                    "missing": ["log"], "uncertainty": "low"
                }]
            })
        );
    }

    #[tokio::test]
    async fn each_refusal_of_the_server_is_told_apart() {
        let id: Uuid = ID.parse().unwrap();
        let cases: Vec<(Response, &str)> = vec![
            (
                Response::json(404, r#"{"error":"off","code":"feature_off"}"#),
                "feature_off",
            ),
            (
                Response::json(409, r#"{"error":"off","code":"feedback_off"}"#),
                "feedback_off",
            ),
            (
                Response::json(
                    409,
                    r#"{"error":"newer","code":"stale_report","revision":7}"#,
                ),
                "stale 7",
            ),
            (
                Response::json(400, r#"{"error":"bad finding","code":"invalid_request"}"#),
                "failed",
            ),
            (Response::new(503), "failed"),
        ];
        for (response, expected) in cases {
            let server = Server::start(move |_| response.clone());
            let seen = match client(&server)
                .submit_diagnostic_report(id, &submission())
                .await
            {
                Err(SubmitError::FeatureOff) => "feature_off".to_string(),
                Err(SubmitError::FeedbackOff) => "feedback_off".to_string(),
                Err(SubmitError::Stale { revision }) => format!("stale {revision}"),
                Err(SubmitError::Failed(_)) => "failed".to_string(),
                Ok(_) => "taken".to_string(),
            };
            assert_eq!(seen, expected);
        }
    }
}
