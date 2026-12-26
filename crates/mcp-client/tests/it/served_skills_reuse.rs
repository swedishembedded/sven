// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a host that opens many sessions reads the skills its server offers
//! once, not once per session. Within the window the host chose, a session
//! reuses the skills already written; sessions that start together share one
//! read, not one each; a session after the window reads again, so what the
//! server stopped offering is gone; a read that failed is not remembered; and
//! a window of nothing reads every time, as a one-shot run does.
//!
//! Swedish Embedded AB implements solutions for starting an agent's first
//! answer without waiting on a service for what it already has for its
//! clients. If your team needs expertise in MCP integrations then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_mcp_client::served_cache::ServedSkills;
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use tokio::sync::mpsc;

use super::served_skills::serve;

const FILES: [(&str, &str); 2] = [
    (
        "skill://review/SKILL.md",
        "---\nname: review\ndescription: Review.\n---\nRead.\n",
    ),
    ("skill://review/references/guide.md", "The guide."),
];

struct Host {
    manager: Arc<McpManager>,
    offered: Arc<Mutex<Vec<(String, String)>>>,
    reads: Arc<AtomicUsize>,
    dir: tempfile::TempDir,
    _server: sven_test_support::http::Server,
}

impl Host {
    async fn start() -> Self {
        let offered: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(
            FILES
                .iter()
                .map(|(u, t)| (u.to_string(), t.to_string()))
                .collect(),
        ));
        let reads = Arc::new(AtomicUsize::new(0));
        let (server, url) = serve(Arc::clone(&offered), Arc::clone(&reads));
        let dir = tempfile::tempdir().unwrap();
        let (events, _) = mpsc::channel(64);
        let config = McpServerConfig {
            transport: McpTransport::Http {
                url,
                headers: HashMap::new(),
            },
            timeout_secs: 10,
            ..McpServerConfig::default()
        };
        let manager = McpManager::with_token_store(
            [("connectors".to_string(), config)].into_iter().collect(),
            events,
            false,
            TokenStore::new(dir.path().join("t.json")),
        );
        manager.connect("connectors").await.unwrap();
        Self {
            manager,
            offered,
            reads,
            dir,
            _server: server,
        }
    }

    fn skills(&self, reuse: Duration) -> ServedSkills {
        ServedSkills::new(self.dir.path().join("served"), reuse)
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_within_the_window_reuses_the_skills_already_read() {
    let host = Host::start().await;
    let skills = host.skills(Duration::from_secs(60));

    assert_eq!(skills.ensure(&host.manager, "connectors").await.unwrap(), 2);
    assert_eq!(host.reads(), 2);
    assert_eq!(skills.ensure(&host.manager, "connectors").await.unwrap(), 2);
    assert_eq!(host.reads(), 2, "the second session read nothing");
    assert!(skills.dir().join("review/SKILL.md").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_that_start_together_share_one_read() {
    let host = Host::start().await;
    let skills = host.skills(Duration::from_secs(60));

    let together =
        futures::future::join_all((0..4).map(|_| skills.ensure(&host.manager, "connectors"))).await;

    assert!(together.iter().all(|r| *r.as_ref().unwrap() == 2));
    assert_eq!(host.reads(), 2, "one read of two files, not four");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_after_the_window_reads_again_and_drops_what_the_server_withdrew() {
    let host = Host::start().await;
    let skills = host.skills(Duration::from_millis(50));
    skills.ensure(&host.manager, "connectors").await.unwrap();

    *host.offered.lock().unwrap() = vec![FILES[0]]
        .into_iter()
        .map(|(u, t)| (u.into(), t.into()))
        .collect();
    tokio::time::sleep(Duration::from_millis(120)).await;

    assert_eq!(skills.ensure(&host.manager, "connectors").await.unwrap(), 1);
    assert!(!skills.dir().join("review/references").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_of_nothing_reads_for_every_session() {
    let host = Host::start().await;
    let skills = host.skills(Duration::ZERO);

    skills.ensure(&host.manager, "connectors").await.unwrap();
    skills.ensure(&host.manager, "connectors").await.unwrap();

    assert_eq!(host.reads(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_failed_is_tried_again_by_the_next_session() {
    let host = Host::start().await;
    let skills = host.skills(Duration::from_secs(60));

    assert!(skills
        .ensure(&host.manager, "no-such-server")
        .await
        .is_err());
    assert_eq!(skills.ensure(&host.manager, "connectors").await.unwrap(), 2);
}
