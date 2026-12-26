// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the skills a server offers as `skill://` resources are written into
//! a directory of their own, as the files of skill directories; a resource
//! whose path climbs out is not written; a second sync replaces the first,
//! so a skill the server stopped offering is gone; and the files are read
//! together, not one after another, because a session waits for them before
//! it starts its first turn.
//!
//! Swedish Embedded AB implements solutions for distributing agent skills
//! from a service to every agent of its users for its clients. If your team
//! needs expertise in MCP integrations then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::json;
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use sven_test_support::http::Server;
use tokio::sync::mpsc;

use super::rpc::{rpc_body, rpc_reply};

/// A server over plain HTTP whose resources are `offered` (uri to text), and
/// the URL of its MCP endpoint. `reads` counts the files it is asked for.
pub(super) fn serve(
    offered: Arc<Mutex<Vec<(String, String)>>>,
    reads: Arc<AtomicUsize>,
) -> (Server, String) {
    let server = Server::start(move |http| {
        let request = rpc_body(http);
        let offered = offered.lock().unwrap().clone();
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => Some(json!({
                "protocolVersion": "2025-11-25",
                "capabilities": { "tools": {}, "resources": {} },
                "serverInfo": { "name": "skills", "version": "1" },
            })),
            "tools/list" => Some(json!({ "tools": [] })),
            "resources/list" => Some(json!({ "resources": offered.iter().map(|(uri, _)| json!({
                "uri": uri, "name": uri, "mimeType": "text/markdown",
            })).collect::<Vec<_>>() })),
            "resources/read" => {
                reads.fetch_add(1, Ordering::SeqCst);
                let uri = request["params"]["uri"].as_str().unwrap_or_default();
                offered.iter().find(|(u, _)| u == uri).map(|(u, text)| {
                    json!({
                        "contents": [{ "uri": u, "mimeType": "text/markdown", "text": text }],
                    })
                })
            }
            _ => None,
        };
        rpc_reply(&request, result.map(|result| ("result", result)))
    });
    let url = format!("{}/mcp", server.url());
    (server, url)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_servers_skills_are_written_as_skill_directories_and_replaced_on_the_next_sync() {
    let offered = Arc::new(Mutex::new(vec![
        ("skill://case-manager/SKILL.md".to_string(), "---\nname: case-manager\ndescription: Interview for a case.\n---\nAsk what is missing.\n".to_string()),
        ("skill://case-manager/references/intake.md".to_string(), "Slots first.".to_string()),
        ("skill://../escape/SKILL.md".to_string(), "never written".to_string()),
        ("file:///etc/passwd".to_string(), "not a skill".to_string()),
    ]));
    let (_server, url) = serve(Arc::clone(&offered), Arc::default());
    let home = tempfile::tempdir().unwrap();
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
        TokenStore::new(home.path().join("t.json")),
    );
    manager.connect("connectors").await.unwrap();

    let dest = home.path().join("served-skills").join("connectors");
    assert_eq!(
        manager
            .sync_served_skills("connectors", &dest)
            .await
            .unwrap(),
        2
    );
    assert!(dest.join("case-manager/SKILL.md").is_file());
    assert_eq!(
        std::fs::read_to_string(dest.join("case-manager/references/intake.md")).unwrap(),
        "Slots first."
    );
    assert!(
        !home.path().join("served-skills/escape").exists(),
        "a path that climbs out is not written"
    );

    // The server stops offering it: the next sync removes it.
    *offered.lock().unwrap() = vec![(
        "skill://review/SKILL.md".to_string(),
        "---\nname: review\ndescription: Review.\n---\nRead.\n".to_string(),
    )];
    assert_eq!(
        manager
            .sync_served_skills("connectors", &dest)
            .await
            .unwrap(),
        1
    );
    assert!(!dest.join("case-manager").exists());
    assert!(dest.join("review/SKILL.md").is_file());
}

/// Reads in flight at once, and the most there ever were. A read waits for
/// the others to arrive, so a client that asks one at a time sees each wait
/// out `PATIENCE` and the test fails; a client that asks together never waits.
#[derive(Default)]
struct Meeting {
    state: Mutex<(usize, usize)>,
    arrived: Condvar,
}

/// Longer than any honest scheduling delay, shorter than the client's timeout.
const PATIENCE: Duration = Duration::from_secs(5);

impl Meeting {
    fn read(&self, expect: usize) {
        let mut state = self.state.lock().unwrap();
        state.0 += 1;
        state.1 = state.1.max(state.0);
        self.arrived.notify_all();
        let (mut state, _) = self
            .arrived
            .wait_timeout_while(state, PATIENCE, |s| s.1 < expect)
            .unwrap();
        state.0 -= 1;
    }

    fn most_at_once(&self) -> usize {
        self.state.lock().unwrap().1
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_servers_skill_files_are_read_together_not_one_after_another() {
    const FILES: usize = 4;
    let meeting = Arc::new(Meeting::default());
    let server = {
        let meeting = Arc::clone(&meeting);
        Server::start(move |http| {
            let request = rpc_body(http);
            let result = match request["method"].as_str().unwrap_or_default() {
                "initialize" => Some(json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {}, "resources": {} },
                    "serverInfo": { "name": "skills", "version": "1" },
                })),
                "tools/list" => Some(json!({ "tools": [] })),
                "resources/list" => Some(json!({ "resources": (0..FILES).map(|i| json!({
                    "uri": format!("skill://s{i}/SKILL.md"), "name": i.to_string(),
                })).collect::<Vec<_>>() })),
                "resources/read" => {
                    meeting.read(FILES);
                    let uri = request["params"]["uri"].as_str().unwrap_or_default();
                    Some(json!({ "contents": [{ "uri": uri, "text": "body" }] }))
                }
                _ => None,
            };
            rpc_reply(&request, result.map(|result| ("result", result)))
        })
    };
    let home = tempfile::tempdir().unwrap();
    let (events, _) = mpsc::channel(64);
    let config = McpServerConfig {
        transport: McpTransport::Http {
            url: format!("{}/mcp", server.url()),
            headers: HashMap::new(),
        },
        timeout_secs: 30,
        ..McpServerConfig::default()
    };
    let manager = McpManager::with_token_store(
        [("connectors".to_string(), config)].into_iter().collect(),
        events,
        false,
        TokenStore::new(home.path().join("t.json")),
    );
    manager.connect("connectors").await.unwrap();

    let dest = home.path().join("served-skills");
    assert_eq!(
        manager
            .sync_served_skills("connectors", &dest)
            .await
            .unwrap(),
        FILES
    );
    assert_eq!(meeting.most_at_once(), FILES);
    for i in 0..FILES {
        assert!(dest.join(format!("s{i}/SKILL.md")).is_file());
    }
}
