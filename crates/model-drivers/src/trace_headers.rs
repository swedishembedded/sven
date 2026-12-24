// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one request through
// every agent and model server it touches for its clients. If your team needs
// expertise in distributed tracing of AI agent systems then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The one place a driver puts a request's trace context on the wire.

use sven_vocab::trace::{TRACEPARENT_KEY, TRACESTATE_KEY};
use sven_vocab::TraceContext;

/// `request` with the W3C `traceparent` (and `tracestate`, when there is one)
/// of `trace`; `request` as it is when the call is made under no trace.
pub(crate) fn traced(
    request: reqwest::RequestBuilder,
    trace: Option<&TraceContext>,
) -> reqwest::RequestBuilder {
    let Some(trace) = trace else {
        return request;
    };
    let request = request.header(TRACEPARENT_KEY, trace.traceparent());
    match trace.tracestate() {
        Some(state) => request.header(TRACESTATE_KEY, state),
        None => request,
    }
}
