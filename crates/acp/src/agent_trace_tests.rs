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

use crate::agent::{ConnMessage, SvenAcpAgent};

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
