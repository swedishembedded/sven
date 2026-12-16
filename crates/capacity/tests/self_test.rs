// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
#![cfg(target_os = "linux")]
//! The self-test of `sven-capacity-clients` (`make test/capacity/clients
//! SELF_TEST=1`): the real `sven` binary and the real tool against a scripted
//! server on loopback, for all four profiles. Every wait is for a fact the
//! scripted server or the tool reports. The profiles with turns hold until
//! every instance has run its turns (`--turns`), an event, with a generous
//! `--seconds` only as the bound of a run that never gets there; the ones
//! without hold one second, which no assertion depends on.

mod support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};
use support::Server;
use sven_capacity::{HostedTurns, InstanceRef, Pacing, Plan, Profile, TurnOutcome};
use sven_control::ControlCommand;
use uuid::Uuid;

/// What the pinned hello.sh hashes to (the profiles' expected artifact).
const HELLO_SH_SHA256: &str = "87fde67acad786adc65263d50aa84026cd271cc792e9d57d7be4b13c315a25f6";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The sven the instances run: the one beside the tool, as built by
/// `make test/capacity/clients SELF_TEST=1`.
fn sven_bin() -> PathBuf {
    let bin = Path::new(env!("CARGO_BIN_EXE_sven-capacity-clients")).with_file_name("sven");
    assert!(
        bin.is_file(),
        "{} is missing: run `make test/capacity/clients SELF_TEST=1`, which builds it",
        bin.display()
    );
    bin
}

/// The bench task the turns run: the sibling checkout's hello-world.
fn task_dir() -> PathBuf {
    let task = repo_root().join("../bench/tasks/smoke/hello-world");
    assert!(
        task.join("mock-responses.yaml").is_file(),
        "{} is not the bench task tasks/smoke/hello-world: check out bench beside this repository",
        task.display()
    );
    task
}

/// `count` start-credential sign-ins in a new directory: `host-0.yaml` ...,
/// the credential of each `cred-<n>`, or `refuse-<n>` for the numbers in `refused`.
fn start_logins(server: &Server, count: usize, refused: &[usize]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..count {
        let credential = if refused.contains(&n) {
            "refuse"
        } else {
            "cred"
        };
        std::fs::write(
            dir.path().join(format!("host-{n}.yaml")),
            format!(
                "server: {}\nstart_credential: {credential}-{n}\n",
                server.base
            ),
        )
        .unwrap();
    }
    dir
}

/// `count` hosted sign-ins (`host-<n>.yaml`, token `tok-host-<n>`).
fn hosted_logins(server: &Server, count: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..count {
        let base = &server.base;
        std::fs::write(
            dir.path().join(format!("host-{n}.yaml")),
            format!(
                "server: {base}\ncontrol_url: {base}/api\nopenai_base_url: {base}/v1\n\
                 token: tok-host-{n}\nworkspace_id: {}\nworkspace_name: hosted\naccount: Acme\n",
                Uuid::nil()
            ),
        )
        .unwrap();
    }
    dir
}

struct Run {
    /// Holds the result and the turns' artifacts until the test ends.
    _out: tempfile::TempDir,
    status: std::process::ExitStatus,
    stderr: String,
    result: Option<Value>,
}

/// Runs the tool for `profile` and reads its result file.
async fn run_tool(
    server: &Server,
    logins: &Path,
    profile: &str,
    instances: usize,
    extra: &[&str],
) -> Run {
    run_tool_for(server, logins, profile, instances, 1, extra).await
}

/// How long a hold that ends on its turns may take at most: only a run that
/// never gets there waits this long.
const TURNS_WITHIN_SECONDS: u64 = 600;

/// [`run_tool`] with a hold of at most `seconds`.
async fn run_tool_for(
    server: &Server,
    logins: &Path,
    profile: &str,
    instances: usize,
    seconds: u64,
    extra: &[&str],
) -> Run {
    let out = tempfile::tempdir().unwrap();
    let result_path = out.path().join("result.json");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_sven-capacity-clients"))
        .args(["--profile", profile, "--seconds", &seconds.to_string()])
        .args(["--instances", &instances.to_string()])
        .args(["--server", &server.base])
        .arg("--logins")
        .arg(logins)
        .arg("--out")
        .arg(&result_path)
        .arg("--sven")
        .arg(sven_bin())
        .args(extra)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    let result = std::fs::read_to_string(&result_path)
        .ok()
        .map(|text| serde_json::from_str(&text).expect("the result is JSON"));
    Run {
        _out: out,
        status: output.status,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        result,
    }
}

/// Where the self-test keeps the results of all its profiles, for
/// `make test/capacity/clients SELF_TEST=1 CAPACITY_OUT=...` to copy: one
/// document, `{"self_test": true, "results": {"WK-003": ...}}`.
fn results_file() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_sven-capacity-clients")).with_file_name("capacity-self-test.json")
}

/// Keeps `result` of `profile` in [`results_file`].
fn publish(profile: &str, result: &Value) {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let out = results_file();
    let mut document: Value = std::fs::read_to_string(&out)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({"self_test": true, "results": {}}));
    document["results"][profile] = result.clone();
    std::fs::write(&out, serde_json::to_string_pretty(&document).unwrap())
        .unwrap_or_else(|e| panic!("writing {}: {e}", out.display()));
}

/// The shape every profile's result shares; the result itself.
fn checked(run: &Run, profile: &str, operation: &str, server: &Server, instances: usize) -> Value {
    checked_for(run, profile, operation, server, instances, 1)
}

/// [`checked`] of a run held at most `seconds`.
fn checked_for(
    run: &Run,
    profile: &str,
    operation: &str,
    server: &Server,
    instances: usize,
    seconds: u64,
) -> Value {
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let result = run.result.clone().expect("a result was written");
    publish(profile, &result);
    assert_eq!(result["schema"], 1);
    assert_eq!(result["tool"], "sven-capacity-clients");
    assert_eq!(result["profile"], profile);
    assert_eq!(result["operation"], operation);
    assert_eq!(result["server"], server.base.as_str());
    assert_eq!(result["instances"], instances);
    assert_eq!(result["seconds"], seconds);
    let at = |field: &str| {
        chrono::DateTime::parse_from_rfc3339(result[field].as_str().unwrap())
            .unwrap_or_else(|e| panic!("{field} is RFC 3339: {e}"))
    };
    assert!(at("started_at") <= at("ended_at"));
    let results = result["instance_results"].as_array().unwrap();
    assert_eq!(results.len(), instances);
    for (n, instance) in results.iter().enumerate() {
        assert_eq!(instance["id"], format!("i-{n}"));
    }
    result
}

/// Every held instance was measured from outside, with its own tree.
fn assert_measured(instance: &Value) {
    let tree = &instance["process_tree"];
    assert_eq!(tree["available"], true, "{tree}");
    assert!(tree["memory_bytes_max"].as_u64().unwrap() > 0);
    assert!(tree["samples"].as_u64().unwrap() >= 2, "{tree}");
    assert!(tree["cpu_seconds"].as_f64().unwrap() >= 0.0);
}

fn sha256_of(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    hex::encode(Sha256::digest(bytes))
}

#[tokio::test]
async fn wk_003_connected_clients_are_held_and_a_refused_one_says_why() {
    let server = Server::start().await;
    let logins = start_logins(&server, 3, &[2]);
    let run = run_tool(&server, logins.path(), "WK-003", 3, &[]).await;
    let result = checked(&run, "WK-003", "sven_presence", &server, 3);

    let instances = result["instance_results"].as_array().unwrap();
    for held in &instances[..2] {
        assert_eq!(held["state"], "held", "{held}");
        assert_eq!(held["connected"], true);
        assert_eq!(held["reason"], Value::Null);
        assert_eq!(held["turns"], serde_json::json!([]));
        assert_eq!(held["accepted_turns"], 0);
        assert_measured(held);
    }
    assert_eq!(instances[2]["state"], "refused", "{}", instances[2]);
    assert_eq!(instances[2]["connected"], false);
    let reason = instances[2]["reason"].as_str().unwrap();
    assert!(
        reason.contains("429") && reason.contains("the server admits no more hosts"),
        "{reason}"
    );
    assert_eq!(
        result["totals"],
        serde_json::json!({"accepted_instances": 2, "refused_instances": 1,
            "failed_instances": 0, "accepted_turns": 0, "completed_turns": 0, "failed_turns": 0})
    );
    // Two hosts attached, each to its own sign-in's token, working in a folder.
    assert_eq!(server.attached().len(), 2);
}

#[tokio::test]
async fn wk_004_every_turn_is_accepted_once_and_leaves_the_pinned_artifact() {
    let server = Server::start().await;
    let logins = start_logins(&server, 2, &[]);
    let task = task_dir();
    let run = run_tool_for(
        &server,
        logins.path(),
        "WK-004",
        2,
        TURNS_WITHIN_SECONDS,
        &["--task", task.to_str().unwrap(), "--turns", "2"],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-004",
        "sven_turn",
        &server,
        2,
        TURNS_WITHIN_SECONDS,
    );
    assert_eq!(result["turns_per_instance"], 2);
    assert_eq!(result.get("arrival_rate_per_minute"), None, "a closed loop");

    let mut ids = std::collections::HashSet::new();
    let mut dirs = std::collections::HashSet::new();
    let (mut accepted, mut completed) = (0, 0);
    for instance in result["instance_results"].as_array().unwrap() {
        assert_eq!(instance["state"], "held", "{instance}");
        assert_eq!(instance["connected"], true);
        assert_measured(instance);
        let turns = instance["turns"].as_array().unwrap();
        assert_eq!(turns.len(), 2, "the closed loop ran its turns: {instance}");
        assert_eq!(instance["accepted_turns"], turns.len());
        assert_eq!(instance["completed_turns"], turns.len());
        assert_eq!(instance["failed_turns"], 0);
        for turn in turns {
            assert_eq!(turn["status"], "completed", "{turn}");
            assert_eq!(turn["exit_code"], 0);
            assert_eq!(turn["reason"], Value::Null);
            assert!(turn["duration_ms"].as_u64().is_some());
            assert!(ids.insert(turn["turn_id"].as_str().unwrap().to_string()));
            let dir = PathBuf::from(turn["artifact_dir"].as_str().unwrap());
            assert!(
                dir.is_absolute() && dirs.insert(dir.clone()),
                "its own copy: {dir:?}"
            );
            assert_eq!(sha256_of(&dir.join("hello.sh")), HELLO_SH_SHA256);
        }
        accepted += turns.len();
        completed += turns.len();
    }
    assert_eq!(result["totals"]["accepted_turns"], accepted);
    assert_eq!(result["totals"]["completed_turns"], completed);
    assert_eq!(result["totals"]["failed_turns"], 0);
    assert_eq!(result["totals"]["accepted_instances"], 2);
}

#[tokio::test]
async fn wk_005_resident_hosted_agents_are_held_in_their_own_sandboxes() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 2);
    let run = run_tool(&server, logins.path(), "WK-005", 2, &[]).await;
    let result = checked(&run, "WK-005", "hosted_agent_resident", &server, 2);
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
async fn wk_006_live_refuses_and_names_what_the_server_must_provide() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 1);
    let run = run_tool(&server, logins.path(), "WK-006", 1, &[]).await;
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
                session_id: session,
                text: "Add optional greeting support".into(),
                answer_id: Some(turn_id.to_string()),
                attachments: Vec::new(),
                steer: false,
                ask_every_tool: false,
                ocr_model: None,
                mentioned_connectors: Vec::new(),
            },
        );
        self.server.turn_completed(session).await;
        TurnOutcome::completed(0, None)
    }
}

#[tokio::test]
async fn wk_006_hosted_turns_are_answered_when_the_server_can_send_them() {
    let server = Server::start().await;
    let logins = hosted_logins(&server, 2);
    let work = tempfile::tempdir().unwrap();
    let plan = Plan {
        profile: Profile::Wk006,
        instances: 2,
        seconds: TURNS_WITHIN_SECONDS,
        // An open loop: 120 turns a minute across the two, two each.
        pacing: Pacing::open(120.0).unwrap(),
        turns_per_instance: Some(2),
        server: server.base.clone(),
        logins: logins.path().to_path_buf(),
        task: None,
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

    publish("WK-006", &serde_json::to_value(&report).unwrap());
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

#[tokio::test]
async fn a_run_that_cannot_start_is_refused_before_anything_starts() {
    let server = Server::start().await;
    let logins = start_logins(&server, 2, &[]);

    // Fewer sign-ins than instances.
    let run = run_tool(&server, logins.path(), "WK-003", 3, &[]).await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(run.stderr.contains("2 sign-ins"), "{}", run.stderr);

    // Turns asked of a profile that runs none, or at no rate at all.
    for (asked, says) in [
        (&["--turns", "1"][..], "runs no turns"),
        (&["--rate-per-minute", "30"][..], "runs no turns"),
    ] {
        let run = run_tool(&server, logins.path(), "WK-003", 2, asked).await;
        assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
        assert!(run.stderr.contains(says), "{}", run.stderr);
    }
    let task = task_dir();
    let run = run_tool(
        &server,
        logins.path(),
        "WK-004",
        2,
        &["--task", task.to_str().unwrap(), "--rate-per-minute", "0"],
    )
    .await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(run.stderr.contains("arrival rate"), "{}", run.stderr);

    // A server of the company's, staging or production, is never loaded.
    for host in [
        "https://app.swedishembedded.com",
        "https://agentsven.com",
        "http://x.home.arpa",
    ] {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_sven-capacity-clients"))
            .args(["--profile", "WK-003", "--instances", "1", "--seconds", "1"])
            .args(["--server", host, "--out", "/nonexistent/result.json"])
            .arg("--logins")
            .arg(logins.path())
            .output()
            .await
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{host}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("never loaded"),
            "{host}"
        );
    }
    assert_eq!(server.requests(), 0);
}

/// The processes whose command line names `marker`.
fn processes_naming(marker: &str) -> Vec<u32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let cmdline = std::fs::read(entry.path().join("cmdline")).ok()?;
            String::from_utf8_lossy(&cmdline)
                .contains(marker)
                .then_some(pid)
        })
        .collect()
}

#[tokio::test]
async fn an_interrupted_run_stops_every_process_it_started() {
    let server = Server::start().await;
    let logins = start_logins(&server, 2, &[]);
    let out = tempfile::tempdir().unwrap();
    let mut tool = tokio::process::Command::new(env!("CARGO_BIN_EXE_sven-capacity-clients"))
        .args([
            "--profile",
            "WK-003",
            "--instances",
            "2",
            "--seconds",
            "600",
        ])
        .args(["--server", &server.base])
        .arg("--logins")
        .arg(logins.path())
        .arg("--out")
        .arg(out.path().join("result.json"))
        .arg("--sven")
        .arg(sven_bin())
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    server.until(|s| s.attached().len() == 2).await;
    let marker = logins.path().to_str().unwrap();
    // The host (and whatever it starts: sven keeps a watcher beside it) runs
    // under the tool, named by its own sign-in file.
    let hosts = processes_naming(&format!("{marker}/host-0.yaml"));
    assert!(!hosts.is_empty(), "the host runs under the tool");

    // SAFETY: signalling the child this test started.
    unsafe { libc::kill(tool.id().unwrap().try_into().unwrap(), libc::SIGTERM) };
    let status = tokio::time::timeout(Duration::from_secs(120), tool.wait())
        .await
        .expect("the tool ends when interrupted")
        .unwrap();

    assert_eq!(status.code(), Some(1), "an interrupted run is not a result");
    assert!(!out.path().join("result.json").exists());
    assert!(
        processes_naming(marker).is_empty(),
        "no host outlives the tool"
    );
}
