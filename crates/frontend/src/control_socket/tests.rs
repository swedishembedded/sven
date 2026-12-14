// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a session serves the control protocol on a socket only its user
//! reaches, names itself first, replays and streams its conversation, takes
//! a person's messages, refuses what it does not offer, and a client that
//! loses its connection reaches the same session again or says why not.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use sven_control::{ControlCommand, ControlEvent, HistoryRole};
use sven_vocab::{AgentMode, SessionEvent};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use uuid::Uuid;

use super::client::reattach;
use super::*;

fn session(id: Uuid) -> ServedSession {
    ServedSession {
        id,
        mode: AgentMode::Agent,
        working_dir: Some("/work".into()),
    }
}

fn input(session_id: Uuid, text: &str, steer: bool) -> ControlCommand {
    serde_json::from_value(serde_json::json!({
        "type": "send_input", "session_id": session_id, "text": text, "steer": steer
    }))
    .unwrap()
}

/// The next event that is not the session's state or a dropped-events note.
async fn next_event(client: &mut ControlClient) -> ControlEvent {
    loop {
        let (_, event) = tokio::time::timeout(Duration::from_secs(5), client.next())
            .await
            .expect("an event in time")
            .expect("a readable line")
            .expect("the connection is open");
        if !matches!(event, ControlEvent::SessionState { .. }) {
            return event;
        }
    }
}

async fn attached(path: &Path, id: Uuid) -> ControlClient {
    let mut client = ControlClient::connect(path).await.expect("connects");
    client
        .send(&ControlCommand::Attach { session_id: id })
        .await
        .unwrap();
    client
}

#[tokio::test]
async fn the_socket_is_private_and_names_its_session_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let id = Uuid::new_v4();
    let server = ControlServer::bind(&path, session(id)).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    let client = ControlClient::connect(&path).await.unwrap();
    assert_eq!(client.session_id(), id);
    assert_eq!(client.session().working_dir.as_deref(), Some("/work"));

    // A second session cannot take the path of a live one.
    assert!(ControlServer::bind(&path, session(Uuid::new_v4())).is_err());
    drop(client);
    drop(server);
    assert!(!path.exists(), "the socket is removed with its server");
}

#[tokio::test]
async fn a_line_that_is_not_the_protocol_is_refused_and_closes_the_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let _server = ControlServer::bind(&path, session(Uuid::new_v4())).unwrap();
    let stream = tokio::net::UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    lines
        .next_line()
        .await
        .unwrap()
        .expect("the session names itself");

    write.write_all(b"GET / HTTP/1.1\n").await.unwrap();
    let refusal = lines.next_line().await.unwrap().unwrap();
    let refusal: ControlEvent = serde_json::from_str(&refusal).unwrap();
    assert!(
        matches!(refusal, ControlEvent::NodeError { code: REFUSED, .. }),
        "{refusal:?}"
    );
    assert!(lines.next_line().await.unwrap().is_none(), "closed");
}

#[tokio::test]
async fn an_attached_client_gets_the_history_then_live_events_and_its_messages_reach_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let id = Uuid::new_v4();
    let mut server = ControlServer::bind(&path, session(id)).unwrap();
    server.turn_started("fix the build");
    server.publish(&SessionEvent::TextComplete("Looking.".into()));
    server.publish(&SessionEvent::ReplyFiled(sven_vocab::SampledReply {
        text: "Looking.".into(),
        reasoning: String::new(),
        calls: Vec::new(),
        sampled: None,
        finish: sven_vocab::ReplyFinish::Stop,
    }));

    let mut person = attached(&path, id).await;
    let ControlEvent::History { entries, .. } = next_event(&mut person).await else {
        panic!("history first");
    };
    let turns: Vec<_> = entries.iter().map(|e| (e.role, e.text.as_str())).collect();
    assert_eq!(
        turns,
        [
            (HistoryRole::User, "fix the build"),
            (HistoryRole::Assistant, "Looking.")
        ]
    );
    let mut watcher = attached(&path, id).await;
    next_event(&mut watcher).await;

    server.publish(&SessionEvent::TextDelta("still".into()));
    for client in [&mut person, &mut watcher] {
        assert!(matches!(
            next_event(client).await,
            ControlEvent::Session {
                event: SessionEvent::TextDelta(_),
                ..
            }
        ));
    }

    // While the turn runs, a message is taken only to steer it.
    person.send(&input(id, "use main", false)).await.unwrap();
    assert!(matches!(
        next_event(&mut person).await,
        ControlEvent::NodeError { code: CONFLICT, .. }
    ));
    watcher.send(&input(id, "use main", true)).await.unwrap();
    let taken = tokio::time::timeout(Duration::from_secs(5), server.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((taken.text.as_str(), taken.steer), ("use main", true));

    // Another session's id, and a command this socket does not offer.
    person
        .send(&input(Uuid::new_v4(), "hello", true))
        .await
        .unwrap();
    assert!(matches!(
        next_event(&mut person).await,
        ControlEvent::NodeError {
            code: NOT_FOUND,
            ..
        }
    ));
    person
        .send(&ControlCommand::ReadWorkspace {
            request_id: "r".into(),
            read: sven_control::WorkspaceRead::File {
                path: "secret".into(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        next_event(&mut person).await,
        ControlEvent::NodeError { code: REFUSED, .. }
    ));

    // Once the session takes no more input, a message is refused.
    server.publish(&SessionEvent::TurnComplete);
    assert!(server.close_if_idle());
    person.send(&input(id, "one more", true)).await.unwrap();
    loop {
        match next_event(&mut person).await {
            ControlEvent::NodeError { code, .. } => {
                assert_eq!(code, CONFLICT);
                break;
            }
            ControlEvent::Session { .. } => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn closing_waits_for_a_message_that_was_taken() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let id = Uuid::new_v4();
    let mut server = ControlServer::bind(&path, session(id)).unwrap();
    let mut person = attached(&path, id).await;
    next_event(&mut person).await;
    person
        .send(&input(id, "and the docs", false))
        .await
        .unwrap();
    // A connection's commands are answered in order: once the session list
    // is back, the message was taken.
    person.send(&ControlCommand::ListSessions).await.unwrap();
    assert!(matches!(
        next_event(&mut person).await,
        ControlEvent::SessionList { .. }
    ));

    assert!(!server.close_if_idle(), "closed with a message waiting");
    assert_eq!(server.try_recv().unwrap().text, "and the docs");
    assert!(server.close_if_idle());
}

#[tokio::test]
async fn a_dropped_client_reaches_the_same_session_again_or_says_why_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let id = Uuid::new_v4();
    let server = ControlServer::bind(&path, session(id)).unwrap();

    match reattach(&path, id, Duration::from_secs(2)).await {
        Reattach::Same(client) => assert_eq!(client.session_id(), id),
        Reattach::Lost(why) => panic!("{why}"),
    }

    drop(server);
    let other = ControlServer::bind(&path, session(Uuid::new_v4())).unwrap();
    match reattach(&path, id, Duration::from_secs(2)).await {
        Reattach::Lost(why) => {
            assert!(
                !why.ended && why.reason.contains("another session"),
                "{why}"
            );
        }
        Reattach::Same(_) => panic!("reached another session as this one"),
    }

    drop(other);
    match reattach(&path, id, Duration::from_secs(2)).await {
        Reattach::Lost(why) => assert!(why.ended && why.reason.contains("gone"), "{why}"),
        Reattach::Same(_) => panic!("reached a session that ended"),
    }
}
