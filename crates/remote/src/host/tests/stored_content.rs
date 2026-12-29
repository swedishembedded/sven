// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for complete agent records, however
// long the work they hold, for its clients. If your team needs expertise in
// resumable replication of large records then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec: every content a journal keeps by digest (a long text, an image, a
//! run's record) reaches the server whole, whatever its size: at most
//! `PAYLOAD_LIMIT` bytes in one request, a longer one in parts the server
//! puts together under the digest of the whole. What was not sent (the server
//! was away, or the conversation is from a release that never sent it) is
//! sent later; nothing is cut.

use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};
use sven_control::remote::PAYLOAD_LIMIT;
use sven_journal::{Body, Content, Role, Writer};
use sven_test_support::http::{Request, Response, Server};

/// A server that keeps payloads: whole ones, and those still arriving.
#[derive(Default)]
struct Payloads {
    whole: BTreeMap<String, Vec<u8>>,
    arriving: BTreeMap<String, Vec<u8>>,
    /// The next payload requests to answer 503.
    failing: usize,
    /// Drop what arrived of a payload once, after its first part.
    forget_once: bool,
    /// A server of the release before parts: that route is a bare 404.
    no_parts: bool,
    /// The most bytes one request carried.
    largest: usize,
}

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn answer(held: &Mutex<Payloads>, request: &Request) -> Response {
    let mut held = held.lock().unwrap();
    let path = request.path.split('?').next().unwrap_or_default();
    let Some(rest) = path.strip_prefix("/api/journal/payloads/") else {
        // Every entry is known already: the journal's own upload is
        // `journal_upload`'s subject.
        return Response::new(204);
    };
    assert_eq!(request.method, "PUT");
    if held.failing > 0 {
        held.failing -= 1;
        return Response::new(503);
    }
    held.largest = held.largest.max(request.body.len());
    let Some((digest, offset)) = rest.split_once("/parts/") else {
        assert_eq!(hex(&request.body), rest, "the bytes the digest names");
        held.whole.insert(rest.to_string(), request.body.clone());
        return Response::new(201);
    };
    if held.no_parts {
        return Response::new(404);
    }
    let total: usize = request
        .path
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("total="))
        .unwrap()
        .parse()
        .unwrap();
    if held.whole.contains_key(digest) {
        return Response::new(200).body(format!(r#"{{"received":{total}}}"#));
    }
    let forget = held.forget_once && offset != "0";
    if forget {
        held.forget_once = false;
        held.arriving.remove(digest);
    }
    let arrived = held.arriving.entry(digest.to_string()).or_default();
    if offset.parse::<usize>().unwrap() == arrived.len() {
        arrived.extend_from_slice(&request.body);
    }
    let received = arrived.len();
    if received == total {
        let bytes = held.arriving.remove(digest).unwrap();
        assert_eq!(hex(&bytes), digest, "the parts are the whole");
        held.whole.insert(digest.to_string(), bytes);
    }
    Response::new(200).body(format!(r#"{{"received":{received}}}"#))
}

fn serving(payloads: Payloads) -> (Server, Arc<Mutex<Payloads>>) {
    let held = Arc::new(Mutex::new(payloads));
    let state = Arc::clone(&held);
    (Server::start(move |request| answer(&state, request)), held)
}

/// A conversation recorded with a long text, an image, and a tool result of
/// `long` bytes, whose entries the server already has: what a release that
/// sent entries only left behind.
fn recorded(root: &std::path::Path, long: usize) -> (Uuid, Vec<String>) {
    let id = Uuid::new_v4();
    let journal =
        sven_journal::Journal::open(root, &id.to_string(), Writer::host("run-0")).unwrap();
    let image = "data:image/png;base64,AAAA";
    journal
        .record(Body::Message {
            role: Role::User,
            content: Content::text("w".repeat(20_000)),
            reasoning: None,
            attachments: vec![Content::text(image)],
            origin: None,
            by: None,
            files: Vec::new(),
            mentions: Vec::new(),
        })
        .unwrap();
    // No two parts alike, so parts out of place change the digest.
    let output: String = (0..long / 8).map(|n| format!("{n:07}\n")).collect();
    let result = serde_json::json!({"kind": "tool_result", "call_id": "c", "tool": "shell",
        "is_error": false, "output": {"form": "inline", "text": output}});
    journal
        .record(serde_json::from_value(result).unwrap())
        .unwrap();
    std::fs::write(root.join(id.to_string()).join("uploaded"), "2").unwrap();
    let digests = [
        "w".repeat(20_000).as_bytes(),
        image.as_bytes(),
        output.as_bytes(),
    ]
    .map(hex);
    (id, digests.to_vec())
}

fn journals(root: &std::path::Path, server: &Server) -> super::journals::Journals {
    let client = crate::client::RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    super::journals::Journals::new(root.to_path_buf(), client, Uuid::new_v4())
}

#[tokio::test]
async fn every_stored_content_reaches_the_server_whole_whatever_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let (id, digests) = recorded(dir.path(), 40 * 1024 * 1024);
    let (server, held) = serving(Payloads {
        failing: 1,
        forget_once: true,
        ..Payloads::default()
    });
    let kept = journals(dir.path(), &server);

    assert!(
        kept.send_contents(id).await.is_err(),
        "the server was away: what is left is sent later"
    );
    kept.send_contents(id).await.unwrap();

    {
        let held = held.lock().unwrap();
        let names: Vec<&String> = held.whole.keys().collect();
        let mut expected: Vec<&String> = digests.iter().collect();
        expected.sort();
        assert_eq!(names, expected);
        assert!(held.largest <= PAYLOAD_LIMIT, "{} bytes", held.largest);
    }
    // Neither again in this run nor after a restart.
    let asked = server.requests().len();
    kept.send_contents(id).await.unwrap();
    journals(dir.path(), &server)
        .send_contents(id)
        .await
        .unwrap();
    assert_eq!(server.requests().len(), asked, "sent once");
}

/// N-1: a server of the release before parts takes what fits one request.
/// The longer content stays whole on the machine, is not sent again in the
/// run, and goes to a server that takes parts later.
#[tokio::test]
async fn a_server_without_parts_gets_what_fits_and_the_rest_waits_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (id, digests) = recorded(dir.path(), PAYLOAD_LIMIT + 8);
    let (server, held) = serving(Payloads {
        no_parts: true,
        ..Payloads::default()
    });
    let kept = journals(dir.path(), &server);

    kept.send_contents(id).await.unwrap();
    assert_eq!(held.lock().unwrap().whole.len(), 2, "the two that fit");
    let asked = server.requests().len();
    kept.send_contents(id).await.unwrap();
    assert_eq!(server.requests().len(), asked, "not asked again this run");

    held.lock().unwrap().no_parts = false;
    journals(dir.path(), &server)
        .send_contents(id)
        .await
        .unwrap();
    assert!(held.lock().unwrap().whole.contains_key(&digests[2]));
}
