// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable streaming between
// agents, models and servers for its clients. If your team needs expertise in
// streaming protocols then you can procure our services by sending an email
// to info@swedishembedded.com.
//! Server-sent event streams, from their bytes as they arrive: the one place
//! sven turns a response body into lines ([`Lines`], what a model driver
//! reads) or into whole events ([`Events`], what a command stream reads).

/// Raw response bytes in, complete lines out.
///
/// Bytes are held until their line ends, so neither a multi-byte character
/// nor a `\r\n` split across chunks is ever cut: `\n` (0x0A) is never part of
/// a multi-byte UTF-8 sequence, so every slice ending at one is whole.
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
}

impl Lines {
    /// Feeds `bytes`; returns every line they completed, without its line
    /// end.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=end).collect();
            lines.push(
                String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
            );
        }
        lines
    }

    /// The body ended: the last line, when the server did not end it.
    pub fn finish(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        self.buf.push(b'\n');
        self.push(&[]).pop()
    }
}

/// The payload of a `data:` line, trimmed; `None` for any other line
/// (comments, `event:`, `id:`, blank lines). The space after the colon is
/// optional, as the format says.
#[must_use]
pub fn data_field(line: &str) -> Option<&str> {
    line.strip_prefix("data:").map(str::trim)
}

/// Why an event stream cannot be read further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// The bytes are not UTF-8.
    NotUtf8,
    /// One undelivered event outgrew the bound.
    EventTooLarge { max_bytes: usize },
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotUtf8 => write!(f, "the event stream is not UTF-8"),
            Self::EventTooLarge { max_bytes } => {
                write!(
                    f,
                    "the event stream sent an event larger than {max_bytes} bytes"
                )
            }
        }
    }
}

impl std::error::Error for StreamError {}

/// Bytes in, the `data:` payloads of complete events out. Comment lines
/// (keep-alives) and other fields are skipped; one event's several `data:`
/// lines are joined with newlines, as the format says.
pub struct Events {
    buffer: String,
    /// The start of a character the last chunk ended inside (at most 3
    /// bytes): TCP splits where it likes.
    partial: Vec<u8>,
    max_event_bytes: usize,
}

impl Events {
    /// A decoder that refuses an undelivered event larger than
    /// `max_event_bytes`: a server that never ends an event would otherwise
    /// grow it without bound.
    #[must_use]
    pub fn new(max_event_bytes: usize) -> Self {
        Self {
            buffer: String::new(),
            partial: Vec::new(),
            max_event_bytes,
        }
    }

    /// Feeds `chunk`; returns the payloads of every event it completed.
    ///
    /// # Errors
    ///
    /// The stream is not UTF-8, or one event outgrew the bound.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, StreamError> {
        let mut bytes = std::mem::take(&mut self.partial);
        bytes.extend_from_slice(chunk);
        let complete = match std::str::from_utf8(&bytes) {
            Ok(_) => bytes.len(),
            // Only a character cut off at the very end is waited for.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err(StreamError::NotUtf8),
        };
        self.partial = bytes.split_off(complete);
        let text = String::from_utf8(bytes).expect("checked above");
        self.buffer.push_str(&text);
        // A `\r\n` may also have been split, so the whole undelivered part is
        // normalised, not only this chunk; a lone trailing `\r` waits.
        if self.buffer.contains('\r') {
            self.buffer = self.buffer.replace("\r\n", "\n");
        }
        let mut events = Vec::new();
        while let Some(end) = self.buffer.find("\n\n") {
            let frame: String = self.buffer.drain(..end + 2).collect();
            let data: Vec<&str> = frame
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|value| value.strip_prefix(' ').unwrap_or(value))
                .collect();
            if !data.is_empty() {
                events.push(data.join("\n"));
            }
        }
        if self.buffer.len() > self.max_event_bytes {
            return Err(StreamError::EventTooLarge {
                max_bytes: self.max_event_bytes,
            });
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_whole_however_its_bytes_are_split() {
        let raw = "data: café 中 🎉\r\n: ping\n".as_bytes();
        for split in 1..raw.len() {
            let mut lines = Lines::default();
            let mut got = lines.push(&raw[..split]);
            got.extend(lines.push(&raw[split..]));
            assert_eq!(got, ["data: café 中 🎉", ": ping"], "split at {split}");
            assert_eq!(lines.finish(), None);
        }
    }

    #[test]
    fn an_unterminated_last_line_is_kept_for_finish() {
        let mut lines = Lines::default();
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

    #[test]
    fn events_split_across_chunks_come_out_whole_and_keepalives_do_not() {
        let mut events = Events::new(1024);
        assert!(events.push(b": keep-alive\n\n").unwrap().is_empty());
        assert!(events.push(b"id: 1\ndata: {\"seq\"").unwrap().is_empty());
        assert_eq!(
            events.push(b":1}\r\n\r\ndata: a\ndata: b\n\n").unwrap(),
            vec!["{\"seq\":1}".to_string(), "a\nb".to_string()]
        );
    }

    /// TCP splits where it likes: inside a character, or between the `\r`
    /// and `\n` of a line end. Neither ends the stream or a frame.
    #[test]
    fn a_character_or_line_end_split_across_chunks_is_joined() {
        let mut events = Events::new(1024);
        let bytes = "data: åäö\r\n\r\n".as_bytes();
        let split = bytes.iter().position(|b| *b >= 0x80).unwrap() + 1;
        assert!(events.push(&bytes[..split]).unwrap().is_empty());
        let rest = &bytes[split..];
        let cr = rest.len() - 3;
        assert!(events.push(&rest[..cr]).unwrap().is_empty());
        assert_eq!(events.push(&rest[cr..]).unwrap(), vec!["åäö".to_string()]);
    }

    #[test]
    fn bytes_that_are_not_utf8_end_the_stream() {
        let mut events = Events::new(1024);
        assert_eq!(
            events.push(b"data: \xff\xfe\n\n"),
            Err(StreamError::NotUtf8)
        );
    }

    #[test]
    fn an_event_past_the_bound_ends_the_stream() {
        let mut events = Events::new(16);
        assert!(events.push(b"data: 0123456789").unwrap().is_empty());
        assert_eq!(
            events.push(b"abcdef"),
            Err(StreamError::EventTooLarge { max_bytes: 16 })
        );
    }
}
