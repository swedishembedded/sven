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

/// Splits bytes into lines as they arrive. A line ends at `\n`, `\r\n` or
/// a lone `\r`, as the format says; none of them is ever part of a
/// multi-byte UTF-8 character, so every line is whole.
///
/// Each byte is looked at once: only the new bytes of a read are searched,
/// a line complete within one read is handed out from it without a copy,
/// and only the unfinished end of a read is kept, bounded by `max_line`.
struct Splitter {
    /// The start of a line whose end has not arrived.
    partial: Vec<u8>,
    /// The last read ended with a `\r` that ended a line: a `\n` opening
    /// the next read belongs to it.
    after_cr: bool,
    max_line: usize,
}

impl Splitter {
    fn new(max_line: usize) -> Self {
        Self {
            partial: Vec::new(),
            after_cr: false,
            max_line,
        }
    }

    /// Feeds `bytes`, handing every line they complete to `line`, without
    /// its line end.
    fn push<E>(
        &mut self,
        bytes: &[u8],
        mut line: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), E>
    where
        E: From<StreamError>,
    {
        let mut rest = bytes;
        if self.after_cr && !rest.is_empty() {
            self.after_cr = false;
            if rest[0] == b'\n' {
                rest = &rest[1..];
            }
        }
        while let Some(end) = rest.iter().position(|&b| b == b'\n' || b == b'\r') {
            let (text, tail) = (&rest[..end], &rest[end + 1..]);
            if self.partial.is_empty() {
                line(text)?;
            } else {
                self.check(self.partial.len() + text.len())?;
                self.partial.extend_from_slice(text);
                line(&self.partial)?;
                self.partial.clear();
            }
            rest = tail;
            if rest_ended_by_cr(bytes, rest) {
                match rest.first() {
                    Some(b'\n') => rest = &rest[1..],
                    Some(_) => {}
                    None => self.after_cr = true,
                }
            }
        }
        self.check(self.partial.len() + rest.len())?;
        self.partial.extend_from_slice(rest);
        Ok(())
    }

    fn check(&self, len: usize) -> Result<(), StreamError> {
        if len > self.max_line {
            return Err(StreamError::LineTooLarge {
                max_bytes: self.max_line,
            });
        }
        Ok(())
    }

    /// The stream ended: its last line, when it was not ended.
    fn finish(&mut self) -> Option<Vec<u8>> {
        self.after_cr = false;
        (!self.partial.is_empty()).then(|| std::mem::take(&mut self.partial))
    }
}

/// Whether the byte just before `rest` (a suffix of `bytes`) is a `\r`.
fn rest_ended_by_cr(bytes: &[u8], rest: &[u8]) -> bool {
    bytes.len() > rest.len() && bytes[bytes.len() - rest.len() - 1] == b'\r'
}

/// Raw response bytes in, complete lines out, what a model driver reads:
/// it reads line by line, not event by event, to tell a live but silent
/// connection from a stalled one. Bytes that are not UTF-8 are replaced, as
/// a driver reads them.
pub struct Lines {
    splitter: Splitter,
}

impl Lines {
    /// A reader that refuses a line longer than `max_line_bytes`: a server
    /// that never ends a line would otherwise grow it without bound.
    #[must_use]
    pub fn new(max_line_bytes: usize) -> Self {
        Self {
            splitter: Splitter::new(max_line_bytes),
        }
    }

    /// Feeds `bytes`; returns every line they completed, without its line
    /// end.
    ///
    /// # Errors
    ///
    /// A line outgrew the bound.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, StreamError> {
        let mut lines = Vec::new();
        self.splitter.push(bytes, |line| {
            lines.push(String::from_utf8_lossy(line).into_owned());
            Ok::<(), StreamError>(())
        })?;
        Ok(lines)
    }

    /// The body ended: the last line, when the server did not end it.
    pub fn finish(&mut self) -> Option<String> {
        self.splitter
            .finish()
            .map(|line| String::from_utf8_lossy(&line).into_owned())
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
    /// One unfinished line outgrew the bound.
    LineTooLarge { max_bytes: usize },
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotUtf8 => write!(f, "the event stream is not UTF-8"),
            Self::EventTooLarge { max_bytes } => write!(
                f,
                "the event stream sent an event larger than {max_bytes} bytes"
            ),
            Self::LineTooLarge { max_bytes } => write!(
                f,
                "the event stream sent a line longer than {max_bytes} bytes"
            ),
        }
    }
}

impl std::error::Error for StreamError {}

/// Bytes in, the `data:` payloads of complete events out, what a command
/// stream reads. Comment lines (keep-alives) and other fields are skipped;
/// one event's several `data:` lines are joined with newlines, as the format
/// says. The payload is built as its lines arrive: an event's bytes are
/// copied once into it, never searched again.
pub struct Events {
    splitter: Splitter,
    /// The payload of the event being read.
    data: String,
    /// Whether the event has a `data` field (an empty one included).
    has_data: bool,
    max_event_bytes: usize,
}

impl Events {
    /// A decoder that refuses an undelivered event larger than
    /// `max_event_bytes`: a server that never ends an event would otherwise
    /// grow it without bound.
    #[must_use]
    pub fn new(max_event_bytes: usize) -> Self {
        Self {
            splitter: Splitter::new(max_event_bytes),
            data: String::new(),
            has_data: false,
            max_event_bytes,
        }
    }

    /// Feeds `chunk`; returns the payloads of every event it completed.
    ///
    /// # Errors
    ///
    /// The stream is not UTF-8, or one event outgrew the bound.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, StreamError> {
        let mut events = Vec::new();
        let (data, has_data, max) = (&mut self.data, &mut self.has_data, self.max_event_bytes);
        let too_large = StreamError::EventTooLarge { max_bytes: max };
        self.splitter
            .push(chunk, |line| {
                if line.is_empty() {
                    if std::mem::take(has_data) {
                        events.push(std::mem::take(data));
                    }
                    return Ok(());
                }
                let Some(value) = line
                    .strip_prefix(b"data")
                    .filter(|rest| rest.is_empty() || rest[0] == b':')
                else {
                    // A comment, or a field this reader does not use.
                    return Ok(());
                };
                let value = value.strip_prefix(b":").unwrap_or(value);
                let value = value.strip_prefix(b" ").unwrap_or(value);
                let value = std::str::from_utf8(value).map_err(|_| StreamError::NotUtf8)?;
                if data.len() + value.len() + 1 > max {
                    return Err(too_large.clone());
                }
                if std::mem::replace(has_data, true) {
                    data.push('\n');
                }
                data.push_str(value);
                Ok(())
            })
            .map_err(|e| match e {
                StreamError::LineTooLarge { .. } => too_large.clone(),
                other => other,
            })?;
        // What waits for its end, the payload so far and the unfinished
        // line, is held to the bound together.
        if self.data.len() + self.splitter.partial.len() > self.max_event_bytes {
            return Err(too_large);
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
            let mut lines = Lines::new(1024);
            let mut got = lines.push(&raw[..split]).unwrap();
            got.extend(lines.push(&raw[split..]).unwrap());
            assert_eq!(got, ["data: café 中 🎉", ": ping"], "split at {split}");
            assert_eq!(lines.finish(), None);
        }
    }

    #[test]
    fn an_unterminated_last_line_is_kept_for_finish() {
        let mut lines = Lines::new(1024);
        assert!(lines.push(b"data: [DONE]").unwrap().is_empty());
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

    /// A line ends at `\n`, `\r\n` or a lone `\r`, as the format says,
    /// wherever the reads split the stream; a field with no colon is that
    /// field with an empty value.
    #[test]
    fn every_split_of_a_stream_gives_the_same_events() {
        let stream = "data: åäö 🎉\r\n: keep\r\nid: 7\r\n\r\ndata: a\rdata: b\r\rdata\n\ndata:x\ndata:  y\n\n".as_bytes();
        let whole = vec![
            "åäö 🎉".to_string(),
            "a\nb".to_string(),
            String::new(),
            "x\n y".to_string(),
        ];
        assert_eq!(Events::new(1024).push(stream).unwrap(), whole);
        for split in 1..stream.len() {
            let mut events = Events::new(1024);
            let mut got = events.push(&stream[..split]).unwrap();
            got.extend(events.push(&stream[split..]).unwrap());
            assert_eq!(got, whole, "split at {split}");
        }
        let mut events = Events::new(1024);
        let one_by_one: Vec<String> = stream
            .iter()
            .flat_map(|b| events.push(std::slice::from_ref(b)).unwrap())
            .collect();
        assert_eq!(one_by_one, whole);
    }

    /// The bound holds for the payload so far and the unfinished line
    /// together, however the event is cut into lines.
    #[test]
    fn an_event_of_many_lines_past_the_bound_ends_the_stream() {
        let mut events = Events::new(16);
        assert!(events.push(b"data: 0123456\ndata: 78").unwrap().is_empty());
        assert_eq!(
            events.push(b"9abcdef"),
            Err(StreamError::EventTooLarge { max_bytes: 16 })
        );
    }

    #[test]
    fn a_line_past_the_bound_ends_the_stream() {
        let mut lines = Lines::new(16);
        assert!(lines.push(b"data: 0123456789").unwrap().is_empty());
        assert_eq!(
            lines.push(b"abcdef"),
            Err(StreamError::LineTooLarge { max_bytes: 16 })
        );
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
