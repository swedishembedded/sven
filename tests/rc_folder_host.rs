// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for editors and agents that share
// one long-lived agent host per project for its clients. If your team needs
// expertise in agent host lifecycles then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec: a folder's host (`sven rc --serve-local`) listens where its clients
//! look (`sven rc --endpoint`), confined or not. `sven/host/stop` stops it
//! for every client, whether or not it ever signed in. A confined host that
//! started signed out cannot read a sign-in saved after it started, so a
//! client that signed in with `sven auth login` stops it and starts a fresh
//! one, which reads the sign-in as it starts. Until the stop answers, the
//! client's start would join the host that is still signed out.

#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Bounds a wait for something that happens at once when the code is right,
/// so a slow machine is never mistaken for a defect.
const PATIENCE: Duration = Duration::from_secs(60);

fn sven(root: &Path, project: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sven"));
    command
        .arg("--state-root")
        .arg(root)
        .arg("rc")
        .args(args)
        // The stop does not depend on the confinement, which not every
        // kernel offers.
        .arg("--unconfined")
        .arg("--working-dir")
        .arg(project)
        .stdin(Stdio::null());
    command
}

fn endpoint(root: &Path, project: &Path) -> PathBuf {
    let out = sven(root, project, &["--endpoint"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

fn connect(socket: &Path, host: &mut Child) -> UnixStream {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Ok(stream) = UnixStream::connect(socket) {
            stream.set_read_timeout(Some(PATIENCE)).unwrap();
            return stream;
        }
        assert!(
            host.try_wait().unwrap().is_none(),
            "the host ended before it listened"
        );
        assert!(
            Instant::now() < until,
            "the host did not listen on {}",
            socket.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Sends request `id` and answers its response, skipping notifications.
fn request(
    to: &mut UnixStream,
    from: &mut BufReader<UnixStream>,
    id: u64,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let line =
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    writeln!(to, "{line}").unwrap();
    loop {
        let mut text = String::new();
        assert!(
            from.read_line(&mut text).unwrap() > 0,
            "the host closed the connection"
        );
        let message: serde_json::Value = serde_json::from_str(&text).unwrap();
        if message["id"] == id {
            return message;
        }
    }
}

#[test]
fn a_client_stops_a_folder_host_that_never_signed_in() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let socket = endpoint(root.path(), project.path());
    let mut host = sven(root.path(), project.path(), &["--serve-local"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut to = connect(&socket, &mut host);
    let mut from = BufReader::new(to.try_clone().unwrap());
    let hello = request(
        &mut to,
        &mut from,
        1,
        "initialize",
        serde_json::json!({ "protocolVersion": 1 }),
    );
    assert_eq!(
        hello["result"]["_meta"]["sven.host"]["state"], "signed_out",
        "{hello}"
    );

    let stopped = request(
        &mut to,
        &mut from,
        2,
        "_sven/host/stop",
        serde_json::json!({}),
    );
    assert!(
        stopped.get("error").is_none(),
        "the stop is accepted: {stopped}"
    );

    // Nothing answers on the folder's socket any more, while this client is
    // still connected: the next start makes a fresh host.
    eventually(
        "the folder's socket is free",
        || UnixStream::connect(&socket).is_err(),
        &mut host,
    );
    // Once its clients have heard the answer, the process ends.
    drop((to, from));
    eventually("the stopped host ended", || false, &mut host);
    assert!(host.wait().unwrap().success());
}

/// Waits until `done` holds or `host` ends (which ends the wait when `done`
/// is about the host ending), within [`PATIENCE`].
fn eventually(what: &str, mut done: impl FnMut() -> bool, host: &mut Child) {
    let until = Instant::now() + PATIENCE;
    while !done() {
        if host.try_wait().unwrap().is_some() {
            return;
        }
        if Instant::now() >= until {
            host.kill().unwrap();
            panic!("{what}: not within {} s", PATIENCE.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A person's own sven (no `--state-root`), confined: the folder's host
/// listens where `sven rc --endpoint`, which every client asks, says, not in
/// the private temporary directory it confines itself to.
#[test]
fn a_confined_folder_host_listens_where_its_clients_look() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let person = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sven"));
        command
            .arg("rc")
            .args(args)
            .arg("--working-dir")
            .arg(project.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("XDG_DATA_HOME", home.path().join(".local/share"))
            .env("XDG_STATE_HOME", home.path().join(".local/state"))
            .env("XDG_CACHE_HOME", home.path().join(".cache"))
            .stdin(Stdio::null());
        command
    };
    let out = person(&["--endpoint"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let socket = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
    let log = home.path().join("host.log");
    let mut host = person(&["--serve-local"])
        .stdout(std::fs::File::create(&log).unwrap())
        .stderr(std::fs::File::options().append(true).open(&log).unwrap())
        .spawn()
        .unwrap();

    let until = Instant::now() + PATIENCE;
    while UnixStream::connect(&socket).is_err() {
        if let Some(status) = host.try_wait().unwrap() {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            // A kernel without Landlock: sven refuses to start confined,
            // which `rc_confinement` covers; there is no host to look for.
            if !said.contains("Confined to") {
                eprintln!("this kernel cannot confine sven rc: {said}");
                return;
            }
            panic!(
                "the host ended ({status}) and never listened on {}: {said}",
                socket.display()
            );
        }
        if Instant::now() >= until {
            host.kill().unwrap();
            panic!("the host does not listen on {}", socket.display());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    host.kill().unwrap();
    host.wait().unwrap();
}
