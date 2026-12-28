// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for what the attachment picker offers of the service sven is
//! signed in to, and what a turn with such an item sends (SL-SPEC-012
//! VER-W23, VER-W24; ATT-2 to ATT-5), with a recording stand-in for the
//! service: signed in, its choices show under their headings and each typed
//! character asks again, the newest answer only shown; signed out, only this
//! computer's choices, with what a sign-in adds; an error of the service
//! leaves the local choices. A chosen item is a pill; its content is read
//! when the message is sent and the message names the reference and the file,
//! never the content; an item that cannot be read stops the send and keeps
//! the draft and the pills.
//!
//! Swedish Embedded AB implements solutions for giving coding agents the
//! context a person already has, for its clients. If your team needs
//! expertise in terminal interfaces for agent runtimes then you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use futures::future::BoxFuture;
use futures::FutureExt as _;
use sven_frontend::agent::AgentRequest;

use crate::app::attach_picker::PickRow;
use crate::app::attach_service::{AttachService, ServiceChoice, ServiceChoices, ServiceContent};
use crate::app::App;
use crate::ui::input_pane::AttachmentKind;

/// The service as a test wants it: its choices for a text, the content of
/// each item, and every text and reference it was asked for.
#[derive(Default)]
struct StandIn {
    fails: bool,
    contents: HashMap<String, Result<ServiceContent, String>>,
    asked: Mutex<Vec<String>>,
    read: Mutex<Vec<String>>,
}

fn choice(group: &str, title: &str, reference: &str) -> ServiceChoice {
    ServiceChoice {
        group: group.into(),
        title: title.into(),
        detail: format!("{group} item"),
        reference: reference.into(),
    }
}

impl AttachService for StandIn {
    fn choices(&self, typed: String) -> BoxFuture<'static, Result<ServiceChoices, String>> {
        self.asked.lock().unwrap().push(typed.clone());
        let answer = if self.fails {
            Err("the server did not answer".to_string())
        } else {
            let all = [
                choice("Your knowledge", "Pump spec", "entity:e1"),
                choice("Files", "wiring.txt", "version:f1"),
                choice("Conversations", "Pump firmware", "conversation:c1"),
            ];
            Ok(ServiceChoices {
                choices: all
                    .into_iter()
                    .filter(|c| c.title.to_lowercase().contains(&typed.to_lowercase()))
                    .collect(),
                knowledge_away: false,
            })
        };
        async move { answer }.boxed()
    }

    fn content(&self, reference: String) -> BoxFuture<'static, Result<ServiceContent, String>> {
        self.read.lock().unwrap().push(reference.clone());
        let answer = self
            .contents
            .get(&reference)
            .cloned()
            .unwrap_or_else(|| Err(format!("{reference}: that item is not there")));
        async move { answer }.boxed()
    }
}

async fn key(app: &mut App, code: KeyCode) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        .await;
}

async fn write(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c)).await;
    }
}

async fn open_picker(app: &mut App) {
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )))
    .await;
    app.settle_background().await;
}

fn rows(app: &App) -> Vec<PickRow> {
    app.ui.attach.as_ref().expect("the picker is open").rows()
}

/// The text of the next message sent to the agent, past a request for the
/// chat's title; none when nothing was sent.
fn sent(rx: &mut tokio::sync::mpsc::Receiver<AgentRequest>) -> Option<String> {
    loop {
        match rx.try_recv().ok()? {
            AgentRequest::GenerateTitle { .. } => {}
            AgentRequest::Submit { content, .. } => return Some(content),
            AgentRequest::Resubmit {
                new_user_content, ..
            } => return Some(new_user_content),
            other => panic!("unexpected agent request: {other:?}"),
        }
    }
}

/// An app in an empty folder, signed in to `service` (or not).
fn app_with(
    service: Option<Arc<StandIn>>,
) -> (
    App,
    tokio::sync::mpsc::Receiver<AgentRequest>,
    tempfile::TempDir,
) {
    let root = tempfile::tempdir().unwrap();
    let (mut app, rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.attach_service = service.map(|s| s as crate::app::attach_service::SharedAttachService);
    app.screen_text(120, 30);
    app.ui.focus = crate::ui::FocusPane::Input;
    (app, rx, root)
}

/// VER-W23, ATT-2 to ATT-4.
#[tokio::test]
async fn signed_in_the_picker_offers_the_services_choices_as_a_live_search_and_attaches_a_reference(
) {
    let service = Arc::new(StandIn::default());
    let (mut app, _rx, _root) = app_with(Some(Arc::clone(&service)));
    open_picker(&mut app).await;
    assert_eq!(
        rows(&app),
        [
            PickRow::Heading("This computer".into()),
            PickRow::Browse,
            PickRow::Heading("Your knowledge".into()),
            PickRow::Service(0),
            PickRow::Heading("Files".into()),
            PickRow::Service(1),
            PickRow::Heading("Conversations".into()),
            PickRow::Service(2),
        ]
    );
    write(&mut app, "pump").await;
    app.settle_background().await;
    assert_eq!(
        *service.asked.lock().unwrap(),
        ["", "p", "pu", "pum", "pump"],
        "each character asks again"
    );
    let screen = app.screen_text(120, 30);
    assert!(
        screen.contains("Pump spec") && screen.contains("Your knowledge item"),
        "{screen}"
    );
    assert!(
        !screen.contains("wiring.txt"),
        "the newest answer only: {screen}"
    );
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    assert!(app.ui.attach.is_none());
    let pill = &app.input.attachments[0];
    assert_eq!(
        (pill.display_name(), pill.kind.clone()),
        (
            "Pump spec",
            AttachmentKind::Reference {
                reference: "entity:e1".into()
            }
        )
    );
    assert!(
        app.screen_text(120, 30).contains("Pump spec (entity:e1)"),
        "the pill shows above the input"
    );
    key(&mut app, KeyCode::Backspace).await;
    assert!(
        app.input.attachments.is_empty(),
        "Backspace at the start of the input removes it"
    );
}

/// VER-W23: signed out, the picker says what a sign-in adds; an error of
/// the service shows once and leaves the local choices.
#[tokio::test]
async fn signed_out_or_with_the_service_away_the_local_choices_stand() {
    let (mut app, _rx, _root) = app_with(None);
    open_picker(&mut app).await;
    assert_eq!(
        rows(&app),
        [
            PickRow::Heading("This computer".into()),
            PickRow::Browse,
            PickRow::Notice(super::attach_picker::SIGN_IN_ADDS.into())
        ]
    );

    let away = Arc::new(StandIn {
        fails: true,
        ..StandIn::default()
    });
    let (mut app, _rx, _root) = app_with(Some(away));
    open_picker(&mut app).await;
    assert_eq!(
        rows(&app),
        [
            PickRow::Heading("This computer".into()),
            PickRow::Browse,
            PickRow::Notice("the server did not answer".into())
        ]
    );
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert!(
        app.ui.files.is_some(),
        "Browse… still opens the file dialog"
    );
}

/// VER-W24, ATT-5: the content is read when the message is sent; the
/// message names the reference and the file it was read to, never the
/// content; an item that cannot be read stops the send and keeps all.
#[tokio::test]
async fn a_turn_with_a_reference_reads_its_content_and_names_it() {
    let service = Arc::new(StandIn {
        contents: HashMap::from([(
            "entity:e1".to_string(),
            Ok(ServiceContent {
                name: "entity-e1.md".into(),
                bytes: b"The pump starts at 2 bar.".to_vec(),
            }),
        )]),
        ..StandIn::default()
    });
    let (mut app, mut rx, _root) = app_with(Some(Arc::clone(&service)));
    app.input
        .attachments
        .push(crate::ui::input_pane::InputAttachment::reference(
            "Pump spec",
            "entity:e1",
        ));
    write(&mut app, "when does it start?").await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    let content = sent(&mut rx).expect("the message was sent");
    assert!(
        content.starts_with("[Attached: Pump spec (entity:e1), 1 KB, in "),
        "{content}"
    );
    assert!(content.ends_with("when does it start?"), "{content}");
    assert!(
        !content.contains("2 bar"),
        "the message holds the reference, never the content"
    );
    let path = content
        .split(", in ")
        .nth(1)
        .and_then(|rest| rest.split(": read it").next())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "The pump starts at 2 bar."
    );

    app.input
        .attachments
        .push(crate::ui::input_pane::InputAttachment::reference(
            "Gone",
            "entity:gone",
        ));
    write(&mut app, "and this?").await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert_eq!(sent(&mut rx), None, "nothing was sent");
    assert_eq!(app.input.buffer, "and this?", "the draft stays");
    assert_eq!(app.input.attachments.len(), 1, "the pill stays");
    assert!(
        app.screen_text(120, 30).contains("that item is not there"),
        "the reason is said"
    );
}
