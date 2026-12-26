// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven export --server` against the scripted server of the sign-in tests:
//! every conversation the person keeps there becomes one trajectory, its
//! journal read page by page and its stored payloads read in, with the
//! title, origin and labels a local session carries; one that cannot be
//! read is reported and the rest are exported.

use std::collections::{HashMap, VecDeque};

use crate::client::RemoteClient;
use crate::login::tests::{json, mock, Canned};

const FIRST: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";
const SECOND: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";
const GONE: &str = "4a3e2f10-1d2c-4b5a-8e9f-0a1b2c3d4e5f";
const DIGEST: &str = "1111111111111111111111111111111111111111111111111111111111111111";

fn path(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn listed(id: &str, title: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{id}","title":"{title}","state":"active","created_at":"2026-12-01T10:00:00.000Z","updated_at":"2026-12-02T10:00:00.000Z","head":3{extra}}}"#
    )
}

fn entry(conversation: &str, seq: u64, body: &str) -> String {
    format!(
        r#"{{"conversation":"{conversation}","thread":"main","seq":{seq},"writer":{{"kind":"host","id":"h1"}},"at_ms":{seq},"body":{body}}}"#
    )
}

fn user(text: &str) -> String {
    format!(r#"{{"kind":"message","role":"user","content":{{"form":"inline","text":"{text}"}}}}"#)
}

fn routes() -> HashMap<&'static str, VecDeque<Canned>> {
    let mut table: HashMap<&'static str, VecDeque<Canned>> = HashMap::new();
    let mut add =
        |route: &'static str, canned: Canned| table.entry(route).or_default().push_back(canned);
    add(
        "/api/person/conversations",
        json(
            200,
            &format!(
                r#"{{"conversations":[{},{}],"next_cursor":"c2"}}"#,
                listed(
                    FIRST,
                    "asked on the web",
                    r#","origin":"browser","labels":["release"]"#
                ),
                listed(GONE, "being deleted", ""),
            ),
        ),
    );
    add(
        "/api/person/conversations?cursor=c2",
        json(
            200,
            &format!(
                r#"{{"conversations":[{}],"next_cursor":null}}"#,
                listed(SECOND, "second", "")
            ),
        ),
    );
    let stored = format!(
        r#"{{"kind":"message","role":"assistant","content":{{"form":"stored","digest":"{DIGEST}","bytes":9}}}}"#
    );
    add(
        path(format!("/api/person/conversations/{FIRST}/journal?after=0")),
        json(
            200,
            &format!(
                r#"{{"head":3,"entries":[{},{}]}}"#,
                entry(FIRST, 1, &user("first")),
                entry(FIRST, 2, &stored)
            ),
        ),
    );
    add(
        path(format!("/api/person/conversations/{FIRST}/journal?after=2")),
        json(
            200,
            &format!(
                r#"{{"head":3,"entries":[{}]}}"#,
                entry(FIRST, 3, &user("third"))
            ),
        ),
    );
    add(
        path(format!(
            "/api/person/conversations/{FIRST}/journal/payloads/{DIGEST}"
        )),
        (
            200,
            "content-type: application/octet-stream",
            "One file.".to_string(),
        ),
    );
    add(
        path(format!(
            "/api/person/conversations/{SECOND}/journal?after=0"
        )),
        json(200, r#"{"head":0,"entries":[]}"#),
    );
    add(
        path(format!("/api/person/conversations/{GONE}/journal?after=0")),
        json(
            404,
            r#"{"error":"no such conversation","code":"conversation_not_found"}"#,
        ),
    );
    table
}

fn steps(dest: &std::path::Path, id: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dest.join(format!("{id}.json"))).unwrap()).unwrap()
}

#[tokio::test]
async fn every_conversation_on_the_server_becomes_one_trajectory_and_a_failure_is_reported() {
    let server = mock(routes());
    let client = RemoteClient::new(&format!("{}/api", server.base), "computer-key").unwrap();
    let dest = tempfile::tempdir().unwrap();

    let summary = super::export_server(&client, dest.path()).await.unwrap();

    let mut exported = vec![FIRST.to_string(), SECOND.to_string()];
    exported.sort();
    assert_eq!(summary.exported, exported);
    assert_eq!(summary.failed.len(), 1);
    assert_eq!(summary.failed[0].0, GONE);
    assert!(!dest.path().join(format!("{GONE}.json")).exists());

    let first = steps(dest.path(), FIRST);
    assert_eq!(first["session_id"], FIRST);
    let messages: Vec<&str> = first["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["message"].as_str())
        .collect();
    assert_eq!(messages, ["first", "One file.", "third"]);
    assert_eq!(first["extra"]["sven"]["title"], "asked on the web");
    assert_eq!(first["extra"]["sven"]["origin"], "browser");
    assert_eq!(
        first["extra"]["sven"]["labels"],
        serde_json::json!(["release"])
    );

    let second = steps(dest.path(), SECOND);
    assert_eq!(second["session_id"], SECOND);
    assert_eq!(second["steps"].as_array().map(Vec::len), Some(0));
}
