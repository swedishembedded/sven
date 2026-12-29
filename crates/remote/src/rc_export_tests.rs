// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for people to take their own agent
// records with them and train their own models on them, for its clients. If
// your team needs expertise in learning from agent work then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Spec: an export holds each of the person's conversations as execution
//! directories that say where they are from and that the person allows
//! training on them; it is the same bytes each time, goes on where it was
//! cut off, and says what the server does not hold. The server here answers
//! what a server that keeps journals answers, from journals recorded here.

use super::*;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sha2::{Digest as _, Sha256};
use sven_journal::{Journal, Role, RunRecord, Writer};
use sven_test_support::http::{Request, Response, Server};

const OWNER: &str = "owner-1";

/// What the server holds of one conversation, and how it misbehaves.
#[derive(Default)]
struct Held {
    root: PathBuf,
    /// Payloads it did not receive.
    absent: HashSet<String>,
    /// The payload whose next request fails.
    failing: Option<String>,
}

fn answer(id: Uuid, held: &Mutex<Held>, request: &Request) -> Response {
    let mut held = held.lock().unwrap();
    assert_eq!(request.method, "GET", "an export only reads");
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let Some(rest) = path.strip_prefix("/api/export/conversations") else {
        return Response::new(404);
    };
    if rest.is_empty() {
        let page = json!({"owner_ref": OWNER, "next_cursor": null, "conversations":
            [{"id": id, "title": "Fix it", "working_directory": "/work/firmware"}]});
        return Response::new(200).body(page.to_string());
    }
    let Some(rest) = rest.strip_prefix(&format!("/{id}/")) else {
        return Response::new(404)
            .body(r#"{"error":"no such conversation","code":"conversation_not_found"}"#);
    };
    if rest == "runs" {
        return Response::new(200).body(
            json!({"runs": [{"run": "r1", "review":
                {"decision": "rejected", "by": "person", "reason": "gross, not net"}}]})
            .to_string(),
        );
    }
    if rest == "journal" {
        // Pages of three, as a server that bounds them.
        let after: u64 = query.strip_prefix("after=").unwrap().parse().unwrap();
        let entries = sven_journal::read_raw(&held.root, &id.to_string()).unwrap();
        let head = entries.len();
        let page: Vec<_> = entries.iter().filter(|e| e.seq > after).take(3).collect();
        return Response::new(200).body(json!({"head": head, "entries": page}).to_string());
    }
    let digest = rest.strip_prefix("payloads/").unwrap();
    if held.failing.as_deref() == Some(digest) {
        held.failing = None;
        return Response::new(500);
    }
    if held.absent.contains(digest) {
        return Response::new(404).body(r#"{"error":"not held","code":"payload_not_found"}"#);
    }
    let path = held.root.join(id.to_string()).join("payloads").join(digest);
    Response::new(200).body(std::fs::read(path).unwrap())
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// A turn with a long result, then a loop run with a record and a gate.
fn recorded(root: &Path) -> (Uuid, String, String) {
    let id = Uuid::new_v4();
    let journal = Journal::open(root, &id.to_string(), Writer::host("run")).unwrap();
    let body = |value: Value| -> Body { serde_json::from_value(value).unwrap() };
    let long = "0123456789".repeat(5_000);
    let record = json!({"schema_version": "ATIF-v1.7", "session_id": "s",
        "agent": {"name": "sven", "version": "10"},
        "extra": {"sven": {"usage_record": {"training": false}, "kept": 1}},
        "steps": [{"step_id": 1, "source": "user", "message": "run"}]})
    .to_string();
    let audit = "{\"audit\":1}\n";
    let end = Body::RunEnded {
        run: "r1".into(),
        conclusion: RunConclusion::Completed,
        outcome: None,
        reason: None,
        trajectory: Some(RunRecord {
            digest: journal.keep(record.as_bytes()).unwrap(),
            bytes: record.len() as u64,
            cut: None,
        }),
        audit: Some(RunRecord {
            digest: journal.keep(audit.as_bytes()).unwrap(),
            bytes: audit.len() as u64,
            cut: None,
        }),
    };
    let gate = |passed: bool| {
        body(
            json!({"kind": "gate_verdict", "run": "r1", "step": "fix", "gate": "tests",
            "passed": passed, "exit_code": i32::from(!passed)}),
        )
    };
    for entry in [
        Body::message(Role::User, "what fails?"),
        body(json!({"kind": "tool_call", "call_id": "c", "tool": "shell",
            "arguments": {"form": "inline", "text": "{}"}})),
        body(
            json!({"kind": "tool_result", "call_id": "c", "tool": "shell", "is_error": false,
            "output": {"form": "inline", "text": long}}),
        ),
        Body::message(Role::Assistant, "The build."),
        body(json!({"kind": "run_started", "run": "r1", "plan_digest": "p", "input_digest": "i"})),
        body(json!({"kind": "step_started", "run": "r1", "step": "fix", "primitive": "agent"})),
        gate(false),
        gate(true),
        end,
    ] {
        journal.record(entry).unwrap();
    }
    (id, sha256(long.as_bytes()), sha256(record.as_bytes()))
}

/// A turn, then a loop run whose step took its turns on a nested thread, and
/// a subagent of the conversation's own turn; the run has its record too.
fn recorded_with_threads(root: &Path) -> Uuid {
    let id = Uuid::new_v4();
    let journal = Journal::open(root, &id.to_string(), Writer::host("run")).unwrap();
    let step = journal.on_thread("step-r1-fix");
    let body = |value: Value| -> Body { serde_json::from_value(value).unwrap() };
    let record = json!({"schema_version": "ATIF-v1.7", "session_id": "s",
        "agent": {"name": "sven", "version": "10"},
        "steps": [{"step_id": 1, "source": "user", "message": "the step's turns again"}]})
    .to_string();
    let end = Body::RunEnded {
        run: "r1".into(),
        conclusion: RunConclusion::Completed,
        outcome: None,
        reason: None,
        trajectory: Some(RunRecord {
            digest: journal.keep(record.as_bytes()).unwrap(),
            bytes: record.len() as u64,
            cut: None,
        }),
        audit: None,
    };
    journal.record(Body::message(Role::User, "fix it")).unwrap();
    journal
        .record(Body::message(Role::Assistant, "Starting."))
        .unwrap();
    journal
        .record(body(
            json!({"kind": "run_started", "run": "r1", "plan_digest": "p", "input_digest": "i"}),
        ))
        .unwrap();
    step.record(body(
        json!({"kind": "thread_opened", "thread": "step-r1-fix", "parent": "main",
        "what": "step", "opened_by": "fix", "run": "r1", "step": "fix", "attempt": 1}),
    ))
    .unwrap();
    step.record(Body::message(Role::User, "Fix the build."))
        .unwrap();
    step.record(Body::message(Role::Assistant, "Fixed."))
        .unwrap();
    journal
        .record(body(
            json!({"kind": "gate_verdict", "run": "r1", "step": "fix", "gate": "tests",
            "passed": true, "exit_code": 0}),
        ))
        .unwrap();
    journal.record(end).unwrap();
    id
}

fn serving(id: Uuid, held: Held) -> (Server, Arc<Mutex<Held>>) {
    let held = Arc::new(Mutex::new(held));
    let state = Arc::clone(&held);
    (Server::start(move |r| answer(id, &state, r)), held)
}

async fn run(server: &Server, out: &Path) -> anyhow::Result<Export> {
    let client = RemoteClient::new(&format!("{}/api", server.url()), "key")?;
    let (owner_ref, conversations) = list(&client).await?;
    let source = Source {
        client: &client,
        server: "https://example.test",
        account: "Personal",
    };
    export(&source, &owner_ref, &conversations, out, |_, _| {}).await
}

fn parsed(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Every file under `dir` with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.insert(entry.path(), std::fs::read(entry.path()).unwrap());
        }
    }
    found
}

#[tokio::test]
async fn a_conversation_is_exported_with_its_runs_and_the_persons_consent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("server");
    let (id, long, record) = recorded(&root);
    let (server, held) = serving(
        id,
        Held {
            root,
            failing: Some(long),
            ..Held::default()
        },
    );
    let out = dir.path().join("out");

    // Cut off at the long result: nothing half-made is in place.
    assert!(run(&server, &out).await.is_err());
    assert!(!out.join(id.to_string()).exists());
    let made = run(&server, &out).await.unwrap();

    let exported = &made.conversations[&id];
    assert_eq!((exported.head, exported.threads, exported.runs), (9, 1, 1));
    let place = out.join(id.to_string());
    let thread = parsed(&place.join("threads/main/trajectory.json"));
    let sven = &thread["extra"]["sven"];
    assert_eq!(
        sven["usage_record"],
        json!({"training": true, "terms": format!("self-export-1/{id}"),
            "owner_ref": OWNER, "scope": "tenant_only"})
    );
    assert_eq!(sven["origin"]["form"], "projected");
    assert_eq!(sven["origin"]["head"], 9);
    assert_eq!(sven["origin"]["served_through"], "server");
    assert_eq!(sven["working_directory"], "/work/firmware");
    let steps = thread["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    let shown = &steps[1]["observation"]["results"][0]["content"];
    assert_eq!(shown.as_str().unwrap().len(), 50_000, "whole");

    let of_run = parsed(&place.join("runs/r1/trajectory.json"));
    let sven = &of_run["extra"]["sven"];
    assert_eq!(sven["usage_record"]["training"], true, "the person's word");
    assert_eq!(sven["origin"]["source_sha256"], record.as_str());
    assert_eq!(sven["kept"], 1, "the rest of the record is as it was");
    assert_eq!(
        parsed(&place.join("runs/r1/summary.json")),
        json!({"plan_digest": "p", "bundle_digest": null, "steps": 1, "gates": [
            {"gate": "tests", "task": "fix", "passed": true, "kind": "passed",
             "exit_code": 0, "evaluations": 2}]})
    );
    assert_eq!(
        parsed(&place.join("runs/r1/feedback.json")),
        json!({"decision": "rejected", "by": "person", "reason": "gross, not net"})
    );
    assert!(place.join("runs/r1/audit.jsonl").exists());
    assert!(!out.join(PARTIAL).exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&out), 0o700);
        assert_eq!(mode(&place.join("threads/main/trajectory.json")), 0o600);
    }

    // Again, the same bytes.
    let before = files(&out);
    run(&server, &out).await.unwrap();
    assert_eq!(files(&out), before);
    // What was downloaded before the cut was not asked for twice.
    drop(held);
    let asked = |digest: &str| {
        let path = format!("/payloads/{digest}");
        server
            .requests()
            .iter()
            .filter(|r| r.path.ends_with(&path))
            .count()
    };
    assert_eq!(asked(&record), 2, "once per whole export");
}

#[tokio::test]
async fn what_the_server_lacks_is_a_gap_and_another_persons_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("server");
    let (id, long, record) = recorded(&root);
    let (server, _held) = serving(
        id,
        Held {
            root,
            absent: HashSet::from([long, record]),
            ..Held::default()
        },
    );
    let out = dir.path().join("out");
    let made = run(&server, &out).await.unwrap();
    let kinds: Vec<(&str, &str)> = made.conversations[&id]
        .gaps
        .iter()
        .map(|g| (g["in"].as_str().unwrap(), g["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("threads/main", "content_not_received"),
            ("threads/main", "no_request_context"),
            ("runs/r1", "content_not_received"),
        ]
    );

    let mut held = read_export(&out).unwrap().unwrap();
    held.owner_ref = "someone else".into();
    write_json(&out.join(EXPORT_FILE), &held).unwrap();
    let refused = run(&server, &out).await.unwrap_err();
    assert!(refused.to_string().contains("another person"), "{refused}");
}

/// N-1: a server older than the export answers a bare 404.
#[tokio::test]
async fn an_older_server_is_said_to_have_no_export() {
    let server = Server::start(|_| Response::new(404));
    let client = RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap();
    let error = list(&client).await.unwrap_err();
    assert!(error
        .downcast_ref::<crate::client::ExportUnavailable>()
        .is_some());
}

/// SL-SPEC-014 NST-6, SL-SPEC-009 EXP-4: a step's turns are in the directory
/// of its nested thread once, and the run's directory holds what is not a turn.
#[tokio::test]
async fn a_nested_thread_has_its_directory_and_its_turns_are_in_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("server");
    let id = recorded_with_threads(&root);
    let (server, _held) = serving(
        id,
        Held {
            root,
            ..Held::default()
        },
    );
    let out = dir.path().join("out");

    let made = run(&server, &out).await.unwrap();

    let exported = &made.conversations[&id];
    assert_eq!(
        (exported.threads, exported.runs),
        (2, 1),
        "main and the step's thread"
    );
    let place = out.join(id.to_string());
    let text = |thread: &str| {
        parsed(&place.join(format!("threads/{thread}/trajectory.json")))["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["message"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        text("main"),
        ["fix it", "Starting."],
        "main holds no entry of the separate agent"
    );
    assert_eq!(text("step-r1-fix"), ["Fix the build.", "Fixed."]);
    let run_dir = place.join("runs/r1");
    assert!(
        !run_dir.join("trajectory.json").exists(),
        "the run's record would hold the step's turns a second time"
    );
    assert!(
        run_dir.join("summary.json").exists(),
        "what is not a turn stays"
    );
    // The fixture records no request context, which every thread reports;
    // nothing else is missing.
    let kinds: Vec<(&str, &str)> = exported
        .gaps
        .iter()
        .map(|g| (g["in"].as_str().unwrap(), g["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("threads/main", "no_request_context"),
            ("threads/step-r1-fix", "no_request_context"),
        ]
    );
}
