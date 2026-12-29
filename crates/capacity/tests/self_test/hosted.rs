// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The profiles of hosted hosts (WK-004, WK-005): resident ones, and turns
//! the server sends or a person's chat message makes.

use super::*;

#[tokio::test]
async fn wk_004_resident_hosted_agents_are_held_in_their_own_sandboxes() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 2);
    let run = run_tool(&server, logins.path(), "WK-004", 2, &[]).await;
    let result = checked(&run, "WK-004", "hosted_agent_resident", &server, 2);
    for instance in result["instance_results"].as_array().unwrap() {
        assert_eq!(instance["state"], "held", "{instance}");
        assert_eq!(instance["connected"], true);
        assert_eq!(instance["turns"], serde_json::json!([]));
        assert_measured(instance);
    }
    let attached = server.attached();
    assert_eq!(attached.len(), 2);
    assert!(
        attached.values().all(|path| path == "hosted"),
        "{attached:?}"
    );
}

#[tokio::test]
async fn wk_005_live_refuses_and_names_what_the_server_must_provide() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 1);
    let run = run_tool(&server, logins.path(), "WK-005", 1, &[]).await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(run.result.is_none(), "nothing was measured");
    for needed in ["server must provide", "conversation", "mock"] {
        assert!(
            run.stderr.contains(needed),
            "names {needed}: {}",
            run.stderr
        );
    }
    assert_eq!(server.requests(), 0, "refused before anything started");
}

/// Sends a hosted agent's turn the way the scripted server's person would:
/// a session, its model, one message; done when the host uploads its end.
struct ScriptedTurns {
    server: Server,
}

#[async_trait]
impl HostedTurns for ScriptedTurns {
    async fn run_turn(&self, instance: &InstanceRef, turn_id: &str) -> TurnOutcome {
        let token = format!("tok-{}", instance.login);
        let session = Uuid::new_v4();
        self.server.send(
            &token,
            ControlCommand::NewSession {
                id: session,
                working_dir: None,
                history: Vec::new(),
                replace_history: false,
                reply_language: None,
            },
        );
        self.server.send(
            &token,
            ControlCommand::SetModel {
                session_id: session,
                model: "mock".into(),
            },
        );
        self.server.send(
            &token,
            ControlCommand::SendInput {
                invoke: None,
                session_id: session,
                text: "Add optional greeting support".into(),
                answer_id: Some(turn_id.to_string()),
                attachments: Vec::new(),
                steer: false,
                ask_every_tool: false,
                author: None,
                ocr_model: None,
                mentioned_connectors: Vec::new(),
                traceparent: None,
                tracestate: None,
            },
        );
        self.server.turn_completed(session).await;
        TurnOutcome::completed(0, None)
    }
}

#[tokio::test]
async fn wk_005_hosted_turns_are_answered_when_the_server_can_send_them() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 2);
    let work = tempfile::tempdir().unwrap();
    let plan = Plan {
        profile: Profile::Wk005,
        instances: 2,
        seconds: TURNS_WITHIN_SECONDS,
        // An open loop: 120 turns a minute across the two, two each.
        pacing: Pacing::open(120.0).unwrap(),
        turns_per_instance: Some(2),
        server: Some(server.base.clone()),
        logins: Some(logins.path().to_path_buf()),
        task: None,
        iris: None,
        sven: sven_bin(),
        work_dir: work.path().to_path_buf(),
        connect_timeout: Duration::from_secs(120),
    };
    let turns = Arc::new(ScriptedTurns {
        server: server.clone(),
    });
    let report = sven_capacity::run(&plan, Some(turns), std::future::pending())
        .await
        .expect("the run");

    publish("WK-005", &serde_json::to_value(&report).unwrap());
    assert_eq!(report.arrival_rate_per_minute, Some(120.0));
    assert_eq!(report.instance_results.len(), 2);
    let mut ids = std::collections::HashSet::new();
    for instance in &report.instance_results {
        assert_eq!(serde_json::to_value(instance.state).unwrap(), "held");
        assert_eq!(instance.turns.len(), 2, "{instance:?}");
        assert_eq!(instance.failed_turns, 0);
        assert_eq!(instance.accepted_turns, instance.completed_turns);
        for turn in &instance.turns {
            assert!(
                ids.insert(turn.turn_id.clone()),
                "{} is unique",
                turn.turn_id
            );
        }
    }
    assert_eq!(
        report.totals.accepted_turns, report.totals.completed_turns,
        "no accepted turn was lost"
    );
    // The hosts really answered, through the model API of the server.
    assert!(server.model_calls() >= report.totals.completed_turns);
}

/// One conversation file per instance, as the server's isolated test
/// deployment writes them: person `n` has the session cookie `session=n`.
fn conversations(server: &Server, count: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..count {
        std::fs::write(
            dir.path().join(format!("host-{n}.json")),
            serde_json::json!({
                "chat_url": format!("{}/api/chat/messages", server.base),
                "conversation_id": format!("conv-{n}"),
                "model": "mock",
                "cookie": format!("session={n}"),
            })
            .to_string(),
        )
        .unwrap();
    }
    dir
}

#[tokio::test]
async fn wk_005_live_turns_go_through_the_chat_interface_and_keep_the_answer() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 2);
    let chats = conversations(&server, 2);
    let task = task_dir();
    let run = run_tool_for(
        &server,
        logins.path(),
        "WK-005",
        2,
        TURNS_WITHIN_SECONDS,
        &[
            "--task",
            task.to_str().unwrap(),
            "--turns",
            "2",
            "--conversations",
            chats.path().to_str().unwrap(),
        ],
    )
    .await;
    let result = shaped(
        &run,
        "WK-005",
        "hosted_agent_turn",
        Some(&server),
        2,
        TURNS_WITHIN_SECONDS,
    );
    let mut dirs = std::collections::HashSet::new();
    for instance in result["instance_results"].as_array().unwrap() {
        assert_eq!(instance["state"], "held", "{instance}");
        let turns = instance["turns"].as_array().unwrap();
        assert_eq!(turns.len(), 2, "{instance}");
        for turn in turns {
            assert_eq!(turn["status"], "completed", "{turn}");
            let dir = PathBuf::from(turn["artifact_dir"].as_str().unwrap());
            assert!(dirs.insert(dir.clone()), "its own answer: {dir:?}");
            assert_eq!(
                std::fs::read_to_string(dir.join("answer.txt")).unwrap(),
                CHAT_ANSWER
            );
        }
    }
    // Each person's message reached the chat interface with their own
    // session, carrying the task's instruction, once per turn.
    let sent = server.chat_messages();
    assert_eq!(sent.len(), 4, "{sent:?}");
    for person in ["session=0", "session=1"] {
        let own: Vec<_> = sent.iter().filter(|m| m.cookie == person).collect();
        assert_eq!(own.len(), 2, "{person}: {sent:?}");
        assert!(own
            .iter()
            .all(|m| m.text.contains("Add optional greeting support")));
    }
}

#[tokio::test]
async fn wk_005_live_turn_whose_stream_ends_early_still_reads_its_answer() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 1);
    let chats = conversations(&server, 1);
    let task = task_dir();
    // The server cuts the first answer's stream before its end and goes on
    // writing the answer: the tool reads it from the conversation.
    server.cut_chat_streams();
    let run = run_tool_for(
        &server,
        logins.path(),
        "WK-005",
        1,
        TURNS_WITHIN_SECONDS,
        &[
            "--task",
            task.to_str().unwrap(),
            "--turns",
            "1",
            "--conversations",
            chats.path().to_str().unwrap(),
        ],
    )
    .await;
    let result = shaped(
        &run,
        "WK-005",
        "hosted_agent_turn",
        Some(&server),
        1,
        TURNS_WITHIN_SECONDS,
    );
    let turn = &result["instance_results"][0]["turns"][0];
    assert_eq!(turn["status"], "completed", "{turn}");
    let dir = PathBuf::from(turn["artifact_dir"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(dir.join("answer.txt")).unwrap(),
        CHAT_ANSWER
    );
}
