// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one request through
// every agent, model server and tool it touches for its clients. If your team
// needs expertise in distributed tracing of AI agent systems then you can
// procure our services by sending an email to info@swedishembedded.com.
//! W3C Trace Context, as a value an operation owns.
//!
//! A [`TraceContext`] names one operation (a trace id shared by every hop of
//! a request, and the span id of this hop). It is created or parsed where the
//! operation starts, handed explicitly to what the operation calls, and
//! turned into a [`child`](TraceContext::child) for each outgoing call. There
//! is no ambient or global context, no exporter and no OpenTelemetry
//! dependency: the context only identifies; each hop records its own timing.
//!
//! The wire forms are the `traceparent` and `tracestate` HTTP headers and, in
//! the Agent Client Protocol, the same two keys in a message's `_meta`
//! object ([`TraceContext::from_meta`], [`TraceContext::write_meta`]). A
//! missing or malformed context is never an error to the operation: the
//! caller starts a [`root`](TraceContext::root) instead. A trace id is for
//! correlating records only; it is no credential and never grants anything.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The `traceparent` header, and its key in an ACP message's `_meta`.
pub const TRACEPARENT_KEY: &str = "traceparent";
/// The `tracestate` header, and its key in an ACP message's `_meta`.
pub const TRACESTATE_KEY: &str = "tracestate";
/// Longest `tracestate` carried, in bytes; a longer one is dropped whole.
pub const MAX_TRACESTATE_BYTES: usize = 512;

/// `00-<32 hex>-<16 hex>-<2 hex>`: the length of a version 00 `traceparent`.
const TRACEPARENT_LEN: usize = 55;

/// Why a `traceparent` was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceError {
    /// Not `version-trace_id-parent_id-flags` in lowercase hex.
    Malformed,
    /// The reserved version `ff`.
    ReservedVersion,
    /// An all-zero trace id or parent id.
    ZeroId,
}

impl std::fmt::Display for TraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed traceparent",
            Self::ReservedVersion => "traceparent version ff is reserved",
            Self::ZeroId => "traceparent carries an all-zero id",
        })
    }
}

impl std::error::Error for TraceError {}

/// One hop of a trace: the trace id, this hop's span id, the trace flags and
/// the opaque `tracestate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceContext {
    trace_id: [u8; 16],
    span_id: [u8; 8],
    flags: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
}

impl TraceContext {
    /// A new trace: random ids, sampled flag set, no `tracestate`.
    #[must_use]
    pub fn root() -> Self {
        Self {
            trace_id: random_nonzero::<16>(),
            span_id: random_nonzero::<8>(),
            flags: 0x01,
            state: None,
        }
    }

    /// The context of a call this hop makes: the same trace, flags and
    /// `tracestate`, a fresh span id.
    #[must_use]
    pub fn child(&self) -> Self {
        Self {
            span_id: random_nonzero::<8>(),
            ..self.clone()
        }
    }

    /// Reads a `traceparent` value and the `tracestate` that came with it.
    ///
    /// A version above `00` is read as version `00` by its first four fields
    /// (the W3C forward-compatibility rule); flags are kept as received. A
    /// `tracestate` that is longer than [`MAX_TRACESTATE_BYTES`], empty, or
    /// holds anything but printable ASCII is dropped, never an error.
    ///
    /// # Errors
    ///
    /// [`TraceError`] when `traceparent` is not a valid one.
    pub fn parse(traceparent: &str, tracestate: Option<&str>) -> Result<Self, TraceError> {
        let bytes = traceparent.as_bytes();
        if bytes.len() < TRACEPARENT_LEN
            || bytes[2] != b'-'
            || bytes[35] != b'-'
            || bytes[52] != b'-'
        {
            return Err(TraceError::Malformed);
        }
        let version = hex_byte(&bytes[0..2])?;
        match version {
            0xff => return Err(TraceError::ReservedVersion),
            0x00 if bytes.len() != TRACEPARENT_LEN => return Err(TraceError::Malformed),
            _ if bytes.len() > TRACEPARENT_LEN && bytes[TRACEPARENT_LEN] != b'-' => {
                return Err(TraceError::Malformed)
            }
            _ => {}
        }
        let trace_id = hex_array::<16>(&bytes[3..35])?;
        let span_id = hex_array::<8>(&bytes[36..52])?;
        let flags = hex_byte(&bytes[53..55])?;
        if trace_id == [0; 16] || span_id == [0; 8] {
            return Err(TraceError::ZeroId);
        }
        Ok(Self {
            trace_id,
            span_id,
            flags,
            state: tracestate.and_then(bounded_state),
        })
    }

    /// The context an ACP message's `_meta` carries, if it carries a valid
    /// one: a `traceparent` string, and a `tracestate` string beside it.
    #[must_use]
    pub fn from_meta(meta: &Map<String, Value>) -> Option<Self> {
        let traceparent = meta.get(TRACEPARENT_KEY)?.as_str()?;
        let tracestate = meta.get(TRACESTATE_KEY).and_then(Value::as_str);
        Self::parse(traceparent, tracestate).ok()
    }

    /// Puts this context into an ACP message's `_meta`.
    pub fn write_meta(&self, meta: &mut Map<String, Value>) {
        meta.insert(TRACEPARENT_KEY.to_string(), self.traceparent().into());
        if let Some(state) = &self.state {
            meta.insert(TRACESTATE_KEY.to_string(), state.clone().into());
        }
    }

    /// The `traceparent` header value.
    #[must_use]
    pub fn traceparent(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            hex(&self.trace_id),
            hex(&self.span_id),
            self.flags
        )
    }

    /// The `tracestate` header value, when there is one.
    #[must_use]
    pub fn tracestate(&self) -> Option<&str> {
        self.state.as_deref()
    }

    /// The trace id as 32 lowercase hex digits.
    #[must_use]
    pub fn trace_id(&self) -> String {
        hex(&self.trace_id)
    }

    /// This hop's span id as 16 lowercase hex digits.
    #[must_use]
    pub fn span_id(&self) -> String {
        hex(&self.span_id)
    }

    /// The trace flags as received (bit 0 is "sampled").
    #[must_use]
    pub fn flags(&self) -> u8 {
        self.flags
    }
}

fn bounded_state(state: &str) -> Option<String> {
    let printable = state.bytes().all(|b| (0x20..=0x7e).contains(&b));
    (!state.is_empty() && state.len() <= MAX_TRACESTATE_BYTES && printable)
        .then(|| state.to_string())
}

fn random_nonzero<const N: usize>() -> [u8; N] {
    loop {
        let id = uuid::Uuid::new_v4();
        let mut out = [0u8; N];
        out.copy_from_slice(&id.as_bytes()[..N]);
        if out != [0; N] {
            return out;
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn nibble(c: u8) -> Result<u8, TraceError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(TraceError::Malformed),
    }
}

fn hex_byte(pair: &[u8]) -> Result<u8, TraceError> {
    Ok(nibble(pair[0])? << 4 | nibble(pair[1])?)
}

fn hex_array<const N: usize>(digits: &[u8]) -> Result<[u8; N], TraceError> {
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = hex_byte(&digits[2 * i..2 * i + 2])?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[test]
    fn a_valid_traceparent_round_trips() {
        let ctx = TraceContext::parse(VALID, Some("vendor=1")).unwrap();
        assert_eq!(ctx.trace_id(), "0af7651916cd43dd8448eb211c80319c");
        assert_eq!(ctx.span_id(), "b7ad6b7169203331");
        assert_eq!(ctx.traceparent(), VALID);
        assert_eq!(ctx.tracestate(), Some("vendor=1"));
    }

    #[test]
    fn malformed_traceparents_are_refused() {
        for bad in [
            "",
            "garbage",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331",
            "00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-extra",
            "00-0af7651916cd43dd8448eb211c80319-b7ad6b71692033311-01",
            "00-0af7651916cd43dd8448eb211c80319g-b7ad6b7169203331-01",
            "0g-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            "00_0af7651916cd43dd8448eb211c80319c_b7ad6b7169203331_01",
        ] {
            assert_eq!(
                TraceContext::parse(bad, None),
                Err(TraceError::Malformed),
                "{bad}"
            );
        }
        assert_eq!(
            TraceContext::parse(
                "ff-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
                None
            ),
            Err(TraceError::ReservedVersion)
        );
    }

    #[test]
    fn an_all_zero_id_is_refused() {
        for bad in [
            "00-00000000000000000000000000000000-b7ad6b7169203331-01",
            "00-0af7651916cd43dd8448eb211c80319c-0000000000000000-01",
        ] {
            assert_eq!(
                TraceContext::parse(bad, None),
                Err(TraceError::ZeroId),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_later_version_is_read_by_its_first_four_fields_and_flags_are_kept() {
        let future = "01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-09-more-fields";
        let ctx = TraceContext::parse(future, None).unwrap();
        assert_eq!(ctx.flags(), 0x09);
        assert_eq!(
            ctx.traceparent(),
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-09"
        );
        let glued = "01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-09x";
        assert_eq!(TraceContext::parse(glued, None), Err(TraceError::Malformed));
    }

    #[test]
    fn a_tracestate_that_is_too_long_or_unprintable_is_dropped_not_an_error() {
        let at_limit = "a".repeat(MAX_TRACESTATE_BYTES);
        let ctx = TraceContext::parse(VALID, Some(&at_limit)).unwrap();
        assert_eq!(ctx.tracestate(), Some(at_limit.as_str()));
        for bad in [
            "a".repeat(MAX_TRACESTATE_BYTES + 1),
            String::new(),
            "k=v\r\nx-injected: 1".to_string(),
            "k=välue".to_string(),
        ] {
            let ctx = TraceContext::parse(VALID, Some(&bad)).unwrap();
            assert_eq!(ctx.tracestate(), None, "{bad:?}");
        }
    }

    #[test]
    fn a_child_keeps_the_trace_and_changes_the_span() {
        let parent = TraceContext::parse(VALID, Some("vendor=1")).unwrap();
        let child = parent.child();
        assert_eq!(child.trace_id(), parent.trace_id());
        assert_ne!(child.span_id(), parent.span_id());
        assert_eq!(child.flags(), parent.flags());
        assert_eq!(child.tracestate(), Some("vendor=1"));
    }

    #[test]
    fn roots_are_valid_distinct_and_parse_back() {
        let (a, b) = (TraceContext::root(), TraceContext::root());
        assert_ne!(a.trace_id(), b.trace_id());
        assert_eq!(
            TraceContext::parse(&a.traceparent(), None)
                .unwrap()
                .trace_id(),
            a.trace_id()
        );
    }

    #[test]
    fn meta_carries_the_context_and_ignores_what_is_not_one() {
        let ctx = TraceContext::parse(VALID, Some("vendor=1")).unwrap();
        let mut meta = Map::new();
        meta.insert("other".into(), Value::from(1));
        ctx.write_meta(&mut meta);
        assert_eq!(meta["other"], 1);
        assert_eq!(TraceContext::from_meta(&meta), Some(ctx));

        let mut bad = Map::new();
        bad.insert(TRACEPARENT_KEY.into(), Value::from("nonsense"));
        assert_eq!(TraceContext::from_meta(&bad), None);
        bad.insert(TRACEPARENT_KEY.into(), Value::from(7));
        assert_eq!(TraceContext::from_meta(&bad), None);
        assert_eq!(TraceContext::from_meta(&Map::new()), None);
    }
}
