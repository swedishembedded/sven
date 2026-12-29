// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the guidance of a tool server that answers after the
//! system prompt was built: the model is told it once, on the newest message
//! of the next request, and every later request carries it where it was, so
//! the prompt's prefix never changes.

use sven_model::{Message, MessageContent};

use crate::instructions::ListingDisclosure;
use crate::server_instructions::{ServerInstructions, SharedServerInstructions};
use crate::LateGuidance;

fn server(name: &str, text: &str) -> ServerInstructions {
    ServerInstructions {
        server: name.into(),
        text: text.into(),
    }
}

fn text_of(message: &Message) -> String {
    match &message.content {
        MessageContent::Text(t) => t.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_server_that_answers_after_the_prompt_is_told_once_where_it_first_was() {
    let shared = SharedServerInstructions::default();
    shared.set(vec![server("early", "Use early-ping first.")]);
    // The prompt is built now: it tells `early` only.
    shared.told_in_prompt(&shared.get(), ListingDisclosure::Full);
    // Then the late server answers.
    shared.set(vec![
        server("early", "Use early-ping first."),
        server("late", "Ask late-find before writing."),
    ]);
    let mut guidance = LateGuidance::new(shared.clone());

    let mut first = vec![Message::user("hello")];
    guidance.apply("main", &mut first);
    let told = text_of(&first[0]);
    assert!(told.contains("Ask late-find before writing."), "{told}");
    assert!(
        !told.contains("Use early-ping first."),
        "the prompt told it already"
    );

    // The next request: the note stays on the message it was put on, and the
    // newest message gets nothing more.
    let mut second = vec![
        Message::user("hello"),
        Message::assistant("hi"),
        Message::user("go on"),
    ];
    guidance.apply("main", &mut second);
    assert_eq!(
        text_of(&second[0]),
        told,
        "the request begins with the previous one"
    );
    assert_eq!(text_of(&second[2]), "go on");
}

#[test]
fn guidance_the_prompt_leaves_out_on_purpose_is_never_added_late() {
    let shared = SharedServerInstructions::default();
    shared.not_told_in_prompt();
    shared.set(vec![server("late", "Ask late-find before writing.")]);
    let mut guidance = LateGuidance::new(shared);
    let mut messages = vec![Message::user("hello")];
    guidance.apply("main", &mut messages);
    assert_eq!(text_of(&messages[0]), "hello");
}

#[test]
fn nothing_is_added_before_the_prompt_is_built_or_when_no_server_is_late() {
    let shared = SharedServerInstructions::default();
    shared.set(vec![server("early", "Use early-ping first.")]);
    let mut guidance = LateGuidance::new(shared.clone());
    let mut messages = vec![Message::user("hello")];
    guidance.apply("main", &mut messages);
    assert_eq!(text_of(&messages[0]), "hello", "no prompt yet");
    shared.told_in_prompt(&shared.get(), ListingDisclosure::Full);
    guidance.apply("main", &mut messages);
    assert_eq!(
        text_of(&messages[0]),
        "hello",
        "the prompt told every server"
    );
}

#[test]
fn a_history_rewritten_by_compaction_is_told_again_on_its_newest_message() {
    let shared = SharedServerInstructions::default();
    shared.told_in_prompt(&shared.get(), ListingDisclosure::Full);
    shared.set(vec![server("late", "Ask late-find before writing.")]);
    let mut guidance = LateGuidance::new(shared);
    let mut first = vec![Message::user("hello")];
    guidance.apply("main", &mut first);
    // Compaction replaced the history: the note it carried is gone with it.
    let mut compacted = vec![Message::user("summary of the conversation")];
    guidance.apply("main", &mut compacted);
    assert!(text_of(&compacted[0]).contains("Ask late-find before writing."));
}

#[test]
fn each_thread_is_told_on_its_own() {
    let shared = SharedServerInstructions::default();
    shared.told_in_prompt(&shared.get(), ListingDisclosure::Full);
    shared.set(vec![server("late", "Ask late-find before writing.")]);
    let mut guidance = LateGuidance::new(shared);
    let mut main = vec![Message::user("hello")];
    guidance.apply("main", &mut main);
    let mut helper = vec![Message::user("a delegated task")];
    guidance.apply("t7", &mut helper);
    assert!(text_of(&helper[0]).contains("Ask late-find before writing."));
}
