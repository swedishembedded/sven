// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for keeping complete, verifiable
// records of agent runs, for its clients. If your team needs expertise in
// auditable agent execution then you can procure our services by sending an
// email to info@swedishembedded.com.

//! Spec: at a run's end and at a pause the host stores the run's trajectory
//! and audit log with the server as payloads of the conversation's journal,
//! and the `run_ended` entry names each by digest; a record the server did
//! not store is not named, and the journal flags why. The server here only
//! stores payloads by digest, with nothing of a real one.

use super::*;

use std::sync::Mutex;

use sha2::{Digest, Sha256};
use sven_journal::{DiagnosticKind, RunRecord};
use sven_test_support::http::{Request, Response, Server};

/// The payloads a server stored, by digest, with the conversation each
/// request named.
type Stored = Arc<Mutex<Vec<(String, String, Vec<u8>)>>>;

/// A server that stores every payload with `status` 200, or refuses each
/// with `status`; every other request is answered 204.
fn serving(status: u16) -> (Server, Stored) {
    let stored: Stored = Arc::default();
    let kept = Arc::clone(&stored);
    let server = Server::start(move |request: &Request| {
        let Some(rest) = request.path.strip_prefix("/api/journal/payloads/") else {
            return Response::new(204);
        };
        assert_eq!(request.method, "PUT");
        let (digest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let conversation = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("conversation="))
            .unwrap_or_default();
        if status == 200 {
            kept.lock().unwrap().push((
                digest.to_string(),
                conversation.to_string(),
                request.body.clone(),
            ));
        }
        Response::new(status)
    });
    (server, stored)
}

/// A scripted session whose journal payloads go to `server`.
async fn served_session(
    dir: &std::path::Path,
    server: &Server,
) -> (SessionActor, mpsc::Receiver<Upload>) {
    let (mut actor, sent, _asked) = scripted_session(dir, REPLIES).await;
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let context = Arc::get_mut(&mut actor.context).expect("the session's own context");
    context.journals = Arc::new(super::journals::Journals::new(
        context.sessions.journal_root(),
        client.clone(),
        Uuid::new_v4(),
    ));
    context.client = client;
    (actor, sent)
}

/// Each `run_ended` in the journal, as (conclusion, trajectory, audit).
fn ends(
    entries: &[sven_journal::Entry],
) -> Vec<(RunConclusion, Option<RunRecord>, Option<RunRecord>)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::RunEnded {
                conclusion,
                trajectory,
                audit,
                ..
            } => Some((*conclusion, trajectory.clone(), audit.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_paused_and_an_ended_run_name_the_records_the_server_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (server, stored) = serving(200);
    let (actor, _sent) = served_session(dir.path(), &server).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(start(id, "r1", SLOW, digest(SLOW)))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| {
        e.iter()
            .any(|e| matches!(&e.body, Body::StepStarted { primitive, .. } if primitive == "gate"))
    })
    .await;
    let run = outcomes(&entries)[0].2.clone().unwrap().run;
    let on_run = LoopState {
        run,
        ..LoopState::default()
    };
    commands
        .send(command(id, "r2", on_run.clone(), LoopAction::Pause))
        .await
        .unwrap();
    journal_until(&root, id, |e| outcomes(e).len() == 2).await;
    // The gate is the run's work in progress: it pauses once that rests.
    std::fs::write(dir.path().join("open"), "").unwrap();
    journal_until(&root, id, |e| !ended(e).is_empty()).await;
    commands
        .send(command(id, "r3", on_run, LoopAction::Resume))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| ended(e).len() == 2).await;
    task.abort();

    let ends = ends(&entries);
    let conclusions: Vec<RunConclusion> = ends.iter().map(|(c, _, _)| *c).collect();
    assert_eq!(
        conclusions,
        [RunConclusion::Stopped, RunConclusion::Completed]
    );
    let stored = stored.lock().unwrap().clone();
    for (_, trajectory, audit) in &ends {
        for record in [trajectory, audit] {
            let record = record.as_ref().expect("each end names both records");
            assert_eq!(record.cut, None, "small records are whole");
            let (_, conversation, bytes) = stored
                .iter()
                .find(|(digest, _, _)| *digest == record.digest)
                .expect("stored before the entry that names it");
            assert_eq!(*conversation, id.to_string());
            assert_eq!(format!("{:x}", Sha256::digest(bytes)), record.digest);
            assert_eq!(bytes.len() as u64, record.bytes);
        }
        let (_, _, trajectory) = stored
            .iter()
            .find(|(digest, _, _)| Some(digest) == trajectory.as_ref().map(|r| &r.digest))
            .unwrap();
        let trajectory: serde_json::Value = serde_json::from_slice(trajectory).unwrap();
        assert!(trajectory.get("steps").is_some(), "an ATIF trajectory");
    }
}

#[tokio::test]
async fn a_record_the_server_did_not_store_is_not_named_and_the_journal_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (server, _stored) = serving(500);
    let (actor, _sent) = served_session(dir.path(), &server).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(start(id, "r1", GREET, digest(GREET)))
        .await
        .unwrap();
    let flagged = |e: &[sven_journal::Entry]| {
        e.iter()
            .filter(|e| {
                matches!(&e.body, Body::DiagnosticFlag { flag: DiagnosticKind::Error, detail, .. }
                    if detail.contains("not kept by the server"))
            })
            .count()
    };
    let entries = journal_until(&root, id, |e| flagged(e) == 2).await;
    task.abort();

    let (end_at, end) = entries
        .iter()
        .enumerate()
        .find(|(_, e)| matches!(e.body, Body::RunEnded { .. }))
        .expect("the run ended");
    assert_eq!(
        ends(&entries),
        [(RunConclusion::Completed, None, None)],
        "nothing the server lacks is named"
    );
    for flag in &entries[end_at + 1..end_at + 3] {
        let Body::DiagnosticFlag { refs, .. } = &flag.body else {
            panic!("the flags follow the end: {:?}", flag.body.kind());
        };
        assert_eq!(refs, &[end.id()], "each names the end it is about");
    }
}
