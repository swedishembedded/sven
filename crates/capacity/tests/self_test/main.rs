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
//! server on loopback, for every profile the tool runs. The headless agent
//! profiles (WK-007 .. WK-010) need no server: their web is the tool's own
//! stub and their MCP server a scripted one on loopback. Every wait is for a
//! fact the scripted server or the tool reports. The profiles with turns hold
//! until every instance has run its turns (`--turns`), an event, with a
//! generous `--seconds` only as the bound of a run that never gets there; the
//! ones without hold one second, which no assertion depends on.

mod agents;
mod hosted;
mod support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};
use support::{McpServer, Server, CHAT_ANSWER};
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

/// The bench checkout the fixtures come from: beside this repository, or
/// beside a larger one this project is a directory of.
fn bench_root() -> PathBuf {
    let root = repo_root()
        .canonicalize()
        .expect("the repository's own directory");
    root.ancestors()
        .skip(1)
        .map(|dir| dir.join("bench"))
        .find(|bench| bench.join("tasks/smoke/hello-world").is_dir())
        .unwrap_or_else(|| root.join("../bench"))
}

/// The bench task the turns run: its hello-world.
fn task_dir() -> PathBuf {
    let task = bench_root().join("tasks/smoke/hello-world");
    assert!(
        task.join("mock-responses.yaml").is_file(),
        "{} is not the bench task tasks/smoke/hello-world: check out bench beside this repository",
        task.display()
    );
    task
}

/// A capacity fixture of the bench checkout (`capacity/fixtures/<name>`).
fn fixture_dir(name: &str) -> PathBuf {
    let fixture = bench_root().join("capacity/fixtures").join(name);
    assert!(
        fixture.join("mock-responses.yaml").is_file(),
        "{} is not a bench capacity fixture: check out bench beside this repository",
        fixture.display()
    );
    fixture
}

/// A turn left every artifact its fixture pins (`expected/`, which bench
/// verifies by digest), byte for byte.
fn assert_artifacts_of(fixture: &Path, turn: &Value) {
    let dir = PathBuf::from(turn["artifact_dir"].as_str().unwrap());
    let expected = fixture.join("expected");
    let mut checked = 0;
    let mut pending = vec![expected.clone()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path.strip_prefix(&expected).unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap(),
                std::fs::read(dir.join(relative))
                    .unwrap_or_else(|e| panic!("{} was not left: {e}", relative.display())),
                "{} of {turn}",
                relative.display()
            );
            checked += 1;
        }
    }
    assert!(checked >= 2, "the fixture pins its artifacts");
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
    let against = [
        "--server",
        &server.base,
        "--logins",
        logins.to_str().unwrap(),
    ];
    run_with(profile, instances, seconds, &against, extra).await
}

/// A headless agent profile (WK-007 .. WK-010): no server, no sign-ins.
async fn run_headless(profile: &str, instances: usize, extra: &[&str]) -> Run {
    run_with(profile, instances, TURNS_WITHIN_SECONDS, &[], extra).await
}

async fn run_with(
    profile: &str,
    instances: usize,
    seconds: u64,
    against: &[&str],
    extra: &[&str],
) -> Run {
    let out = tempfile::tempdir().unwrap();
    let result_path = out.path().join("result.json");
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_sven-capacity-clients"))
        .args(["--profile", profile, "--seconds", &seconds.to_string()])
        .args(["--instances", &instances.to_string()])
        .args(against)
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
    checked_for(run, profile, operation, Some(server), instances, 1)
}

/// [`checked`] of a run held at most `seconds`; the result is kept for the
/// recorded fixture.
fn checked_for(
    run: &Run,
    profile: &str,
    operation: &str,
    server: Option<&Server>,
    instances: usize,
    seconds: u64,
) -> Value {
    let result = shaped(run, profile, operation, server, instances, seconds);
    publish(profile, &result);
    result
}

/// The shape every result shares, checked, without keeping the result: for
/// a second run of a profile whose recorded result is another's.
fn shaped(
    run: &Run,
    profile: &str,
    operation: &str,
    server: Option<&Server>,
    instances: usize,
    seconds: u64,
) -> Value {
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let result = run.result.clone().expect("a result was written");
    assert_eq!(result["schema"], 1);
    assert_eq!(result["tool"], "sven-capacity-clients");
    assert_eq!(result["profile"], profile);
    assert_eq!(result["operation"], operation);
    // A profile with no server says so.
    assert_eq!(
        result["server"],
        server.map_or(Value::Null, |server| Value::from(server.base.as_str()))
    );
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
    // Every process started for it ended and said what its tree used.
    let at_exit = &tree["at_exit"];
    assert_eq!(at_exit["available"], true, "{at_exit}");
    assert!(at_exit["processes"].as_u64().unwrap() >= 1, "{at_exit}");
    assert!(at_exit["cpu_seconds"].as_f64().unwrap() > 0.0, "{at_exit}");
    assert!(at_exit["largest_process_memory_bytes"].as_u64().unwrap() > 0);
}

fn sha256_of(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    hex::encode(Sha256::digest(bytes))
}

#[tokio::test]
async fn wk_003_every_turn_is_accepted_once_and_leaves_the_pinned_artifact() {
    let server = Server::start().await;
    // Two connected hosts with their turns, and a third the server refuses.
    let logins = start_logins(&server, 3, &[2]);
    let task = task_dir();
    let run = run_tool_for(
        &server,
        logins.path(),
        "WK-003",
        3,
        TURNS_WITHIN_SECONDS,
        &["--task", task.to_str().unwrap(), "--turns", "2"],
    )
    .await;
    let result = checked_for(
        &run,
        "WK-003",
        "sven_turn",
        Some(&server),
        3,
        TURNS_WITHIN_SECONDS,
    );
    assert_eq!(result["turns_per_instance"], 2);
    assert_eq!(result.get("arrival_rate_per_minute"), None, "a closed loop");

    let instances = result["instance_results"].as_array().unwrap();
    let refused = &instances[2];
    assert_eq!(refused["state"], "refused", "{refused}");
    assert_eq!(refused["connected"], false);
    assert_eq!(refused["turns"], serde_json::json!([]));
    let reason = refused["reason"].as_str().unwrap();
    assert!(
        reason.contains("429") && reason.contains("the server admits no more hosts"),
        "{reason}"
    );

    let mut ids = std::collections::HashSet::new();
    let mut dirs = std::collections::HashSet::new();
    let (mut accepted, mut completed) = (0, 0);
    for instance in &instances[..2] {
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
    assert_eq!(
        result["totals"],
        serde_json::json!({"accepted_instances": 2, "refused_instances": 1,
            "failed_instances": 0, "accepted_turns": accepted,
            "completed_turns": completed, "failed_turns": 0})
    );
    // Two hosts attached, each to its own sign-in's token, working in a folder.
    assert_eq!(server.attached().len(), 2);
}

#[tokio::test]
async fn a_run_that_cannot_start_is_refused_before_anything_starts() {
    let server = Server::start().await;
    let logins = start_logins(&server, 2, &[]);

    // Fewer sign-ins than instances.
    let run = run_tool(&server, logins.path(), "WK-003", 3, &[]).await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(run.stderr.contains("2 sign-ins"), "{}", run.stderr);

    // A profile that runs on a server without one, or without sign-ins.
    let run = run_with("WK-003", 1, 1, &[], &[]).await;
    assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
    assert!(
        run.stderr.contains("--server") && run.stderr.contains("--logins"),
        "{}",
        run.stderr
    );

    // Turns asked of a profile that runs none, or at no rate at all.
    let hosted = hosted_logins(&server, 2);
    for (asked, says) in [
        (&["--turns", "1"][..], "runs no turns"),
        (&["--rate-per-minute", "30"][..], "runs no turns"),
    ] {
        let run = run_tool(&server, hosted.path(), "WK-004", 2, asked).await;
        assert_eq!(run.status.code(), Some(2), "{}", run.stderr);
        assert!(run.stderr.contains(says), "{}", run.stderr);
    }
    // A turn profile without the task it runs.
    for profile in ["WK-007", "WK-009", "WK-010"] {
        let run = run_headless(profile, 1, &[]).await;
        assert_eq!(run.status.code(), Some(2), "{profile}: {}", run.stderr);
        assert!(run.stderr.contains("--task"), "{profile}: {}", run.stderr);
    }
    let task = task_dir();
    let run = run_tool(
        &server,
        logins.path(),
        "WK-003",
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
            .args(["--task", task.to_str().unwrap()])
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
        .arg("--task")
        .arg(task_dir())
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
