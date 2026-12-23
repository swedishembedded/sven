// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The headless agent profiles (WK-007 .. WK-010): turns of a bench capacity
//! fixture that need no server.

use super::*;

#[tokio::test]
async fn wk_007_research_turns_fetch_the_stub_web_and_leave_the_pinned_artifacts() {
    let fixture = fixture_dir("wk-007-web-research");
    let run = run_headless(
        "WK-007",
        2,
        &["--task", fixture.to_str().unwrap(), "--turns", "2"],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-007",
        "agent_web_research",
        None,
        2,
        TURNS_WITHIN_SECONDS,
    );
    assert_headless_turns(&result, &fixture, 2, 2);
}

#[tokio::test]
async fn wk_009_document_turns_leave_the_pinned_artifacts() {
    let fixture = fixture_dir("wk-009-documents");
    let run = run_headless(
        "WK-009",
        2,
        &["--task", fixture.to_str().unwrap(), "--turns", "2"],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-009",
        "agent_documents",
        None,
        2,
        TURNS_WITHIN_SECONDS,
    );
    assert_headless_turns(&result, &fixture, 2, 2);
}

#[tokio::test]
async fn wk_010_subagent_turns_report_their_children_calls_too() {
    let fixture = fixture_dir("wk-010-subagents");
    let run = run_headless(
        "WK-010",
        2,
        &["--task", fixture.to_str().unwrap(), "--turns", "2"],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-010",
        "agent_subagents",
        None,
        2,
        TURNS_WITHIN_SECONDS,
    );
    assert_headless_turns(&result, &fixture, 2, 2);
}

#[tokio::test]
async fn a_sven_named_by_a_relative_path_is_found_by_every_turn() {
    let fixture = fixture_dir("wk-009-documents");
    let sven = sven_bin();
    let out = tempfile::tempdir().unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_sven-capacity-clients"))
        .current_dir(sven.parent().unwrap())
        .args([
            "--profile",
            "WK-009",
            "--instances",
            "1",
            "--seconds",
            "600",
        ])
        .args(["--turns", "1", "--sven", "./sven", "--task"])
        .arg(&fixture)
        .arg("--out")
        .arg(out.path().join("result.json"))
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let result: Value =
        serde_json::from_str(&std::fs::read_to_string(out.path().join("result.json")).unwrap())
            .unwrap();
    let turn = &result["instance_results"][0]["turns"][0];
    assert_eq!(turn["status"], "completed", "{turn}");
}

/// The key of the seeded dataset the scripted MCP server accepts.
const IRIS_KEY: &str = "capacity-self-test-key";

#[tokio::test]
async fn wk_008_turns_call_iris_over_mcp_with_the_key_and_leave_the_pinned_artifacts() {
    let fixture = fixture_dir("wk-008-iris-mcp");
    let iris = McpServer::start(IRIS_KEY).await;
    let keys = tempfile::tempdir().unwrap();
    let key_file = keys.path().join("iris.key");
    std::fs::write(&key_file, format!("{IRIS_KEY}\n")).unwrap();
    let run = run_headless(
        "WK-008",
        2,
        &[
            "--task",
            fixture.to_str().unwrap(),
            "--turns",
            "2",
            "--iris-mcp",
            &iris.url,
            "--iris-key-file",
            key_file.to_str().unwrap(),
        ],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-008",
        "agent_iris_mcp",
        None,
        2,
        TURNS_WITHIN_SECONDS,
    );
    assert_headless_turns(&result, &fixture, 2, 2);
    // Four turns, each asked two things, with the key and nothing else.
    let calls = iris.calls();
    assert_eq!(calls.len(), 8, "{calls:?}");
    for (tool, args) in [
        ("knowledge_search", serde_json::json!({"q": "firmware"})),
        (
            "knowledge_context",
            serde_json::json!({"topic": "firmware", "purpose": "implementation"}),
        ),
    ] {
        let of_tool: Vec<_> = calls.iter().filter(|c| c.tool == tool).collect();
        assert_eq!(of_tool.len(), 4, "{tool}: {calls:?}");
        assert!(of_tool.iter().all(|c| c.arguments == args), "{calls:?}");
    }
    assert!(
        !run.stderr.contains(IRIS_KEY),
        "the key is never printed: {}",
        run.stderr
    );
}

#[tokio::test]
async fn wk_008_is_refused_without_an_iris_to_ask() {
    let fixture = fixture_dir("wk-008-iris-mcp");
    let run = run_headless("WK-008", 1, &["--task", fixture.to_str().unwrap()]).await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(run.result.is_none());
    for needed in ["--iris-mcp", "--iris-key-file", "CAPACITY_IRIS_MCP"] {
        assert!(
            run.stderr.contains(needed),
            "names {needed}: {}",
            run.stderr
        );
    }
}

/// Every turn of a headless agent profile: its own copy of the fixture's
/// workspace, the pinned artifacts and a clean exit.
fn assert_headless_turns(result: &Value, fixture: &Path, instances: usize, per_instance: usize) {
    let mut ids = std::collections::HashSet::new();
    let mut dirs = std::collections::HashSet::new();
    for instance in result["instance_results"].as_array().unwrap() {
        assert_eq!(instance["state"], "held", "{instance}");
        assert_eq!(instance["connected"], true);
        let turns = instance["turns"].as_array().unwrap();
        assert_eq!(turns.len(), per_instance, "{instance}");
        // A turn is shorter than a sample; each still says what it used.
        let at_exit = &instance["process_tree"]["at_exit"];
        assert_eq!(at_exit["available"], true, "{at_exit}");
        assert_eq!(at_exit["processes"], per_instance, "{at_exit}");
        assert!(at_exit["cpu_seconds"].as_f64().unwrap() > 0.0, "{at_exit}");
        for turn in turns {
            assert_eq!(turn["status"], "completed", "{turn}");
            assert_eq!(turn["exit_code"], 0);
            assert_eq!(turn["reason"], Value::Null);
            assert!(ids.insert(turn["turn_id"].as_str().unwrap().to_string()));
            let dir = PathBuf::from(turn["artifact_dir"].as_str().unwrap());
            assert!(
                dir.is_absolute() && dirs.insert(dir.clone()),
                "its own copy: {dir:?}"
            );
            assert_artifacts_of(fixture, turn);
        }
    }
    assert_eq!(ids.len(), instances * per_instance);
    assert_eq!(
        result["totals"]["completed_turns"],
        instances * per_instance
    );
    assert_eq!(result["totals"]["failed_turns"], 0);
}
