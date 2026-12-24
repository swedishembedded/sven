// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over long agent sessions then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The recall index a compaction leaves after its notes (SL-SPEC-002 CTX-2):
//! the tool calls the notes replace, by call id, and how to get any of their
//! outputs back as it was.
//!
//! The notes are the model's own words, and a model paraphrases; the index is
//! made from the messages, so an id it names is exact. It is carried forward:
//! the index of an earlier compaction, now inside the history being
//! compacted, is read back and continued, so the first call of a long session
//! is still named after many compactions. A failure stays listed longest
//! (the first and last [`KEPT_FAILURES`]), then the newest
//! [`KEPT_RECENT`] other calls; the rest are counted, and the listing action
//! names every one.

use sven_model::{Message, MessageContent, ToolResultContent};

/// The first words of an index, by which a later compaction finds it.
pub const RECALL_INDEX_MARKER: &str = "[Earlier tool outputs are kept as they were";

/// Failures listed from each end of the session.
pub const KEPT_FAILURES: usize = 25;
/// The newest other calls listed.
pub const KEPT_RECENT: usize = 20;

const HEADER: &str = "[Earlier tool outputs are kept as they were; this compaction did not \
lose them. Get one back exactly, never by running the tool again, with \
context(action=\"recall\", id=\"<call id>\"); list them with \
context(action=\"journal\"), errors=true for failures only.]";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    call_id: String,
    tool: String,
    failed: bool,
}

/// The index of the tool calls in `covered` (the messages a compaction
/// replaces, earlier indexes included), or `None` when they hold no call.
#[must_use]
pub fn recall_index(covered: &[Message]) -> Option<String> {
    let mut listed: Vec<Listed> = Vec::new();
    let mut unlisted = 0usize;
    for message in covered {
        match &message.content {
            MessageContent::Text(text) if text.contains(RECALL_INDEX_MARKER) => {
                unlisted += read_index(text, &mut listed);
            }
            MessageContent::ToolCall {
                tool_call_id,
                function,
            } => listed.push(Listed {
                call_id: tool_call_id.clone(),
                tool: function.name.clone(),
                failed: false,
            }),
            MessageContent::ToolResult {
                tool_call_id,
                content,
            } => {
                let failed = match content {
                    ToolResultContent::Text(text) => text.starts_with("error: "),
                    ToolResultContent::Parts(_) => false,
                };
                if let Some(call) = listed.iter_mut().rev().find(|l| l.call_id == *tool_call_id) {
                    call.failed |= failed;
                }
            }
            _ => {}
        }
    }
    if listed.is_empty() && unlisted == 0 {
        return None;
    }
    let (kept, dropped) = bounded(listed);
    let mut index = String::from(HEADER);
    for call in kept {
        index.push_str(&format!("\n- `{}` {}", call.call_id, call.tool));
        if call.failed {
            index.push_str(" failed");
        }
    }
    if unlisted + dropped > 0 {
        index.push_str(&format!(
            "\n({} earlier calls are not listed; context(action=\"journal\") lists every one.)",
            unlisted + dropped
        ));
    }
    Some(index)
}

/// Reads the calls an earlier index in `text` lists into `listed`, and
/// returns how many it said it left out.
fn read_index(text: &str, listed: &mut Vec<Listed>) -> usize {
    let Some(at) = text.find(RECALL_INDEX_MARKER) else {
        return 0;
    };
    let mut unlisted = 0;
    for line in text[at..].lines().skip(1) {
        if let Some(rest) = line.strip_prefix("- `") {
            let Some((call_id, after)) = rest.split_once('`') else {
                break;
            };
            let mut words = after.split_whitespace();
            listed.push(Listed {
                call_id: call_id.to_string(),
                tool: words.next().unwrap_or_default().to_string(),
                failed: words.next() == Some("failed"),
            });
        } else if let Some(rest) = line.strip_prefix('(') {
            unlisted += rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            break;
        } else {
            break;
        }
    }
    unlisted
}

/// The calls kept in the index, in order, and how many were left out.
fn bounded(listed: Vec<Listed>) -> (Vec<Listed>, usize) {
    let failures: Vec<usize> = (0..listed.len()).filter(|&i| listed[i].failed).collect();
    let others: Vec<usize> = (0..listed.len()).filter(|&i| !listed[i].failed).collect();
    let mut keep = vec![false; listed.len()];
    let ends = |all: &[usize], from_each: usize, keep: &mut Vec<bool>| {
        for (n, &i) in all.iter().enumerate() {
            if n < from_each || n + from_each >= all.len() {
                keep[i] = true;
            }
        }
    };
    ends(&failures, KEPT_FAILURES, &mut keep);
    for &i in others.iter().rev().take(KEPT_RECENT) {
        keep[i] = true;
    }
    let dropped = keep.iter().filter(|k| !**k).count();
    let kept = listed
        .into_iter()
        .zip(keep)
        .filter_map(|(l, k)| k.then_some(l))
        .collect();
    (kept, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_model::FunctionCall;

    fn call(id: &str) -> Message {
        Message {
            role: sven_model::Role::Assistant,
            content: MessageContent::ToolCall {
                tool_call_id: id.into(),
                function: FunctionCall {
                    name: "shell".into(),
                    arguments: "{}".into(),
                },
            },
            reasoning: None,
            sampled: None,
        }
    }

    fn exchange(id: &str, failed: bool) -> [Message; 2] {
        let text = if failed { "error: boom" } else { "ok" };
        [call(id), Message::tool_result(id, text)]
    }

    #[test]
    fn the_first_failure_is_still_named_after_many_compactions() {
        // Each compaction covers the previous notes (with their index) and
        // the calls made since; the first failing call survives them all.
        let mut notes: Option<String> = None;
        for round in 0..30 {
            let mut covered: Vec<Message> = notes.iter().map(Message::user).collect();
            for n in 0..5 {
                let id = format!("r{round}-{n}");
                covered.extend(exchange(&id, round == 0 && n == 2));
            }
            notes = recall_index(&covered);
        }
        let index = notes.unwrap();
        assert!(index.starts_with(RECALL_INDEX_MARKER));
        assert!(index.contains("\n- `r0-2` shell failed"), "{index}");
        assert!(index.contains("\n- `r29-4` shell"), "{index}");
        assert!(
            index.contains(&format!("({} earlier calls", 150 - 1 - KEPT_RECENT)),
            "{index}"
        );
        assert!(index.lines().count() <= 2 + 2 * KEPT_FAILURES + KEPT_RECENT);
    }

    #[test]
    fn a_history_without_calls_has_no_index() {
        assert_eq!(recall_index(&[Message::user("hi")]), None);
    }
}
