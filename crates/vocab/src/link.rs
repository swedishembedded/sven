// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for asking a person to act on a
// web page without the agent being able to act for them, for its clients. If
// your team needs expertise in consent flows for AI agents then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A page a question asks the person to open, and the two answers such a
//! question has.
//!
//! The link rides the existing question path (`SessionEvent::Question`)
//! as one optional field, so a surface that does not know it still shows the
//! question as text and works with its two option buttons.

use serde::{Deserialize, Serialize};

/// A page a question asks the person to open. Never opened before the person
/// chooses [`LINK_ACCEPT`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkToOpen {
    /// The whole address, shown to the person as it is.
    pub url: String,
}

/// The answer that agrees to a question carrying a link or asking consent.
pub const LINK_ACCEPT: &str = "accept";

/// The answer that refuses such a question.
pub const LINK_DECLINE: &str = "decline";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionEvent;

    /// Spec: a question without a link is told byte for byte as before, so
    /// an older peer reading it sees nothing new; one with a link round-trips.
    #[test]
    fn a_question_without_a_link_is_unchanged_on_the_wire_and_a_link_round_trips() {
        let plain = SessionEvent::Question {
            id: "q1".into(),
            questions: vec!["Which board?".into()],
            link: None,
        };
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"Question":{"id":"q1","questions":["Which board?"]}}"#
        );
        let old: SessionEvent =
            serde_json::from_str(r#"{"Question":{"id":"q1","questions":["Which board?"]}}"#)
                .unwrap();
        assert_eq!(old, plain);

        let linked = SessionEvent::Question {
            id: "q2".into(),
            questions: vec!["Connect?".into()],
            link: Some(LinkToOpen {
                url: "https://example.com/connect/1".into(),
            }),
        };
        let json = serde_json::to_string(&linked).unwrap();
        assert!(json.contains(r#""link":{"url":"https://example.com/connect/1"}"#));
        assert_eq!(serde_json::from_str::<SessionEvent>(&json).unwrap(), linked);
    }
}
