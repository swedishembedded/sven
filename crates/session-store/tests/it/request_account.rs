// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes that account for every model
// request they make, for its clients. If your team needs expertise in
// measuring what agent runs cost in time and money then you can procure our
// services by sending an email to info@swedishembedded.com.

//! Spec: each model request's own account (how long it took) is kept on the
//! step that covers it: on the step itself when it covers one request, and on
//! each entry of `extra.sven.requests` when it covers several, so a request's
//! figures are never hidden behind another's.

use atif::StepMetrics;
use serde_json::{json, Value};
use sven_session_store::step_request::record_response;
use sven_vocab::{ReportedUsage, RequestBreakdown, RequestFold, RequestRecord, SessionEvent};

/// A request whose first content came after `first` ms and whose response
/// ended after `wall` ms, folded from the events a turn emits.
fn timed(first: u64, wall: u64) -> RequestRecord {
    let mut fold = RequestFold::default();
    let usage = |breakdown: Option<Box<RequestBreakdown>>| SessionEvent::TokenUsage {
        input: if breakdown.is_none() { 10 } else { 0 },
        output: if breakdown.is_none() { 2 } else { 0 },
        cache_read: 0,
        cache_write: 0,
        cache_read_total: 0,
        cache_write_total: 0,
        max_tokens: 0,
        max_output_tokens: 0,
        cost_usd: None,
        breakdown,
    };
    assert_eq!(fold.observe(&usage(None)), None);
    let closing = RequestBreakdown {
        first_token_ms: Some(first),
        wall_ms: Some(wall),
        ..RequestBreakdown::default()
    };
    fold.observe(&usage(Some(Box::new(closing))))
        .expect("the closing record completes the request")
}

fn step_of(requests: &[RequestRecord]) -> StepMetrics {
    let (mut metrics, mut model) = (None, None);
    for request in requests {
        record_response(&mut metrics, &mut model, request);
    }
    metrics.expect("a recorded step")
}

fn sven(step: &StepMetrics) -> &Value {
    &step.extra.as_ref().expect("extra")["sven"]
}

#[test]
fn a_request_s_time_to_first_token_and_latency_are_on_its_step() {
    let request = timed(120, 900);
    assert_eq!(
        request.reported,
        ReportedUsage {
            input: 10,
            output: 2,
            ..ReportedUsage::default()
        }
    );
    let step = step_of(&[request]);
    assert_eq!(sven(&step)["time_to_first_token_ms"], json!(120));
    assert_eq!(sven(&step)["latency_ms"], json!(900));
}

#[test]
fn each_request_of_a_step_keeps_its_own_timing() {
    let step = step_of(&[timed(120, 900), timed(40, 300)]);
    let requests = sven(&step)["requests"].as_array().expect("requests");
    let timing: Vec<(Value, Value)> = requests
        .iter()
        .map(|r| (r["time_to_first_token_ms"].clone(), r["latency_ms"].clone()))
        .collect();
    assert_eq!(
        timing,
        [(json!(120), json!(900)), (json!(40), json!(300))],
        "{requests:?}"
    );
}
