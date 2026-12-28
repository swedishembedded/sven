// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 VER-2: for every order in which the journal and the live
//! stream arrive, with duplicates, the snapshot after the last entry is the
//! snapshot of the same conversation seen without a break (JNL-15).
//!
//! Each stream keeps its own order (the transport is ordered); what varies is
//! how the two interleave and which batches arrive again. The orders come
//! from a fixed list of seeds, so a run is the same on every machine; a
//! failure names its seed.

use sven_interaction::frame::PartTracker;
use sven_interaction::{Frame, Model, Snapshot, Source};
use sven_journal::{Body, Content, Entry, Role, Writer, MAIN_THREAD};
use sven_vocab::reply::{ReplyFinish, SampledCall, SampledReply};
use sven_vocab::{SessionEvent, ToolCall};

/// A small deterministic generator (xorshift64*), so no dependency decides
/// the orders.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn entry(seq: u64, answer: &str, body: Body) -> Entry {
    Entry {
        conversation: "c1".into(),
        thread: MAIN_THREAD.into(),
        seq,
        writer: Writer::host("h1"),
        at_ms: seq,
        answer_id: Some(answer.into()),
        body,
    }
}

fn filed(text: &str, reasoning: &str, calls: &[(&str, &str)]) -> SessionEvent {
    SessionEvent::ReplyFiled(SampledReply {
        text: text.into(),
        reasoning: reasoning.into(),
        calls: calls
            .iter()
            .map(|(id, name)| SampledCall {
                id: (*id).into(),
                name: (*name).into(),
                arguments: "{}".into(),
            })
            .collect(),
        sampled: None,
        finish: ReplyFinish::Stop,
    })
}

/// The conversation: (entries, frames) of each moment, in the order they
/// happened. Frames are stamped as a host stamps them.
fn conversation() -> Vec<(Vec<Entry>, Vec<Frame>)> {
    let mut tracker = PartTracker::default();
    let mut stamp = |answer: &str, event: SessionEvent| {
        tracker.stamp(Frame::unstamped(Some(answer.into()), event))
    };
    let message = |role, text: &str| Body::message(role, text);
    vec![
        (vec![entry(1, "a1", message(Role::User, "look"))], vec![]),
        (
            vec![],
            vec![
                stamp("a1", SessionEvent::ThinkingDelta("plan".into())),
                stamp("a1", SessionEvent::TextDelta("Let me ".into())),
                stamp("a1", SessionEvent::TextDelta("look.".into())),
                stamp(
                    "a1",
                    SessionEvent::ToolCallStarted(ToolCall {
                        id: "c1".into(),
                        name: "shell".into(),
                        args: serde_json::json!({}),
                    }),
                ),
                stamp("a1", filed("Let me look.", "plan", &[("c1", "shell")])),
            ],
        ),
        (
            vec![
                entry(
                    2,
                    "a1",
                    Body::Message {
                        role: Role::Assistant,
                        content: Content::text("Let me look."),
                        reasoning: Some(Content::text("plan")),
                        attachments: Vec::new(),
                        origin: None,
                    },
                ),
                entry(
                    3,
                    "a1",
                    Body::ToolCall {
                        call_id: "c1".into(),
                        tool: "shell".into(),
                        arguments: Content::text("{}"),
                    },
                ),
            ],
            vec![stamp(
                "a1",
                SessionEvent::ToolCallFinished {
                    call_id: "c1".into(),
                    tool_name: "shell".into(),
                    output: "src".into(),
                    is_error: false,
                    images: Vec::new(),
                    artifacts: Vec::new(),
                },
            )],
        ),
        (
            vec![entry(
                4,
                "a1",
                Body::ToolResult {
                    call_id: "c1".into(),
                    tool: "shell".into(),
                    is_error: false,
                    output: Content::text("src"),
                    shown: None,
                    images: Vec::new(),
                    artifacts: Vec::new(),
                    cut: None,
                    file: None,
                    failure: None,
                    entities: Vec::new(),
                },
            )],
            vec![
                stamp("a1", SessionEvent::TextDelta("One ".into())),
                stamp("a1", SessionEvent::TextDelta("directory.".into())),
                stamp("a1", filed("One directory.", "", &[])),
                stamp("a1", SessionEvent::TurnComplete),
            ],
        ),
        (
            vec![
                entry(5, "a1", message(Role::Assistant, "One directory.")),
                entry(
                    6,
                    "a1",
                    Body::TurnEnded {
                        stopped: false,
                        partial: None,
                    },
                ),
                entry(7, "a2", message(Role::User, "write it up")),
                entry(
                    8,
                    "a2",
                    Body::QuestionAsked {
                        id: "q1".into(),
                        questions: vec!["Which format?".into()],
                        link: None,
                    },
                ),
                entry(
                    9,
                    "a2",
                    Body::QuestionAnswered {
                        id: "q1".into(),
                        answer: Content::text("md"),
                    },
                ),
            ],
            vec![
                stamp("a2", SessionEvent::TextDelta("Writing the ".into())),
                stamp(
                    "a2",
                    SessionEvent::Aborted {
                        partial_text: "Writing the ".into(),
                    },
                ),
            ],
        ),
        (
            vec![entry(
                10,
                "a2",
                Body::TurnEnded {
                    stopped: true,
                    partial: Some(Content::text("Writing the ")),
                },
            )],
            vec![],
        ),
    ]
}

/// What a person sees: everything but the bookkeeping of what arrived.
fn seen(snapshot: &Snapshot) -> serde_json::Value {
    let mut v = serde_json::to_value(snapshot).unwrap();
    v.as_object_mut().unwrap().remove("seq");
    v
}

fn without_a_break() -> serde_json::Value {
    let mut model = Model::main(Source::Record);
    for (entries, frames) in conversation() {
        model.apply_frames(&frames);
        model.apply_entries(&entries);
    }
    seen(model.snapshot())
}

#[test]
fn every_order_of_delivery_ends_in_the_snapshot_of_an_unbroken_one() {
    let want = without_a_break();
    let moments = conversation();
    let entries: Vec<Vec<Entry>> = moments
        .iter()
        .map(|(e, _)| e.clone())
        .filter(|e| !e.is_empty())
        .collect();
    let frames: Vec<Vec<Frame>> = moments
        .iter()
        .map(|(_, f)| f.clone())
        .filter(|f| !f.is_empty())
        .collect();
    for seed in 1..=500u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut model = Model::main(Source::Record);
        let (mut e, mut f) = (0, 0);
        while e < entries.len() || f < frames.len() {
            let take_entries = f == frames.len() || (e < entries.len() && rng.below(2) == 0);
            if take_entries {
                model.apply_entries(&entries[e]);
                e += 1;
            } else {
                model.apply_frames(&frames[f]);
                f += 1;
            }
            // A batch delivered again: an entry batch after a restart of the
            // upload, a frame batch after a reconnect.
            if rng.below(4) == 0 && e > 0 {
                model.apply_entries(&entries[rng.below(e as u64) as usize]);
            }
            if rng.below(4) == 0 && f > 0 {
                model.apply_frames(&frames[rng.below(f as u64) as usize]);
            }
        }
        let got = seen(model.snapshot());
        assert_eq!(
            got, want,
            "seed {seed}: the snapshot differs from an unbroken delivery"
        );
    }
}

/// A card shows what it can hold: of an output kept elsewhere, the part the
/// model was shown.
#[test]
fn a_long_output_is_shown_as_the_model_was_shown_it() {
    let shown_of = |output: Content| {
        let call = Body::ToolCall {
            call_id: "c1".into(),
            tool: "shell".into(),
            arguments: Content::text("{}"),
        };
        let result = Body::ToolResult {
            call_id: "c1".into(),
            tool: "shell".into(),
            is_error: false,
            output,
            shown: Some(Content::text("first ... last")),
            images: Vec::new(),
            artifacts: Vec::new(),
            cut: None,
            file: None,
            failure: None,
            entities: Vec::new(),
        };
        let mut model = Model::main(Source::Record);
        model.apply_entries(&[entry(1, "a1", call), entry(2, "a1", result)]);
        serde_json::to_string(model.snapshot()).unwrap()
    };
    let stored = shown_of(Content::Stored {
        digest: "ab".repeat(32),
        bytes: 300_000_000,
    });
    assert!(stored.contains("first ... last"), "{stored}");
    assert!(shown_of(Content::text("all of it")).contains("all of it"));
}
