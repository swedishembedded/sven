// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for what a person does on another surface for a session this
//! terminal records (SL-SPEC-004 TUI-28): their message waits in the
//! session's input box as theirs, named when it is not the owner's, and goes
//! to the agent only when the person at the terminal sends it (SEC-1); a decision
//! made elsewhere answers the terminal's question for that call at once and
//! takes it down.
//!
//! Swedish Embedded AB implements solutions for following one conversation
//! from every surface, for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use sven_tools_agent::Question;

use crate::app::elsewhere::{approval_question_id, FromElsewhere};
use crate::app::App;

#[tokio::test]
async fn a_message_written_elsewhere_waits_in_the_input_named_as_its_writers() {
    let (mut app, mut rx) = App::for_testing();
    let session = app.sessions.active_id.as_str().to_string();
    app.input.buffer = "my own draft ".into();
    app.take_from_elsewhere(FromElsewhere::Message {
        session,
        text: "and the tests?".into(),
        author: Some("Ana".into()),
    });
    assert_eq!(
        app.input_buffer_for_test(),
        "my own draft\n\nAna wrote: and the tests?"
    );
    assert!(
        rx.try_recv().is_err(),
        "nothing goes to the agent until the person at the terminal sends it"
    );
}

#[tokio::test]
async fn a_decision_made_elsewhere_answers_the_question_for_that_call() {
    let (mut app, _rx) = App::for_testing();
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    app.handle_question_request(sven_tools_agent::QuestionRequest {
        id: approval_question_id("a1"),
        questions: vec![Question {
            prompt: "Allow shell?".into(),
            options: vec!["yes".into(), "no".into()],
            allow_multiple: false,
        }],
        link: None,
        answer_tx,
    });
    let session = app.sessions.active_id.as_str().to_string();
    app.take_from_elsewhere(FromElsewhere::Decision {
        session: session.clone(),
        call_id: "other".into(),
        approved: true,
    });
    assert!(
        app.ui.question_modal.is_some(),
        "another call's decision changes nothing"
    );
    app.take_from_elsewhere(FromElsewhere::Decision {
        session,
        call_id: "a1".into(),
        approved: false,
    });
    assert!(app.ui.question_modal.is_none(), "taken down");
    assert_eq!(answer_rx.await.unwrap(), "no");
}
