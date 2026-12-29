// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements streaming agent interfaces that show the
// same words in every client for its clients. If your team needs expertise
// in ordering and deduplicating live event streams then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Live frames and their place in an answer (ADR 0011).
//!
//! A frame is one session event of the live stream. A word streamed in an
//! answer is placed by three things: the answer, the reply in it (`part`: one
//! reply per model request, from 0) and the position of its first character
//! in that reply's text or reasoning (`offset`, in Unicode scalar values).
//! A tool call is placed by its call id.
//!
//! [`PartTracker`] is the one rule that numbers them. A host stamps frames
//! with it before they leave; the model applies the same tracker to a frame
//! that arrives unstamped, so both agree on where every word goes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sven_vocab::SessionEvent;

/// One event of the live stream, with its place in an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// The answer the event belongs to; absent for a session without
    /// answer ids (a local session, an older server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// The reply of the answer the event belongs to, from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
    /// For a text or reasoning delta: the position of its first character
    /// in the reply's text or reasoning, in Unicode scalar values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// When the host saw the event, in milliseconds since the Unix epoch.
    /// Absent from a host that does not say; the model then knows no time of
    /// what only frames show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    pub event: SessionEvent,
}

impl Frame {
    /// A frame of `event` that names no place yet.
    #[must_use]
    pub fn unstamped(answer_id: Option<String>, event: SessionEvent) -> Self {
        Self {
            answer_id,
            part: None,
            offset: None,
            at_ms: None,
            event,
        }
    }
}

/// Where the words of one answer have reached.
#[derive(Debug, Default, Clone, PartialEq)]
struct AnswerPlace {
    /// The reply the next words belong to: how many replies were filed.
    reply: u32,
    /// Characters of the reply's text so far.
    text: u64,
    /// Characters of the reply's reasoning so far.
    reasoning: u64,
}

/// Numbers the frames of each answer (ADR 0011): the reply a frame belongs
/// to and, for a delta, its offset. A reply ends when it is filed
/// ([`SessionEvent::ReplyFiled`]); an answer ends at
/// [`SessionEvent::TurnComplete`] or [`SessionEvent::Aborted`].
#[derive(Debug, Default, Clone)]
pub struct PartTracker {
    answers: HashMap<String, AnswerPlace>,
}

impl PartTracker {
    /// The place of `event` in `answer` (`part`, `offset`), advancing the
    /// tracker past it. An answer without an id is tracked as one answer of
    /// its own, which ends with its turn.
    pub fn place(
        &mut self,
        answer: Option<&str>,
        event: &SessionEvent,
    ) -> (Option<u32>, Option<u64>) {
        let key = answer.unwrap_or_default().to_string();
        match event {
            SessionEvent::TextDelta(text) => {
                let place = self.answers.entry(key).or_default();
                let at = place.text;
                place.text += chars(text);
                (Some(place.reply), Some(at))
            }
            SessionEvent::ThinkingDelta(text) => {
                let place = self.answers.entry(key).or_default();
                let at = place.reasoning;
                place.reasoning += chars(text);
                (Some(place.reply), Some(at))
            }
            SessionEvent::ReplyFiled(_) => {
                let place = self.answers.entry(key).or_default();
                let reply = place.reply;
                *place = AnswerPlace {
                    reply: reply + 1,
                    ..AnswerPlace::default()
                };
                (Some(reply), None)
            }
            SessionEvent::TurnComplete | SessionEvent::Aborted { .. } => {
                let reply = self.answers.remove(&key).map(|p| p.reply);
                (reply, None)
            }
            _ => (self.answers.get(&key).map(|p| p.reply), None),
        }
    }

    /// `frame` with its place filled in where it names none.
    pub fn stamp(&mut self, mut frame: Frame) -> Frame {
        let (part, offset) = self.place(frame.answer_id.as_deref(), &frame.event);
        frame.part = frame.part.or(part);
        frame.offset = frame.offset.or(offset);
        frame
    }
}

/// The length of `text` in the unit offsets count: Unicode scalar values.
#[must_use]
pub fn chars(text: &str) -> u64 {
    text.chars().count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::reply::{ReplyFinish, SampledReply};

    fn filed() -> SessionEvent {
        SessionEvent::ReplyFiled(SampledReply {
            text: String::new(),
            reasoning: String::new(),
            calls: Vec::new(),
            sampled: None,
            finish: ReplyFinish::Stop,
        })
    }

    #[test]
    fn words_are_placed_by_reply_and_offset_in_characters() {
        let mut t = PartTracker::default();
        let a = Some("a1");
        assert_eq!(
            t.place(a, &SessionEvent::ThinkingDelta("hm".into())),
            (Some(0), Some(0))
        );
        assert_eq!(
            t.place(a, &SessionEvent::TextDelta("Hå".into())),
            (Some(0), Some(0))
        );
        assert_eq!(
            t.place(a, &SessionEvent::TextDelta("llo".into())),
            (Some(0), Some(2))
        );
        assert_eq!(
            t.place(a, &SessionEvent::ThinkingDelta("m".into())),
            (Some(0), Some(2))
        );
        assert_eq!(t.place(a, &filed()), (Some(0), None));
        assert_eq!(
            t.place(a, &SessionEvent::TextDelta("next".into())),
            (Some(1), Some(0))
        );
    }

    #[test]
    fn answers_are_numbered_apart_and_end_with_their_turn() {
        let mut t = PartTracker::default();
        t.place(Some("a1"), &filed());
        assert_eq!(
            t.place(Some("a2"), &SessionEvent::TextDelta("x".into())),
            (Some(0), Some(0))
        );
        assert_eq!(
            t.place(Some("a1"), &SessionEvent::TextDelta("y".into())),
            (Some(1), Some(0))
        );
        t.place(Some("a1"), &SessionEvent::TurnComplete);
        assert_eq!(
            t.place(Some("a1"), &SessionEvent::TextDelta("z".into())),
            (Some(0), Some(0))
        );
    }

    #[test]
    fn a_stamped_frame_keeps_the_place_its_host_gave_it() {
        let mut t = PartTracker::default();
        let frame = Frame {
            answer_id: Some("a".into()),
            part: Some(3),
            offset: Some(40),
            at_ms: None,
            event: SessionEvent::TextDelta("w".into()),
        };
        assert_eq!(t.stamp(frame.clone()), frame);
        let unstamped = Frame::unstamped(None, SessionEvent::TextDelta("w".into()));
        let stamped = t.stamp(unstamped);
        assert_eq!((stamped.part, stamped.offset), (Some(0), Some(0)));
    }
}
