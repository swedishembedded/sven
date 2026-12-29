// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering and watching
// long-running agent workflows from the editor, for its clients. If your team
// needs expertise in editor integration of agent runs then you can procure
// our services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-002 PRO-5): the host front carries the same loop commands
//! and journal as the remote-control path. An editor starts and steers a
//! conversation's loop with `_sven/loop/command` (the `loop_command`
//! payload, answered accepted or refused with the state), reads the journal
//! with `_sven/journal/read` and `_sven/journal/entry`, reads the plan view
//! of the loop's revision with `_sven/loop/plan_view`, and is told each new
//! entry with `_sven/journal/appended`; every attached front is told the
//! same entries. Requests are written as an editor writes them, as literal
//! JSON.

mod support;

use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::{Agent, ClientSideConnection, InitializeRequest, ProtocolVersion};
use serde_json::{json, Value};
use support::{Recorder, Server};
use sven_control::ControlCommand;
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

const GREET: &str = "api_version: \"2\"\nname: greet\nexecution: { limits: { model_turns: 4 } }\nworkflow:\n  - name: ask\n    model_only: true\n    task: \"Name one word.\"\n";

/// The longest any one step of a test may take before it is a hang; never
/// what a test asserts.
const HANG: Duration = Duration::from_secs(120);

fn login(server: &Server) -> sven_remote::RemoteLogin {
    sven_remote::RemoteLogin {
        server: server.base.clone(),
        control_url: format!("{}/api", server.base),
        openai_base_url: format!("{}/v1", server.base),
        mcp_url: None,
        mcp_token_url: None,
        transfer_origins: Vec::new(),
        token: "machine-key".into(),
        workspace_id: Uuid::nil(),
        workspace_name: "box".into(),
        account: "Acme".into(),
    }
}

type Call = (String, String, oneshot::Sender<Result<Value, String>>);

/// An editor attached to the host's front: requests go to its connection
/// on a thread of its own (ACP connections are not `Send`), notifications
/// are kept in `notes`.
struct Editor {
    calls: mpsc::UnboundedSender<Call>,
    recorder: Recorder,
    extensions: Value,
    capabilities: Value,
}

impl Editor {
    async fn attach(link: sven_remote::HostLink) -> Self {
        let (agent_io, client_io) = tokio::io::duplex(1 << 20);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let (read, write) = tokio::io::split(agent_io);
            let _ = runtime.block_on(sven_acp::front::serve_host_front(
                Some(link),
                None,
                read.compat(),
                write.compat_write(),
            ));
        });
        let recorder = Recorder::default();
        let client = recorder.clone();
        let (calls, mut calls_rx) = mpsc::unbounded_channel::<Call>();
        let (hello_tx, hello_rx) = oneshot::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let local = tokio::task::LocalSet::new();
            local.block_on(&runtime, async move {
                let (read, write) = tokio::io::split(client_io);
                let (conn, io) =
                    ClientSideConnection::new(client, write.compat_write(), read.compat(), |f| {
                        tokio::task::spawn_local(f);
                    });
                tokio::task::spawn_local(io);
                let hello = conn
                    .initialize(InitializeRequest::new(ProtocolVersion::V1))
                    .await
                    .unwrap();
                let meta = hello.meta.unwrap();
                let _ = hello_tx.send((
                    meta["sven.extensions"].clone(),
                    meta["sven.capabilities"].clone(),
                ));
                let conn = Arc::new(conn);
                while let Some((method, params, reply)) = calls_rx.recv().await {
                    let conn = Arc::clone(&conn);
                    tokio::task::spawn_local(async move {
                        let raw = serde_json::value::RawValue::from_string(params).unwrap();
                        let answer = conn
                            .ext_method(agent_client_protocol::ExtRequest::new(
                                method.as_str(),
                                raw.into(),
                            ))
                            .await
                            .map(|r| serde_json::from_str(r.0.get()).unwrap())
                            .map_err(|e| e.to_string());
                        let _ = reply.send(answer);
                    });
                }
            });
        });
        let (extensions, capabilities) =
            tokio::time::timeout(HANG, hello_rx).await.unwrap().unwrap();
        Self {
            calls,
            recorder,
            extensions,
            capabilities,
        }
    }

    /// Calls `method` (its wire name without ACP's leading `_`) with the
    /// literal `params`.
    async fn call(&self, method: &str, params: String) -> Result<Value, String> {
        let (reply, answer) = oneshot::channel();
        self.calls.send((method.into(), params, reply)).unwrap();
        tokio::time::timeout(HANG, answer).await.unwrap().unwrap()
    }

    /// The entries `_sven/journal/appended` told this editor for `session`,
    /// in the order told.
    fn appended(&self, session: Uuid) -> Vec<Value> {
        self.recorder
            .notes
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, params)| {
                method == "sven/journal/appended" && params["sessionId"] == session.to_string()
            })
            .flat_map(|(_, params)| params["entries"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    /// Waits until the entries told for `session` satisfy `done`.
    async fn told_until(&self, session: Uuid, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let waited = tokio::time::timeout(HANG, async {
            loop {
                let told = self.appended(session);
                if done(&told) {
                    return told;
                }
                self.recorder.changed.notified().await;
            }
        })
        .await;
        waited.unwrap_or_else(|_| panic!("never told: {:?}", kinds(&self.appended(session))))
    }
}

fn kinds(entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e["body"]["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn digest(text: &str) -> String {
    sven_sdk::harness_edit::revision_digest(&sven_sdk::parse_revision(text).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_runs_a_loop_and_every_front_is_told_its_journal() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let link = support::start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    let session = Uuid::new_v4();
    // The conversation is open on the host with its model, as the server
    // opens one; through the host's own queue, so before any command below.
    link.send(ControlCommand::NewSession {
        id: session,
        working_dir: None,
        history: Vec::new(),
        replace_history: false,
        reply_language: None,
    })
    .await
    .unwrap();
    link.send(ControlCommand::SetModel {
        session_id: session,
        model: "mock-model".into(),
    })
    .await
    .unwrap();

    let editor = Editor::attach(link.clone()).await;
    let other = Editor::attach(link).await;
    for advertised in [
        "_sven/loop/command",
        "_sven/loop/plan_view",
        "_sven/journal/read",
        "_sven/journal/entry",
    ] {
        assert!(
            editor
                .extensions
                .as_array()
                .unwrap()
                .contains(&json!(advertised)),
            "{advertised} is advertised: {}",
            editor.extensions
        );
    }

    // Both fronts read the journal (empty) and are told what comes after.
    for front in [&editor, &other] {
        let read = front
            .call(
                "sven/journal/read",
                format!(r#"{{"sessionId":"{session}","after":0}}"#),
            )
            .await
            .unwrap();
        assert_eq!(read["entries"], json!([]));
        assert_eq!(read["head"], 0);
    }
    let none = editor
        .call(
            "sven/loop/plan_view",
            format!(r#"{{"sessionId":"{session}"}}"#),
        )
        .await
        .unwrap();
    assert_eq!(none["view"], Value::Null, "no revision yet: {none}");

    // The editor starts a run, as a server would.
    let start = format!(
        r#"{{"session_id":"{session}","request_id":"r1","against":{{}},"action":"start","revision":{},"digest":"{}"}}"#,
        serde_json::to_string(GREET).unwrap(),
        digest(GREET)
    );
    let accepted = editor
        .call("sven/loop/command", start.clone())
        .await
        .unwrap();
    assert_eq!(accepted["outcome"], "accepted", "{accepted}");
    assert_eq!(accepted["state"]["revision_digest"], digest(GREET));
    let run = accepted["state"]["run"]
        .as_str()
        .expect("names its run")
        .to_string();
    // The same request id again: no second effect, the same answer.
    let again = other.call("sven/loop/command", start).await.unwrap();
    assert_eq!(again["outcome"], "accepted");
    assert_eq!(
        again["entry"], accepted["entry"],
        "the one outcome: {again}"
    );

    // A command made against another run is refused with the current state.
    let stale = editor
        .call(
            "sven/loop/command",
            format!(
                r#"{{"session_id":"{session}","request_id":"r2","against":{{"run":"another"}},"action":"pause"}}"#
            ),
        )
        .await
        .unwrap();
    assert_eq!(stale["outcome"], "refused", "{stale}");
    assert!(stale["reason"].as_str().is_some_and(|r| !r.is_empty()));
    assert_eq!(stale["state"]["revision_digest"], digest(GREET));
    // A person's gate answer and goal control take the same payload; made
    // against another run they are refused the same way.
    for (request, action) in [
        (
            "r3",
            r#""action":"answer_gate","gate":"review","verdict":"accept","by":"ana""#,
        ),
        (
            "r4",
            r#""action":"goal","control":"change","objective":"two words""#,
        ),
    ] {
        let refused = editor
            .call(
                "sven/loop/command",
                format!(
                    r#"{{"session_id":"{session}","request_id":"{request}","against":{{"run":"another","step":"ask","attempt":1}},{action}}}"#
                ),
            )
            .await
            .unwrap();
        assert_eq!(refused["outcome"], "refused", "{refused}");
    }

    // The plan view of the revision the loop holds.
    let view = editor
        .call(
            "sven/loop/plan_view",
            format!(r#"{{"sessionId":"{session}"}}"#),
        )
        .await
        .unwrap();
    assert_eq!(view["revisionDigest"], digest(GREET));
    assert_eq!(view["view"]["format"], "sven-plan-view/1");
    assert_eq!(view["view"]["name"], "greet");

    // Both fronts are told the run to its end: the same entries, each once,
    // in order.
    let ran_to_end = |told: &[Value]| {
        told.iter()
            .any(|e| e["body"]["kind"] == "run_ended" && e["body"]["run"] == run.as_str())
            && told.iter().any(|e| e["body"]["kind"] == "command_refused")
    };
    let told = editor.told_until(session, ran_to_end).await;
    let told_other = other.told_until(session, ran_to_end).await;
    let seqs = |told: &[Value]| {
        told.iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert!(
        seqs(&told).windows(2).all(|w| w[0] < w[1]),
        "each entry once, in order: {:?}",
        seqs(&told)
    );
    let common = seqs(&told).len().min(seqs(&told_other).len());
    assert_eq!(seqs(&told)[..common], seqs(&told_other)[..common]);
    let kinds = kinds(&told);
    for kind in [
        "command_accepted",
        "run_started",
        "run_ended",
        "command_refused",
    ] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} told: {kinds:?}");
    }

    // Reading by kind, and one entry by its id.
    let refused = editor
        .call(
            "sven/journal/read",
            format!(r#"{{"sessionId":"{session}","after":0,"kinds":["command_refused"]}}"#),
        )
        .await
        .unwrap();
    let refused: Vec<&Value> = refused["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["body"]["request_id"])
        .collect();
    assert_eq!(refused, [&json!("r2"), &json!("r3"), &json!("r4")]);
    let id = accepted["entry"].as_str().unwrap();
    let entry = editor
        .call("sven/journal/entry", format!(r#"{{"id":"{id}"}}"#))
        .await
        .unwrap();
    assert_eq!(entry["entry"]["body"]["kind"], "command_accepted");
    assert_eq!(entry["entry"]["body"]["request_id"], "r1");
}

/// Spec SL-SPEC-014 PRO-5: an editor holds a plan in the conversation, gives
/// an input its value, starts the held plan and closes it with the same
/// `_sven/loop/command`, each answered accepted or refused with the state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_holds_fills_starts_and_closes_the_conversations_loop_over_acp() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let link = support::start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    let session = Uuid::new_v4();
    link.send(ControlCommand::NewSession {
        id: session,
        working_dir: None,
        history: Vec::new(),
        replace_history: false,
        reply_language: None,
    })
    .await
    .unwrap();
    let editor = Editor::attach(link).await;
    // The initialization answer names the capability, so a client gates its
    // loop controls on it and never on a version (PRO-5a).
    assert!(
        editor
            .capabilities
            .as_array()
            .unwrap()
            .contains(&json!("conversation-loops")),
        "{}",
        editor.capabilities
    );
    let held = digest(GREET);
    let call = |request: &str, against: Value, rest: Value| {
        let mut command = json!({"session_id": session, "request_id": request, "against": against});
        command
            .as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        editor.call("sven/loop/command", command.to_string())
    };
    let opened = call(
        "o1",
        json!({}),
        json!({"action": "open", "revision": GREET, "digest": held, "source": "greet-template"}),
    )
    .await
    .unwrap();
    assert_eq!(opened["outcome"], "accepted", "{opened}");
    assert_eq!(opened["state"]["revision_digest"], held);
    let again = call(
        "o1",
        json!({}),
        json!({"action": "open", "revision": GREET, "digest": held}),
    )
    .await
    .unwrap();
    assert_eq!(
        again["entry"], opened["entry"],
        "one effect for one request id"
    );
    // Made against a plan that is not the held one: refused with the state.
    let stale = call(
        "o2",
        json!({"revision_digest": "another"}),
        json!({"action": "close"}),
    )
    .await
    .unwrap();
    assert_eq!(stale["outcome"], "refused", "{stale}");
    assert_eq!(stale["state"]["revision_digest"], held);
    let unknown_field = call(
        "o3",
        json!({"revision_digest": held}),
        json!({"action": "fill", "field": "nothing", "value": 1}),
    )
    .await
    .unwrap();
    assert_eq!(unknown_field["outcome"], "refused", "{unknown_field}");
    // The library answers names, descriptions and inputs of saved loops.
    let library = call("o3b", json!({}), json!({"action": "library"}))
        .await
        .unwrap();
    assert_eq!(library["outcome"], "accepted", "{library}");
    assert!(library["result"]["loops"].is_array(), "{library}");
    // "Stop here" is an action of the same command: refused, with the state,
    // when no run of the plan is running.
    let stop = call(
        "o3c",
        json!({"run": "run-1"}),
        json!({"action": "stop_step", "step": "ask"}),
    )
    .await
    .unwrap();
    assert_eq!(stop["outcome"], "refused", "{stop}");
    assert_eq!(stop["state"]["revision_digest"], held);
    let closed = call(
        "o4",
        json!({"revision_digest": held}),
        json!({"action": "close"}),
    )
    .await
    .unwrap();
    assert_eq!(closed["outcome"], "accepted", "{closed}");
    let view = editor
        .call(
            "sven/loop/plan_view",
            format!(r#"{{"sessionId":"{session}"}}"#),
        )
        .await
        .unwrap();
    assert_eq!(
        view["view"],
        Value::Null,
        "a closed conversation holds no plan: {view}"
    );
}

/// What an editor of the previous release could send wrongly is refused as
/// invalid, never taken: a command with no request id, a session that is
/// not an id, an entry id that names no conversation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_loop_and_journal_requests_are_refused() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let link = support::start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    let editor = Editor::attach(link).await;
    let session = Uuid::new_v4();
    for (method, params) in [
        (
            "sven/loop/command",
            format!(r#"{{"session_id":"{session}","request_id":"","action":"pause"}}"#),
        ),
        (
            "sven/loop/command",
            r#"{"session_id":"not-an-id","request_id":"r1","action":"pause"}"#.to_string(),
        ),
        (
            "sven/journal/read",
            r#"{"sessionId":"../../etc","after":0}"#.to_string(),
        ),
        ("sven/journal/entry", r#"{"id":"../x#1"}"#.to_string()),
    ] {
        let answer = editor.call(method, params.clone()).await;
        assert!(answer.is_err(), "{method} {params} is refused: {answer:?}");
    }
    // A conversation with no journal yet reads as empty, not as an error.
    let read = editor
        .call(
            "sven/journal/read",
            format!(r#"{{"sessionId":"{session}"}}"#),
        )
        .await
        .unwrap();
    assert_eq!(read, json!({"entries": [], "head": 0, "more": false}));
    let missing = editor
        .call("sven/journal/entry", format!(r#"{{"id":"{session}#7"}}"#))
        .await
        .unwrap();
    assert_eq!(missing, json!({"entry": null}));
}

const REVIEWED: &str = "api_version: \"2\"\nname: reviewed\nexecution: { limits: { model_turns: 4 } }\ngates:\n  review:\n    person:\n      instructions: \"Is this plan sound?\"\nworkflow:\n  - name: plan\n    model_only: true\n    task: \"Name one word.\"\n    verify: [review]\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_answers_the_gate_a_run_waits_at_and_the_run_goes_on() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let link = support::start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    let session = Uuid::new_v4();
    link.send(ControlCommand::NewSession {
        id: session,
        working_dir: None,
        history: Vec::new(),
        replace_history: false,
        reply_language: None,
    })
    .await
    .unwrap();
    link.send(ControlCommand::SetModel {
        session_id: session,
        model: "mock-model".into(),
    })
    .await
    .unwrap();
    let editor = Editor::attach(link).await;
    // An editor is told the entries after the ones it has read.
    editor
        .call(
            "sven/journal/read",
            format!(r#"{{"sessionId":"{session}","after":0}}"#),
        )
        .await
        .unwrap();
    let started = editor
        .call(
            "sven/loop/command",
            format!(
                r#"{{"session_id":"{session}","request_id":"r1","against":{{}},"action":"start","revision":{},"digest":"{}"}}"#,
                serde_json::to_string(REVIEWED).unwrap(),
                digest(REVIEWED)
            ),
        )
        .await
        .unwrap();
    assert_eq!(started["outcome"], "accepted", "{started}");
    let run = started["state"]["run"].as_str().unwrap().to_string();

    // The editor is told the run waits at the gate, and answers it.
    editor
        .told_until(session, |told| {
            told.iter()
                .any(|e| e["body"]["event"]["event"] == "person_asked")
        })
        .await;
    let answered = editor
        .call(
            "sven/loop/command",
            format!(
                r#"{{"session_id":"{session}","request_id":"r2","against":{{"run":"{run}"}},"action":"answer_gate","gate":"review","verdict":"accept","by":"ana"}}"#
            ),
        )
        .await
        .unwrap();
    assert_eq!(answered["outcome"], "accepted", "{answered}");
    let told = editor
        .told_until(session, |told| kinds(told).contains(&"run_ended".into()))
        .await;
    let ended = told.iter().find(|e| e["body"]["kind"] == "run_ended");
    assert_eq!(ended.unwrap()["body"]["conclusion"], "completed");
}
