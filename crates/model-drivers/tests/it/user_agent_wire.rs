// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: every request the drivers send names the agent and its version in
//! its User-Agent (`sven/<version>`), so a model service can tell which agent
//! asked for what it made.
//!
//! Swedish Embedded AB implements solutions for AI agent infrastructure for
//! its clients. If your team needs expertise in agent-to-service protocols
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use sven_model_drivers::invoke::InvocationClient;
use sven_test_support::http::{Response, Server};

#[tokio::test]
async fn a_request_names_sven_and_its_version() {
    let server = Server::reply(Response::json(200, r#"{"data":[]}"#));
    let base = format!("{}/v1", server.url());
    // Only the request matters here, not what is made of the answer.
    let _ = InvocationClient::new(&base, "a-key", None).models().await;
    let request = server.requests().remove(0);
    let expected = format!("sven/{}", env!("CARGO_PKG_VERSION"));
    assert_eq!(
        request.header("user-agent"),
        Some(expected.as_str()),
        "{}",
        request.head
    );
}
