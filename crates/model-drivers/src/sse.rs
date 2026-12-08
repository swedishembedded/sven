// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable agent-to-model
// integration for its clients. If your team needs expertise in streaming model
// protocols then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The lines of a server-sent event stream, as every SSE-speaking driver
//! reads them: the one place a response body's bytes become lines.
//!
//! A driver reads line by line, not event by event: each provider puts one
//! `data:` line in an event, and reading the line as it completes is what
//! lets a driver tell a live but silent connection from a stalled one. What
//! a payload means, and what a payload that is not JSON means, is the
//! driver's.

use futures::{Stream, StreamExt};
use sven_model::ResponseEvent;

/// Raw response bytes in, complete lines out.
///
/// Bytes are held until their line ends, so neither a multi-byte character
/// nor a `\r\n` split across chunks is ever cut: `\n` (0x0A) is never part of
/// a multi-byte UTF-8 sequence, so every slice ending at one is whole.
#[derive(Default)]
pub(crate) struct SseLines {
    buf: Vec<u8>,
}

impl SseLines {
    /// Feeds `bytes`; returns every line they completed, without its line
    /// end.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        complete_lines(&mut self.buf)
    }

    /// The body ended: the last line, when the server did not end it.
    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        self.buf.push(b'\n');
        self.push(&[]).pop()
    }
}

/// Takes every complete line out of `buf`, without its line end; a trailing
/// partial line stays in `buf`.
pub(crate) fn complete_lines(buf: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(end) = buf.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = buf.drain(..=end).collect();
        lines.push(
            String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_string(),
        );
    }
    lines
}

/// The payload of a `data:` line, trimmed; `None` for any other line
/// (comments, `event:`, `id:`, blank lines). The space after the colon is
/// optional, as the format says.
pub(crate) fn data_field(line: &str) -> Option<&str> {
    line.strip_prefix("data:").map(str::trim)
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
    body.scan(
        (SseLines::default(), false),
        move |(lines, failed), chunk| {
            if *failed {
                return futures::future::ready(None);
            }
            let events: Vec<_> = match chunk {
                Ok(bytes) => lines
                    .push(bytes.as_ref())
                    .iter()
                    .filter_map(|line| data_field(line))
                    .flat_map(&mut parse)
                    .collect(),
                Err(e) => {
                    *failed = true;
                    vec![Err(e.into())]
                }
            };
            futures::future::ready(Some(futures::stream::iter(events)))
        },
    )
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_whole_however_its_bytes_are_split() {
        let raw = "data: café 中 🎉\r\n: ping\n".as_bytes();
        for split in 1..raw.len() {
            let mut lines = SseLines::default();
            let mut got = lines.push(&raw[..split]);
            got.extend(lines.push(&raw[split..]));
            assert_eq!(got, ["data: café 中 🎉", ": ping"], "split at {split}");
            assert_eq!(lines.finish(), None);
        }
    }

    #[test]
    fn an_unterminated_last_line_is_kept_for_finish() {
        let mut lines = SseLines::default();
        assert!(lines.push(b"data: [DONE]").is_empty());
        assert_eq!(lines.finish().as_deref(), Some("data: [DONE]"));
    }

    #[test]
    fn only_data_lines_carry_a_payload() {
        assert_eq!(data_field("data: {}"), Some("{}"));
        assert_eq!(data_field("data:{}"), Some("{}"));
        assert_eq!(data_field("event: message_start"), None);
        assert_eq!(data_field(": keep-alive"), None);
        assert_eq!(data_field(""), None);
    }
}
