// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that keep working when
// a model server does not, for its clients. If your team needs expertise in
// robust LLM client protocols then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a server says went wrong in a stream it had already begun.
//!
//! Some OpenAI-compatible servers admit a streaming request with `HTTP 200`
//! and SSE headers, then find that it cannot be served (context too large,
//! model overloaded, ...) and send `{"error": {...}}` in place of a `choices`
//! delta, followed by `[DONE]`. Without a look at it such a frame would read
//! as an empty delta, and the caller would see a "successful" empty reply.

use anyhow::anyhow;
use serde_json::Value;

/// Error types that refuse the request itself: sent again as it is, it is
/// refused again. Any other error frame may be the server's own trouble.
const REFUSALS: [&str; 5] = [
    "invalid_request_error",
    "authentication_error",
    "permission_error",
    "not_found_error",
    "insufficient_quota",
];

/// The failure `frame` reports, or `None` when it is no error frame:
/// `request refused (...)` for a refusal, else `server error ...`.
pub(super) fn failure(frame: &Value) -> Option<anyhow::Error> {
    let error = frame.get("error").filter(|e| !e.is_null())?;
    let said = |key: &str| {
        let text = error.get(key).and_then(Value::as_str)?;
        Some(crate::server_text::printable(text))
    };
    let message = said("message").unwrap_or_else(|| "(no message)".into());
    let code = said("code");
    if let Some(kind) = said("type").filter(|kind| REFUSALS.contains(&kind.as_str())) {
        // The code says it closer, `context_length_exceeded` among them.
        let code = code.unwrap_or(kind);
        return Some(anyhow!("request refused ({code}): {message}"));
    }
    Some(match code {
        Some(code) => anyhow!("server error ({code}): {message}"),
        None => anyhow!("server error: {message}"),
    })
}
