// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.

//! Spec: a host that says `journal` keeps each conversation's journal with
//! its server. It reads the server's entries before it numbers a
//! conversation, appends the server's facts as written, never records a
//! relayed person's message a second time, uploads a turn's entries before
//! it reports the turn ended, and handles each refusal of the server's
//! receipt so that both end with the same entries. The server here keeps
//! the rules a server that stores journals keeps (one sequencer, only the
//! next number, only facts it decided), with nothing of a real one.

use super::*;
use std::sync::Mutex;

use serde_json::{json, Value};
use sven_journal::{Fact, RawEntry};
use sven_test_support::http::{Request, Response, Server};

/// A server's journal of one conversation, and the facts it sent the host
/// that are not stored yet.
#[derive(Default)]
struct Stored {
    entries: Vec<RawEntry>,
    outbox: Vec<Fact>,
    /// The next journal uploads to refuse with a 500, as a server that is
    /// briefly away does.
    failing: usize,
    /// The payloads stored, by digest, in the order they came.
    payloads: Vec<(String, Vec<u8>)>,
    /// What came, in order: `payload` or `batch`.
    arrivals: Vec<&'static str>,
}

fn query<'a>(request: &'a Request, key: &str) -> Option<&'a str> {
    request
        .path
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
}

/// Answers the journal reads and uploads as a server that stores journals
/// does, and every other request (the events) with 204.
fn answer(stored: &Mutex<Stored>, request: &Request) -> Response {
    let mut stored = stored.lock().unwrap();
    if !request.path.starts_with("/api/journal") {
        return Response::new(204);
    }
    if let Some(rest) = request.path.strip_prefix("/api/journal/payloads/") {
        let digest = rest.split('?').next().unwrap().to_string();
        stored.payloads.push((digest, request.body.clone()));
        stored.arrivals.push("payload");
        return Response::new(201).body("{}");
    }
    if request.method == "GET" {
        let after: u64 = query(request, "after").unwrap().parse().unwrap();
        let entries: Vec<&RawEntry> = stored.entries.iter().filter(|e| e.seq > after).collect();
        let page = json!({"head": stored.entries.len(), "entries": entries});
        return Response::new(200).body(page.to_string());
    }
    if stored.failing > 0 {
        stored.failing -= 1;
        return Response::new(500);
    }
    stored.arrivals.push("batch");
    let batch: Value = serde_json::from_slice(&request.body).unwrap();
    let mut receipt = json!({"conversation": "", "head": 0, "accepted": 0});
    let mut accepted = 0;
    for entry in batch["entries"].as_array().unwrap() {
        let entry: RawEntry = serde_json::from_value(entry.clone()).unwrap();
        receipt["conversation"] = json!(entry.conversation);
        let head = stored.entries.len() as u64;
        let refuse = |reason: &str| json!({"seq": entry.seq, "reason": reason});
        if entry.seq <= head {
            if stored.entries[entry.seq as usize - 1].same_fact(&entry) {
                continue;
            }
            receipt["refused"] = refuse("conflict");
            break;
        }
        if entry.seq > head + 1 {
            receipt["refused"] = refuse("gap");
            break;
        }
        if entry.writer.kind == sven_journal::WriterKind::Server {
            let decided = stored.outbox.first().is_some_and(|fact| {
                fact.writer == entry.writer
                    && fact.thread == entry.thread
                    && fact.body == entry.body
            });
            if !decided {
                receipt["refused"] = refuse("not_decided");
                break;
            }
            stored.outbox.remove(0);
        }
        accepted += 1;
        stored.entries.push(RawEntry {
            answer_id: None,
            ..entry
        });
    }
    receipt["head"] = json!(stored.entries.len());
    receipt["accepted"] = json!(accepted);
    Response::new(200).body(json!({"conversations": [receipt]}).to_string())
}

fn serving(stored: Stored) -> (Server, Arc<Mutex<Stored>>) {
    let stored = Arc::new(Mutex::new(stored));
    let held = Arc::clone(&stored);
    (Server::start(move |request| answer(&held, request)), stored)
}

fn entry(conversation: Uuid, seq: u64, writer: sven_journal::Writer, body: Value) -> RawEntry {
    RawEntry {
        conversation: conversation.to_string(),
        thread: "main".into(),
        seq,
        writer,
        at_ms: seq,
        answer_id: None,
        body,
    }
}

fn said(text: &str) -> Value {
    json!({"kind": "message", "role": "assistant", "content": {"form": "inline", "text": text}})
}

/// What both sides hold, compared as the server compares entries.
fn facts(entries: &[RawEntry]) -> Vec<(u64, String, Value)> {
    entries
        .iter()
        .map(|e| (e.seq, format!("{:?}", e.writer.kind), e.body.clone()))
        .collect()
}

#[tokio::test]
async fn a_turns_entries_reach_the_server_before_its_end_and_a_relayed_message_is_recorded_once() {
    let dir = tempfile::tempdir().unwrap();
    let (server, stored) = serving(Stored::default());
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let script = dir.path().join("responses.yaml");
    std::fs::write(
        &script,
        "responses:\n  - match_type: contains\n    pattern: \"fix it\"\n    reply: \"fixed\"\n",
    )
    .unwrap();
    let journals = Arc::new(super::journals::Journals::new(
        dir.path().join("kept").join("journal"),
        client.clone(),
        Uuid::new_v4(),
    ));
    let (uploads, upload_rx) = mpsc::channel(UPLOAD_QUEUE);
    let telemetry = upload::Telemetry {
        client: sven_control::presence::ClientKind::Machine,
        process: None,
    };
    let uploader = tokio::spawn(upload::upload_loop(
        client.clone(),
        upload_rx,
        Uuid::new_v4(),
        telemetry,
        Some(Arc::clone(&journals)),
    ));
    let (asks, _asked) = mpsc::channel(8);
    let context = Arc::new(SessionContext {
        catalog: Default::default(),
        config: Arc::new(mock_config()),
        working_dir: dir.path().to_path_buf(),
        hosted: false,
        shared_workdir: false,
        share_reach: ShareReach::WorkingDirectory,
        openai_base_url: String::new(),
        token: String::new(),
        client,
        uploads,
        sessions: SessionStore::new(dir.path().join("kept")),
        asks,
        mcp_tools_wait_ms: 0,
        environment: Arc::default(),
        questions: Arc::default(),
        terminals: Arc::default(),
        previews: Arc::default(),
        subagent_slots: Arc::default(),
        document_budget: Arc::default(),
        memory_stores: Default::default(),
        served_skills: None,
        journals,
        loop_revisions: Arc::default(),
    });
    let conversation = Uuid::new_v4();
    let mut actor = SessionActor::new(conversation, context, Arc::default());
    let model = ModelConfig {
        provider: "mock".into(),
        name: "mock-model".into(),
        mock_responses_file: Some(script.to_string_lossy().into_owned()),
        ..ModelConfig::default()
    };
    actor.model = Some(model.name.clone());
    actor.scripted_model = Some(model);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    // The server stores the person's message as its own fact and relays it
    // twice: as the fact, and as the input to answer.
    let person = Fact {
        thread: "main".into(),
        writer: sven_journal::Writer::server("site"),
        at_ms: 7,
        body: json!({"kind": "message", "role": "user", "content": {"form": "inline", "text": "fix it"}}),
    };
    stored.lock().unwrap().outbox.push(person.clone());
    commands
        .send(SessionCommand::JournalAppend(vec![person]))
        .await
        .unwrap();
    commands.send(typed("fix it", "a", false)).await.unwrap();

    // Wait for the outcome: the events upload that ends answer `a`.
    let ends_a = |r: &Request| {
        r.path.starts_with("/api/events")
            && r.body_text().contains(r#""event":"TurnComplete""#)
            && r.body_text().contains(r#""answer_id":"a""#)
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let requests = loop {
        let requests = server.requests();
        if requests.iter().any(ends_a) {
            break requests;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "answer a never ended: {requests:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    task.abort();
    uploader.abort();

    let ended_at = requests.iter().position(ends_a).unwrap();
    let reply_at = requests
        .iter()
        .position(|r| {
            r.path.starts_with("/api/journal")
                && r.method == "POST"
                && r.body_text().contains("fixed")
        })
        .expect("the reply was uploaded");
    assert!(
        reply_at < ended_at,
        "the journal went before the turn's end"
    );
    let held = stored.lock().unwrap().entries.clone();
    let users: Vec<&RawEntry> = held
        .iter()
        .filter(|e| e.body["kind"] == "message" && e.body["role"] == "user")
        .collect();
    assert_eq!(users.len(), 1, "the person's message once: {held:?}");
    assert_eq!(users[0].writer, sven_journal::Writer::server("site"));
    assert_eq!(held[0].seq, 1, "the server's fact is the first entry");
    let local = sven_journal::read_raw(
        &dir.path().join("kept").join("journal"),
        &conversation.to_string(),
    )
    .unwrap();
    let reply = local
        .iter()
        .find(|e| e.body["role"] == "assistant")
        .expect("the reply is recorded");
    assert_eq!(reply.answer_id.as_deref(), Some("a"), "it names its answer");
    let asked_with = local
        .iter()
        .find(|e| e.body["kind"] == "request_context")
        .expect("what the model was sent with is recorded");
    assert_eq!(asked_with.seq, reply.seq + 1, "after the reply it is about");
    assert_ne!(asked_with.body["system"], json!([]));
    assert_eq!(
        facts(&held),
        facts(&local),
        "the server holds what the host holds"
    );
}

/// A server shows a turn from its journal, so an entry must not wait for the
/// turn's end: a finished call beside a long one would show as running.
#[tokio::test]
async fn an_entry_reaches_the_server_as_it_is_written_with_no_event_to_send_it() {
    let dir = tempfile::tempdir().unwrap();
    let (server, stored) = serving(Stored::default());
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let journals = Arc::new(super::journals::Journals::new(
        dir.path().to_path_buf(),
        client.clone(),
        Uuid::new_v4(),
    ));
    let (uploads, upload_rx) = mpsc::channel(UPLOAD_QUEUE);
    let telemetry = upload::Telemetry {
        client: sven_control::presence::ClientKind::Machine,
        process: None,
    };
    let uploader = tokio::spawn(upload::upload_loop(
        client,
        upload_rx,
        Uuid::new_v4(),
        telemetry,
        Some(Arc::clone(&journals)),
    ));
    let conversation = Uuid::new_v4();
    let journal = journals.open(conversation).await.unwrap();
    super::journaling::announce_appends(&journal, uploads.clone(), conversation);

    // Only the entry: the turn goes on, and says nothing.
    let finished = sven_vocab::SessionEvent::ToolCallFinished {
        call_id: "c1".into(),
        tool_name: "shell".into(),
        output: "done".into(),
        is_error: false,
        artifacts: Vec::new(),
        images: Vec::new(),
    };
    tokio::task::spawn_blocking(move || journal.record_event(&finished).map(drop))
        .await
        .unwrap()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(entry) = stored.lock().unwrap().entries.first() {
            assert_eq!(entry.body["kind"], "tool_result");
            assert_eq!(entry.body["call_id"], "c1");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the result never reached the server"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    uploader.abort();
}

#[tokio::test]
async fn each_refusal_is_handled_until_the_server_holds_what_the_host_holds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("journal");
    let id = Uuid::new_v4();
    let host = sven_journal::Writer::host("run-0");
    // Recorded while the server numbered the conversation itself: the
    // host's second entry, and a server fact the server never sent.
    let journal = sven_journal::Journal::open(&root, &id.to_string(), host.clone()).unwrap();
    journal
        .adopt(&[entry(id, 1, host.clone(), said("shared"))])
        .unwrap();
    journal
        .adopt(&[
            entry(id, 2, host.clone(), said("only here")),
            entry(
                id,
                3,
                sven_journal::Writer::server("site"),
                said("undecided"),
            ),
        ])
        .unwrap();
    drop(journal);
    let (server, stored) = serving(Stored {
        entries: vec![
            entry(id, 1, host.clone(), said("shared")),
            entry(
                id,
                2,
                sven_journal::Writer::server("site"),
                said("meanwhile"),
            ),
        ],
        outbox: Vec::new(),
        failing: 1,
        ..Stored::default()
    });
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let journals = super::journals::Journals::new(root.clone(), client, Uuid::new_v4());

    journals
        .sync_all([id], Duration::from_secs(60))
        .await
        .unwrap();

    let held = stored.lock().unwrap().entries.clone();
    let local = sven_journal::read_raw(&root, &id.to_string()).unwrap();
    assert_eq!(facts(&held), facts(&local));
    let texts: Vec<&str> = held
        .iter()
        .map(|e| e.body["content"]["text"].as_str().unwrap_or("(flag)"))
        .collect();
    assert_eq!(
        texts,
        ["shared", "meanwhile", "only here", "(flag)", "(flag)"],
        "the server's entries kept, the host's own after them, the fact it never sent left out"
    );
    assert!(journals.pending().is_empty(), "nothing is left to send");
}

/// N-1: a server of the previous release has no journal endpoint (a bare
/// 404). The upload ends for the run, nothing is retried against it, and
/// the journal stays whole on the machine.
#[tokio::test]
async fn a_server_without_journals_ends_the_upload_for_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("journal");
    let id = Uuid::new_v4();
    let host = sven_journal::Writer::host("run-0");
    let journal = sven_journal::Journal::open(&root, &id.to_string(), host.clone()).unwrap();
    journal
        .record(sven_journal::Body::message(sven_journal::Role::User, "hi"))
        .unwrap();
    drop(journal);
    let server = Server::start(|_| Response::new(404));
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let journals = super::journals::Journals::new(root.clone(), client, Uuid::new_v4());

    journals
        .sync_all([id], Duration::from_secs(60))
        .await
        .unwrap();
    journals
        .sync_all([id], Duration::from_secs(60))
        .await
        .unwrap();

    assert_eq!(
        server.requests().len(),
        1,
        "asked once, then never again this run"
    );
    assert!(journals.pending().is_empty());
    assert_eq!(
        sven_journal::read_raw(&root, &id.to_string())
            .unwrap()
            .len(),
        1
    );
}

/// Content kept apart from an entry reaches the server before the entry
/// that names it, so the server can read every entry it stores; a journal
/// the process already holds open (a terminal's own) is uploaded from as it
/// is.
#[tokio::test]
async fn stored_content_goes_before_the_entry_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let (server, stored) = serving(Stored::default());
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let root = dir.path().join("journal");
    let conversation = Uuid::new_v4();
    let run = Uuid::new_v4();
    let journal = sven_journal::Journal::open(
        &root,
        &conversation.to_string(),
        sven_journal::Writer::host(run.to_string()),
    )
    .unwrap();
    let long = "y".repeat(sven_journal::INLINE_LIMIT + 1);
    journal
        .record(sven_journal::Body::Message {
            role: sven_journal::Role::Assistant,
            content: sven_journal::Content::Inline { text: long.clone() },
            reasoning: None,
            attachments: Vec::new(),
            origin: None,
            by: None,
            files: Vec::new(),
            mentions: Vec::new(),
        })
        .unwrap();
    let journals = super::journals::Journals::new(root, client, run);

    journals.open_with(conversation, journal).await;
    journals
        .sync_all([conversation], std::time::Duration::from_secs(30))
        .await
        .unwrap();

    let stored = stored.lock().unwrap();
    assert_eq!(stored.arrivals, ["payload", "batch"]);
    assert_eq!(stored.payloads.len(), 1);
    assert_eq!(stored.payloads[0].1, long.as_bytes());
    assert_eq!(stored.entries.len(), 1);
    assert_eq!(
        stored.entries[0].body["content"]["digest"],
        stored.payloads[0].0
    );
}
