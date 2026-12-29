// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A recorded terminal session against a scripted server: the terminal
//! attaches an environment of its own for its session, saying only that it
//! keeps its journal; it starts the session's conversation under the
//! session's id with its origin; the entries it writes reach the server; and
//! as it stops it uploads what is left and lets the environment go.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sven_journal::{Body, Content, Journal, RawEntry, Role, Writer};
use sven_test_support::http::{Request, Response, Server};
use uuid::Uuid;

const ENVIRONMENT: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";

#[derive(Default)]
struct Seen {
    /// `(method, path, head, body)` of each request.
    requests: Vec<(String, String, String, Vec<u8>)>,
    entries: Vec<RawEntry>,
    /// Refuse every journal upload: another run holds the session now.
    failing: bool,
    /// What the command stream sends from its start, as server-sent events.
    commands: String,
}

fn answer(seen: &Mutex<Seen>, request: &Request) -> Response {
    let mut seen = seen.lock().unwrap();
    seen.requests.push((
        request.method.clone(),
        request.path.clone(),
        request.head.clone(),
        request.body.clone(),
    ));
    let path = request.path.split('?').next().unwrap();
    match (request.method.as_str(), path) {
        ("POST", "/api/environment") => {
            Response::new(200).body(json!({"environment_id": ENVIRONMENT}).to_string())
        }
        ("DELETE", "/api/environment") => Response::new(204),
        ("POST", "/api/conversations") => {
            let new: Value = serde_json::from_slice(&request.body).unwrap();
            Response::new(201).body(json!({"id": new["id"], "title": null, "model": null, "created_at": "2026-12-26T00:00:00Z"}).to_string())
        }
        ("GET", "/api/journal") => Response::new(200)
            .body(json!({"head": seen.entries.len(), "entries": seen.entries}).to_string()),
        ("GET", "/api/commands") => Response::new(200)
            .header("content-type", "text/event-stream")
            .body(if request.path.contains("after=0") {
                seen.commands.clone()
            } else {
                String::new()
            }),
        ("POST", "/api/events") => Response::new(204),
        ("POST", "/api/journal") if seen.failing => Response::new(409).body(
            json!({"error": "another run holds it", "code": "environment_superseded"}).to_string(),
        ),
        ("PATCH", p) if p.starts_with("/api/conversations/") => Response::new(200).body("{}"),
        ("POST", "/api/journal") => {
            let batch: Value = serde_json::from_slice(&request.body).unwrap();
            let mut conversation = String::new();
            for entry in batch["entries"].as_array().unwrap() {
                let entry: RawEntry = serde_json::from_value(entry.clone()).unwrap();
                conversation.clone_from(&entry.conversation);
                if entry.seq == seen.entries.len() as u64 + 1 {
                    seen.entries.push(entry);
                }
            }
            let receipt = json!({"conversation": conversation, "head": seen.entries.len(), "accepted": seen.entries.len()});
            Response::new(200).body(json!({"conversations": [receipt]}).to_string())
        }
        _ => Response::new(404),
    }
}

fn said(text: &str) -> Body {
    Body::Message {
        role: Role::User,
        content: Content::Inline { text: text.into() },
        reasoning: None,
        attachments: Vec::new(),
        origin: None,
        by: None,
        files: Vec::new(),
        mentions: Vec::new(),
    }
}

#[tokio::test]
async fn a_recorded_session_is_kept_on_the_server_under_its_own_id() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let held = Arc::clone(&seen);
    let server = Server::start(move |request| answer(&held, request));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("journal");
    let session = Uuid::new_v4();
    let run = Uuid::new_v4();
    let journal =
        Journal::open(&root, &session.to_string(), Writer::host(run.to_string())).unwrap();
    journal.record(said("before the recording")).unwrap();

    let recording = super::Recording::start(super::RecordingStart {
        control_url: &format!("{}/api", server.url()),
        token: "computer-key",
        session,
        directory: dir.path(),
        journal_root: &root,
        journal: journal.clone(),
        run,
        origin: "terminal",
        title: Some("fix the build".into()),
        labels: Vec::new(),
        elsewhere: None,
    })
    .await
    .unwrap();
    journal.record(said("while recorded")).unwrap();
    recording.finish().await;

    let seen = seen.lock().unwrap();
    let (_, _, head, body) = seen
        .requests
        .iter()
        .find(|(m, p, _, _)| m == "POST" && p == "/api/environment")
        .unwrap();
    let attach: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(attach["session"], session.to_string());
    assert_eq!(attach["run"], run.to_string());
    assert!(
        head.to_lowercase()
            .contains("x-sven-capabilities: journal\r\n"),
        "only the journal is offered: {head}"
    );
    let (_, _, _, body) = seen
        .requests
        .iter()
        .find(|(m, p, _, _)| m == "POST" && p.starts_with("/api/conversations"))
        .unwrap();
    let new: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(new["id"], session.to_string());
    assert_eq!(new["origin"], "terminal");
    let texts: Vec<&str> = seen
        .entries
        .iter()
        .filter_map(|e| e.body["content"]["text"].as_str())
        .collect();
    assert_eq!(texts, ["before the recording", "while recorded"]);
    assert!(seen
        .requests
        .iter()
        .any(|(m, p, _, _)| m == "DELETE" && p.starts_with("/api/environment")));
}

async fn shared(failing: bool) -> (Result<(), anyhow::Error>, Arc<Mutex<Seen>>, Uuid) {
    let seen = Arc::new(Mutex::new(Seen {
        failing,
        ..Seen::default()
    }));
    let held = Arc::clone(&seen);
    let server = Server::start(move |request| answer(&held, request));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("journal");
    let session = Uuid::new_v4();
    let run = Uuid::new_v4();
    let journal =
        Journal::open(&root, &session.to_string(), Writer::host(run.to_string())).unwrap();
    journal.record(said("the whole history")).unwrap();
    let recording = super::Recording::start(super::RecordingStart {
        control_url: &format!("{}/api", server.url()),
        token: "computer-key",
        session,
        directory: dir.path(),
        journal_root: &root,
        journal,
        run,
        origin: "imported",
        title: None,
        labels: Vec::new(),
        elsewhere: None,
    })
    .await
    .unwrap();
    (recording.finish_import().await, seen, session)
}

/// A local session shared after it started shows only once every entry is
/// stored: the server is told then, and not before.
#[tokio::test]
async fn a_shared_session_shows_once_its_whole_journal_is_stored() {
    let (result, seen, session) = shared(false).await;

    result.unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.entries.len(), 1);
    let (_, _, _, body) = seen
        .requests
        .iter()
        .find(|(m, _, _, _)| m == "PATCH")
        .expect("the import is said to be complete");
    assert_eq!(
        serde_json::from_slice::<Value>(body).unwrap(),
        json!({"imported": true})
    );
    let (_, path, _, _) = seen
        .requests
        .iter()
        .find(|(m, _, _, _)| m == "PATCH")
        .unwrap();
    assert!(path.starts_with(&format!("/api/conversations/{session}")));
}

/// An upload that does not finish leaves the conversation hidden: the
/// server is never told it is complete, and sharing again continues.
#[tokio::test]
async fn a_shared_session_whose_upload_fails_stays_hidden() {
    let (result, seen, _) = shared(true).await;

    assert!(result.is_err());
    assert!(!seen
        .lock()
        .unwrap()
        .requests
        .iter()
        .any(|(m, _, _, _)| m == "PATCH"));
}

/// A fact the server decided for the session (a person's message recorded
/// elsewhere) is taken from the command stream into the journal as it was
/// written, and the server is told how far the stream was taken.
#[tokio::test]
async fn the_servers_facts_for_the_session_reach_the_journal() {
    let session = Uuid::new_v4();
    let fact = json!({"seq": 7, "command": {"type": "journal_append", "session_id": session, "entries": [
        {"thread": "main", "at_ms": 1_766_000_000_000_u64, "writer": {"kind": "server", "id": "site"},
         "body": {"kind": "message", "role": "user", "content": {"form": "inline", "text": "typed in the browser"}}}]}});
    let seen = Arc::new(Mutex::new(Seen {
        commands: format!("data: {fact}\n\n"),
        ..Seen::default()
    }));
    let held = Arc::clone(&seen);
    let server = Server::start(move |request| answer(&held, request));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("journal");
    let run = Uuid::new_v4();
    let journal =
        Journal::open(&root, &session.to_string(), Writer::host(run.to_string())).unwrap();
    let recording = super::Recording::start(super::RecordingStart {
        control_url: &format!("{}/api", server.url()),
        token: "computer-key",
        session,
        directory: dir.path(),
        journal_root: &root,
        journal: journal.clone(),
        run,
        origin: "terminal",
        title: None,
        labels: Vec::new(),
        elsewhere: None,
    })
    .await
    .unwrap();

    // Waits for each outcome, however slow the machine.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while journal.raw_entries().unwrap().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the fact never reached the journal"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let acked = || {
        seen.lock().unwrap().requests.iter().any(|(m, p, _, body)| {
            m == "POST"
                && p.starts_with("/api/events")
                && serde_json::from_slice::<Value>(body).is_ok_and(|b| b["acked_through"] == 7)
        })
    };
    while !acked() {
        assert!(
            std::time::Instant::now() < deadline,
            "the stream was never acknowledged"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    recording.finish().await;

    let entries = journal.raw_entries().unwrap();
    assert_eq!(entries[0].writer, Writer::server("site"));
    assert_eq!(entries[0].body["content"]["text"], "typed in the browser");
    assert_eq!(
        seen.lock().unwrap().entries.len(),
        1,
        "the fact is uploaded as one of the session's entries"
    );
}

/// SL-SPEC-004 TUI-28: a person's message, decision or answer for the
/// recorded session on another surface is the terminal's to carry out; one
/// for another session, or another command, is not.
#[test]
fn what_a_person_does_elsewhere_for_the_session_goes_to_the_terminal() {
    use super::{from_elsewhere, Elsewhere};
    use sven_control::ControlCommand;
    let session = Uuid::new_v4();
    let input = |session_id| ControlCommand::SendInput {
        invoke: None,
        session_id,
        text: "and the tests?".into(),
        answer_id: None,
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: true,
        author: Some("Ana".into()),
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        traceparent: None,
        tracestate: None,
    };
    assert_eq!(
        from_elsewhere(&input(session), session),
        Some(Elsewhere::Message {
            session,
            text: "and the tests?".into(),
            author: Some("Ana".into())
        })
    );
    assert_eq!(
        from_elsewhere(
            &ControlCommand::DenyTool {
                session_id: session,
                call_id: "a1".into(),
                reason: None
            },
            session
        ),
        Some(Elsewhere::Decision {
            session,
            call_id: "a1".into(),
            approved: false
        })
    );
    assert_eq!(
        from_elsewhere(&input(Uuid::new_v4()), session),
        None,
        "another session's"
    );
    assert_eq!(
        from_elsewhere(&ControlCommand::ListSlashCommands, session),
        None,
        "not a person's action"
    );
}
