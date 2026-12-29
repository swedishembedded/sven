// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for starting a person's next
// conversation without repeating the work of the last for its clients. If
// your team needs expertise in latency engineering of agent hosts then you
// can procure our services by sending an email to info@swedishembedded.com.

//! Spec: the skills the signed-in server offers are read once for the
//! sessions of a host, not once per session, and every session still has
//! them.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use sven_mcp_client::served_cache::ServedSkills;

const SKILL: &str = "---\nname: review\ndescription: Review a change.\n---\nRead it.\n";

/// An MCP server with no tools and one skill, `review`; the number of skill
/// files it was asked for is counted in `reads`.
fn skill_server(reads: Arc<AtomicUsize>) -> (Server, String) {
    let server = Server::start(move |http| {
        let request: serde_json::Value = serde_json::from_slice(&http.body).unwrap_or_default();
        let result = match request["method"].as_str() {
            Some("initialize") => Some(serde_json::json!({
                "protocolVersion": request["params"]["protocolVersion"],
                "capabilities": { "tools": {}, "resources": {} },
                "serverInfo": { "name": "skills", "version": "1" },
            })),
            Some("tools/list") => Some(serde_json::json!({ "tools": [] })),
            Some("resources/list") => Some(serde_json::json!({
                "resources": [{ "uri": "skill://review/SKILL.md", "name": "review" }],
            })),
            Some("resources/read") => {
                reads.fetch_add(1, Ordering::SeqCst);
                Some(serde_json::json!({
                    "contents": [{ "uri": "skill://review/SKILL.md", "text": SKILL }],
                }))
            }
            _ => None,
        };
        match (http.method == "POST", request.get("id").cloned(), result) {
            (true, Some(id), result) => {
                let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": id });
                match result {
                    Some(result) => body["result"] = result,
                    None => {
                        body["error"] = serde_json::json!({ "code": -32601, "message": "unknown" });
                    }
                }
                Response::json(200, body)
            }
            (true, None, _) => Response::new(202),
            (false, _, _) => Response::new(405),
        }
    });
    let url = format!("{}/mcp", server.url());
    (server, url)
}

fn review_is_listed(controller: &sven_frontend::SessionController) -> bool {
    controller.tool_registry().get("skill").is_some()
        && controller
            .history()
            .iter()
            .filter_map(|m| m.as_text())
            .any(|text| text.contains("review"))
}

#[tokio::test]
async fn a_second_session_of_a_host_has_the_servers_skills_without_reading_them_again() {
    let dir = tempfile::tempdir().unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let (_server, url) = skill_server(Arc::clone(&reads));
    // Tools listed in full: the build waits for the server and reads its
    // skills then (a deferred session reads them when the servers settle).
    let mut first = idle_session(dir.path(), listed_in_full(&url), 15_000);
    Arc::get_mut(&mut first.context)
        .expect("the actor's context")
        .served_skills = Some(ServedSkills::new(
        dir.path().join("served"),
        Duration::from_secs(60),
    ));
    let mut second = SessionActor::new(Uuid::new_v4(), Arc::clone(&first.context), Arc::default());

    let opened_first = first.open_controller(mock_model()).await.expect("opens");
    assert_eq!(reads.load(Ordering::SeqCst), 1, "the first session reads");
    let opened_second = second.open_controller(mock_model()).await.expect("opens");

    assert_eq!(reads.load(Ordering::SeqCst), 1, "the second reads nothing");
    assert!(review_is_listed(&opened_first));
    assert!(review_is_listed(&opened_second), "and still has the skill");
}
