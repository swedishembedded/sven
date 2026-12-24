// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one request through
// every agent and model server it touches for its clients. If your team needs
// expertise in distributed tracing of AI agent systems then you can procure
// our services by sending an email to info@swedishembedded.com.
//! What an ACP prompt does with the trace context in its `_meta`: the turn
//! joins the caller's trace, the model request it makes carries a child of it
//! on the wire, and a prompt without a usable context is served as before.

use std::sync::Arc;

use agent_client_protocol::{Agent as _, Meta, NewSessionRequest, PromptRequest, StopReason};
use sven_bootstrap::Config;
use sven_test_support::http::{Response, Server};
use sven_turn::trace::{Outcome, Stage, StageRecord};
use sven_vocab::trace::{TRACEPARENT_KEY, TRACESTATE_KEY};
use sven_vocab::TraceContext;
use tokio::sync::mpsc;

use crate::agent::SvenAcpAgent;
use crate::conn::ConnMessage;

const CALLER: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
const REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";

fn meta(pairs: &[(&str, &str)]) -> Meta {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), serde_json::Value::from(*v)))
        .collect()
}

/// An agent whose model is an OpenAI-compatible server at `base_url`, and the
/// task that acknowledges the notifications its turns send.
fn agent_on(base_url: &str) -> SvenAcpAgent {
    let mut config = Config::default();
    config.model.provider = "openai".into();
    config.model.name = "some-model".into();
    config.model.api_key = Some("sk-test".into());
    config.model.base_url = Some(base_url.into());
    let (conn_tx, mut conn_rx) = mpsc::unbounded_channel();
    tokio::task::spawn_local(async move {
        while let Some(message) = conn_rx.recv().await {
            if let ConnMessage::SessionUpdate(_, ack) = message {
                let _ = ack.send(());
            }
        }
    });
    SvenAcpAgent::new(Arc::new(config), conn_tx)
}

struct Turn {
    stop: StopReason,
    records: Vec<StageRecord>,
    sent: sven_test_support::http::Request,
}

/// One prompt carrying `prompt_meta`, against a model server that answers it.
async fn prompt_with(prompt_meta: Option<Meta>) -> Turn {
    let server = Server::reply(Response::sse(REPLY));
    let agent = agent_on(&format!("{}/v1", server.url()));
    let dir = tempfile::tempdir().unwrap();
    let id = agent
        .new_session(NewSessionRequest::new(dir.path()))
        .await
        .expect("a session")
        .session_id;
    let mut request = PromptRequest::new(id.clone(), vec!["hello".into()]);
    request.meta = prompt_meta;
    let stop = agent
        .prompt(request)
        .await
        .expect("the turn runs")
        .stop_reason;
    Turn {
        stop,
        records: agent.stage_records(&id.to_string()),
        sent: server
            .requests()
            .into_iter()
            .find(|r| r.path.ends_with("/chat/completions"))
            .expect("the model was asked"),
    }
}

fn stage(turn: &Turn, which: Stage) -> &StageRecord {
    turn.records
        .iter()
        .find(|r| r.stage == which)
        .unwrap_or_else(|| panic!("no {which:?} record in {:?}", turn.records))
}

#[tokio::test]
async fn a_prompt_under_a_caller_context_joins_its_trace_down_to_the_model_request() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let turn = prompt_with(Some(meta(&[
                (TRACEPARENT_KEY, CALLER),
                (TRACESTATE_KEY, "vendor=1"),
            ])))
            .await;
            let caller = TraceContext::parse(CALLER, None).unwrap();
            let (whole, request) = (stage(&turn, Stage::Turn), stage(&turn, Stage::ModelRequest));
            assert_eq!(whole.trace_id, caller.trace_id());
            assert_eq!(
                whole.parent_span_id.as_deref(),
                Some(caller.span_id().as_str())
            );
            assert_eq!(whole.outcome, Outcome::Ok);
            assert_eq!(request.trace_id, caller.trace_id());
            assert_eq!(
                request.parent_span_id.as_deref(),
                Some(whole.span_id.as_str())
            );

            // The model server sees the request's own span, and the state.
            let sent = TraceContext::parse(
                turn.sent.header("traceparent").expect("sent on the wire"),
                None,
            )
            .unwrap();
            assert_eq!(sent.trace_id(), caller.trace_id());
            assert_eq!(sent.span_id(), request.span_id);
            assert_eq!(turn.sent.header("tracestate"), Some("vendor=1"));
        })
        .await;
}

#[tokio::test]
async fn a_prompt_without_a_usable_context_is_served_as_before_under_a_new_trace() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let unusable = [
                None,
                Some(meta(&[("other", "x")])),
                Some(meta(&[(TRACEPARENT_KEY, "not-a-traceparent")])),
                Some(meta(&[(
                    TRACEPARENT_KEY,
                    "00-00000000000000000000000000000000-b7ad6b7169203331-01",
                )])),
            ];
            for prompt_meta in unusable {
                let turn = prompt_with(prompt_meta.clone()).await;
                assert_eq!(turn.stop, StopReason::EndTurn, "{prompt_meta:?}");
                let whole = stage(&turn, Stage::Turn);
                assert_eq!(whole.parent_span_id, None, "{prompt_meta:?}");
                let sent = turn
                    .sent
                    .header("traceparent")
                    .expect("a new trace is sent");
                assert!(sent.contains(&whole.trace_id), "{sent}");
            }
        })
        .await;
}

#[tokio::test]
async fn an_oversized_tracestate_is_dropped_and_the_trace_is_kept() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let long = "k=".to_string() + &"v".repeat(600);
            let turn = prompt_with(Some(meta(&[
                (TRACEPARENT_KEY, CALLER),
                (TRACESTATE_KEY, &long),
            ])))
            .await;
            assert_eq!(turn.stop, StopReason::EndTurn);
            assert_eq!(
                stage(&turn, Stage::Turn).trace_id,
                "0af7651916cd43dd8448eb211c80319c"
            );
            assert_eq!(turn.sent.header("tracestate"), None);
        })
        .await;
}

/// A client that only listens: the turn's notifications are not the point.
struct Silent;

#[async_trait::async_trait(?Send)]
impl agent_client_protocol::Client for Silent {
    async fn request_permission(
        &self,
        _: agent_client_protocol::RequestPermissionRequest,
    ) -> agent_client_protocol::Result<agent_client_protocol::RequestPermissionResponse> {
        Err(agent_client_protocol::Error::method_not_found())
    }

    async fn session_notification(
        &self,
        _: agent_client_protocol::SessionNotification,
    ) -> agent_client_protocol::Result<()> {
        Ok(())
    }
}

/// The hop a `task` parent makes: a child context in the `_meta` of a prompt,
/// over a real ACP connection to the sub-agent's server, and the server's turn
/// is a child of exactly that span.
#[tokio::test]
async fn a_parents_child_context_crosses_a_real_acp_connection_into_the_childs_turn() {
    use agent_client_protocol::{AgentSideConnection, ClientSideConnection};
    use tokio_util::compat::{TokioAsyncReadCompatExt as _, TokioAsyncWriteCompatExt as _};

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let server = Server::reply(Response::sse(REPLY));
            let agent = std::rc::Rc::new(agent_on(&format!("{}/v1", server.url())));
            let (client_end, agent_end) = tokio::io::duplex(1 << 20);
            let (agent_read, agent_write) = tokio::io::split(agent_end);
            let (client_read, client_write) = tokio::io::split(client_end);
            let (_agent_side, agent_io) = AgentSideConnection::new(
                std::rc::Rc::clone(&agent),
                agent_write.compat_write(),
                agent_read.compat(),
                |fut| {
                    tokio::task::spawn_local(fut);
                },
            );
            let (client, client_io) = ClientSideConnection::new(
                Silent,
                client_write.compat_write(),
                client_read.compat(),
                |fut| {
                    tokio::task::spawn_local(fut);
                },
            );
            tokio::task::spawn_local(agent_io);
            tokio::task::spawn_local(client_io);

            let dir = tempfile::tempdir().unwrap();
            let session = client
                .new_session(NewSessionRequest::new(dir.path()))
                .await
                .expect("a session")
                .session_id;
            // What the parent's `task` tool sends: a child of its own span.
            let parents_span = TraceContext::parse(CALLER, Some("vendor=1"))
                .unwrap()
                .child();
            let mut meta = Meta::new();
            parents_span.write_meta(&mut meta);
            let mut prompt = PromptRequest::new(session.clone(), vec!["go".into()]);
            prompt.meta = Some(meta);
            let response = client.prompt(prompt).await.expect("the child's turn ends");
            assert_eq!(response.stop_reason, StopReason::EndTurn);

            let records = agent.stage_records(&session.to_string());
            let turn = records.iter().find(|r| r.stage == Stage::Turn).unwrap();
            assert_eq!(turn.trace_id, parents_span.trace_id());
            assert_eq!(
                turn.parent_span_id.as_deref(),
                Some(parents_span.span_id().as_str())
            );
            let sent = server
                .requests()
                .into_iter()
                .find(|r| r.path.ends_with("/chat/completions"))
                .unwrap();
            assert!(sent.header("traceparent").unwrap().contains(&turn.trace_id));
            assert_eq!(sent.header("tracestate"), Some("vendor=1"));
        })
        .await;
}
