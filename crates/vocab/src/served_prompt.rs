// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose recorded sessions say
// exactly which prompt every model request was served, for its clients. If
// your team needs expertise in agent trajectories as reproducible training
// data then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The prompt a model request was served, as digests a trajectory can be
//! checked against.
//!
//! A request is its system messages, its tool definitions and its history.
//! Each history message is digested in a provider-neutral form,
//! [`ServedMessage`], which is what a trajectory's steps hold of it: a user's
//! words, the assistant's words, a call (its id, its tool and its argument
//! text exactly as the model wrote it) and a call's result as the model was
//! shown it. The first message of a reply also carries the reply's reasoning
//! and the server's record of what it sampled, which a provider that takes
//! them sends back.
//!
//! The digests are SHA-256 in lowercase hexadecimal:
//!
//! - a message: of its [`ServedMessage`] JSON ([`message_sha256`]);
//! - the system part: of the JSON array of the system messages' texts
//!   ([`system_sha256`]);
//! - the tools: of each definition's digest followed by a newline, in request
//!   order ([`tools_sha256`]; the same as a prompt manifest's);
//! - the prompt: of `system:<system>\ntools:<tools>\n` followed by each
//!   history message's digest and a newline ([`prompt_sha256`]);
//! - a span of history: of its messages' digests, each followed by a newline
//!   ([`span_sha256`]).
//!
//! A request records the prompt digest, and the system texts and tool
//! definitions only where they differ from what the thread sent before
//! ([`ServedPrompt`]). A request whose history does not extend the previous
//! one says what it kept and what stands in for the rest ([`ReplacedSpan`]).
//! A trajectory then holds what rebuilds every request's prompt.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// One history message as a request carried it, in the form a trajectory's
/// steps hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum ServedMessage {
    /// A user-role message: the person's words, a note or notice of the
    /// runtime, compaction notes.
    User { text: String },
    /// The assistant's words.
    Assistant {
        text: String,
        #[serde(flatten)]
        reply: ReplyHead,
    },
    /// A tool call: its argument text exactly as the model wrote it (empty
    /// when it wrote none).
    Call {
        id: String,
        name: String,
        arguments: String,
        #[serde(flatten)]
        reply: ReplyHead,
    },
    /// A call's result as the model was shown it.
    Result { call_id: String, text: String },
}

/// What the first message of a reply carries besides its content; empty on
/// every other message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyHead {
    /// The reasoning the model produced before the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// The server's record of what it sampled, as the exact JSON text it sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled: Option<String>,
}

/// What a request was served, as its account records it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServedPrompt {
    /// [`prompt_sha256`] of the request.
    pub sha256: String,
    /// The texts of the request's system messages, when they differ from
    /// those of the thread's previous request (its first request, a rewritten
    /// system prompt); an empty list is a request without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<Vec<String>>,
    /// The digests of the offered tool definitions in request order, when
    /// the list differs from the thread's previous request's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// The definitions (`name`, `description`, `parameters`) of the tools in
    /// `tools` whose digest the thread had not sent before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_definitions: Vec<Value>,
}

/// What a request whose history does not extend the previous request's
/// history kept of it and what stands in for the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacedSpan {
    /// How many leading messages of the previous request's history this
    /// request's history still begins with.
    pub kept: u32,
    /// [`span_sha256`] of the previous request's messages after the kept
    /// ones: the span that was replaced.
    pub sha256: String,
    /// This request's history after the kept messages: the notes, recap or
    /// trimmed remainder that stands in for the replaced span, and every
    /// message after it.
    pub replacement: Vec<ServedMessage>,
}

/// The lowercase hexadecimal SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The digest of one history message.
#[must_use]
pub fn message_sha256(message: &ServedMessage) -> String {
    sha256_hex(
        serde_json::to_string(message)
            .expect("a served message always serializes")
            .as_bytes(),
    )
}

/// The digest of a request's system part: its system messages' texts.
#[must_use]
pub fn system_sha256(texts: &[String]) -> String {
    sha256_hex(
        serde_json::to_string(texts)
            .expect("strings always serialize")
            .as_bytes(),
    )
}

/// The digest of an ordered list of tool-definition digests.
#[must_use]
pub fn tools_sha256<S: AsRef<str>>(tool_digests: &[S]) -> String {
    let list: String = tool_digests
        .iter()
        .map(|d| format!("{}\n", d.as_ref()))
        .collect();
    sha256_hex(list.as_bytes())
}

/// The digest of a span of history, from its messages' digests.
#[must_use]
pub fn span_sha256<S: AsRef<str>>(message_digests: &[S]) -> String {
    let list: String = message_digests
        .iter()
        .map(|d| format!("{}\n", d.as_ref()))
        .collect();
    sha256_hex(list.as_bytes())
}

/// The digest of a whole served prompt, from its parts' digests.
#[must_use]
pub fn prompt_sha256<S: AsRef<str>>(system: &str, tools: &str, message_digests: &[S]) -> String {
    let mut text = format!("system:{system}\ntools:{tools}\n");
    for digest in message_digests {
        text.push_str(digest.as_ref());
        text.push('\n');
    }
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digests_are_pinned() {
        // A consumer in another language recomputes these; the forms are the
        // contract, so they are pinned to literal values.
        let user = ServedMessage::User { text: "go".into() };
        assert_eq!(
            serde_json::to_string(&user).unwrap(),
            r#"{"role":"user","text":"go"}"#
        );
        assert_eq!(
            message_sha256(&user),
            sha256_hex(br#"{"role":"user","text":"go"}"#)
        );
        assert_eq!(system_sha256(&["s".into()]), sha256_hex(br#"["s"]"#));
        assert_eq!(tools_sha256(&["a", "b"]), sha256_hex(b"a\nb\n"));
        assert_eq!(span_sha256::<&str>(&[]), sha256_hex(b""));
        assert_eq!(
            prompt_sha256("s", "t", &["m"]),
            sha256_hex(b"system:s\ntools:t\nm\n")
        );
        let call = ServedMessage::Call {
            id: "c".into(),
            name: "read".into(),
            arguments: "{\"n\": 1}".into(),
            reply: ReplyHead::default(),
        };
        assert_eq!(
            serde_json::to_string(&call).unwrap(),
            r#"{"role":"call","id":"c","name":"read","arguments":"{\"n\": 1}"}"#
        );
        let thought = ServedMessage::Assistant {
            text: "ok".into(),
            reply: ReplyHead {
                reasoning: Some("hm".into()),
                sampled: None,
            },
        };
        assert_eq!(
            serde_json::to_string(&thought).unwrap(),
            r#"{"role":"assistant","text":"ok","reasoning":"hm"}"#
        );
    }
}
