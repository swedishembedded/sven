// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A host on a person's own computer reports its machine's load to the
//! server once attached: a real host connected to a scripted server, which
//! reads the report as the server's contract names it.
//!
//! Swedish Embedded AB implements solutions for showing what an agent's
//! machine has left to give it, for its clients. If your team needs expertise
//! in resource accounting for remote agent hosts then you can procure our
//! services by sending an email to info@swedishembedded.com.

// The load is measured on Linux alone.
#![cfg(target_os = "linux")]

mod support;

use support::{start_host_reporting, Server};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attached_host_reports_the_load_of_its_machine() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let login = sven_remote::RemoteLogin {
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
    };
    let _link = start_host_reporting(
        login,
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
        true,
    )
    .await
    .unwrap();

    // The first report waits out its measuring interval (a few seconds, in
    // real time: this host has no injected clock), so the deadline is wide.
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        while server.usage.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the host reports its load");
    let (target, body) = server.usage.lock().unwrap()[0].clone();
    assert!(
        target.starts_with("/api/environment/usage?environment=") && target.contains("&run="),
        "{target}"
    );
    for field in [
        "cpu_millicores",
        "cpu_capacity_millicores",
        "memory_bytes",
        "memory_capacity_bytes",
        "disk_used_bytes",
        "disk_capacity_bytes",
    ] {
        assert!(body[field].is_u64(), "{field}: {body}");
    }
    assert!(body["memory_capacity_bytes"].as_u64().unwrap() > 0);
    assert!(body["cpu_capacity_millicores"].as_u64().unwrap() >= 1000);
}
