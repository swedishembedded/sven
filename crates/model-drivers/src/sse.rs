// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable agent-to-model
// integration for its clients. If your team needs expertise in streaming model
// protocols then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The events of a server-sent event stream, as every SSE-speaking driver
//! reads them, line by line ([`sven_http::sse::Lines`]).
//!
//! A driver reads line by line, not event by event: each provider puts one
//! `data:` line in an event, and reading the line as it completes is what
//! lets a driver tell a live but silent connection from a stalled one. What
//! a payload means, and what a payload that is not JSON means, is the
//! driver's.

use futures::{Stream, StreamExt};
use sven_http::sse::{data_field, Lines};
use sven_model::ResponseEvent;

/// The longest line a response stream may send. Far above any payload a
/// provider sends in one line (an inline image included); a body that never
/// ends a line is refused here instead of growing without bound.
pub(crate) const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

/// A line reader held to [`MAX_LINE_BYTES`].
pub(crate) fn lines() -> Lines {
    Lines::new(MAX_LINE_BYTES)
}

/// The events of a response body whose `data:` payloads `parse` reads, one
/// payload at a time.
///
/// A transport error is the last item. A line the server left unterminated
/// when it closed the body is not read: the format discards an event that
/// never ended.
pub(crate) fn data_events<B, E>(
    body: impl Stream<Item = Result<B, E>> + Unpin + sven_rt::MaybeSend + 'static,
    mut parse: impl FnMut(&str) -> Vec<anyhow::Result<ResponseEvent>> + sven_rt::MaybeSend + 'static,
) -> impl Stream<Item = anyhow::Result<ResponseEvent>> + sven_rt::MaybeSend
where
    B: AsRef<[u8]>,
    E: Into<anyhow::Error>,
{
    body.scan((lines(), false), move |(lines, failed), chunk| {
        if *failed {
            return futures::future::ready(None);
        }
        let events: Vec<_> = match chunk.map_err(Into::into).and_then(|bytes| {
            lines
                .push(bytes.as_ref())
                .map_err(|e| anyhow::anyhow!("the response stream: {e}"))
        }) {
            Ok(complete) => complete
                .iter()
                .filter_map(|line| data_field(line))
                .flat_map(&mut parse)
                .collect(),
            Err(e) => {
                *failed = true;
                vec![Err(e)]
            }
        };
        futures::future::ready(Some(futures::stream::iter(events)))
    })
    .flatten()
}
