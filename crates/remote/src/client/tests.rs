// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The HTTP client's tests: discovery, the command stream and event uploads.

use super::*;

use futures::StreamExt;
use sven_control::remote::{EventBatch, RemoteDiscovery};
use sven_test_support::http::{Response, Server};

use super::discovery::same_origin;
use super::environment::decode_command;

/// A host's uploads go compressed once the server says it takes gzip, and
/// plainly again, for good, once one is refused (415): an older server
/// is never sent a body it cannot read.
#[tokio::test]
async fn event_uploads_go_compressed_once_the_server_takes_them() {
    let server = Server::start(|request| {
        let status = if request.header("content-encoding").is_some() {
            415
        } else {
            200
        };
        Response::new(status).header("Accept-Encoding", "zstd, gzip")
    });
    let base = server.url();
    let client = RemoteClient::new(&format!("{base}/api"), "token").unwrap();
    let batch: EventBatch =
        serde_json::from_value(serde_json::json!({ "run": Uuid::nil() })).unwrap();
    client.post_events(&batch).await.unwrap();
    client.post_events(&batch).await.unwrap();
    client.post_events(&batch).await.unwrap();
    let got: Vec<Option<String>> = server
        .requests()
        .iter()
        .map(|request| request.header("content-encoding").map(str::to_owned))
        .collect();
    assert_eq!(
        got,
        [None, Some("gzip".to_string()), None, None],
        "plain, then compressed (refused) and sent again plainly, then plainly for good"
    );
}

/// Nothing a sign-in sends goes off the server's origin: the control and
/// model APIs, the MCP endpoint and where its tokens are traded.
#[test]
fn every_url_a_sign_in_sends_to_is_on_the_servers_origin() {
    let found = |mcp_token_url: &str| -> RemoteDiscovery {
        serde_json::from_value(serde_json::json!({
            "protocol_version": 1,
            "authorize_url": "https://s/connect",
            "control_url": "https://s/api/workspace",
            "openai_base_url": "https://s/v1",
            "mcp_url": "https://s/api/mcp",
            "mcp_token_url": mcp_token_url,
        }))
        .unwrap()
    };
    assert!(ensure_on_server("https://s", &found("https://s/api/mcp/token"), &[], "it").is_ok());
    let refused =
        ensure_on_server("https://s", &found("https://evil.example/token"), &[], "it").unwrap_err();
    assert!(refused.to_string().contains("mcp_token_url"), "{refused}");
    assert!(ensure_on_server(
        "https://s",
        &found("https://s/t"),
        &[("device_token_url", "https://x/t")],
        "it"
    )
    .is_err());
}

#[test]
fn a_bare_address_gets_the_scheme_its_host_needs() {
    assert_eq!(
        normalize_server("localhost:3000").unwrap(),
        "http://localhost:3000"
    );
    assert_eq!(
        normalize_server("127.0.0.1:3000/").unwrap(),
        "http://127.0.0.1:3000"
    );
    assert_eq!(
        normalize_server("example.com").unwrap(),
        "https://example.com"
    );
    assert_eq!(
        normalize_server("https://example.com/").unwrap(),
        "https://example.com"
    );
    assert!(normalize_server("ftp://example.com").is_err());
}

#[test]
fn an_unreadable_command_still_says_where_it_was() {
    let poison = decode_command(r#"{"seq":7,"command":{"type":"from_the_future"}}"#).unwrap_err();
    assert_eq!(
        poison.downcast_ref::<UnreadableCommand>().unwrap().seq,
        Some(7)
    );
    let garbage = decode_command("{").unwrap_err();
    assert_eq!(
        garbage.downcast_ref::<UnreadableCommand>().unwrap().seq,
        None
    );
    assert!(decode_command(r#"{"seq":1,"command":{"type":"list_slash_commands"}}"#).is_ok());
}

#[test]
fn plain_http_is_for_this_machine_only() {
    for local in [
        "http://localhost:3000",
        "http://127.0.0.1:3000",
        "http://127.1.2.3",
        "http://[::1]:3000",
        "[::1]:3000",
    ] {
        assert!(normalize_server(local).is_ok(), "{local}");
    }
    for remote in [
        "http://example.com",
        "http://192.168.1.5:3000",
        "http://localhost.example.com",
        "http://127.0.0.1.example.com",
        "http://localhost@evil.example",
    ] {
        assert!(normalize_server(remote).is_err(), "{remote}");
    }
}

#[test]
fn only_the_servers_own_origin_is_the_servers() {
    assert!(same_origin("https://s.example", "https://s.example/api"));
    assert!(same_origin("https://s.example", "https://s.example:443/v1"));
    for other in [
        "http://s.example/api",
        "https://evil.example/api",
        "https://s.example:8443/api",
        "https://s.example.evil.example/api",
        "not a url",
    ] {
        assert!(!same_origin("https://s.example", other), "{other}");
    }
    assert!(normalize_server("  ").is_err());
}

/// A server that answers a request with an event stream's head and then
/// `parts`, each after its delay, and then holds the connection open without
/// a word: what a dead peer behind a NAT or a stopped proxy looks like. With
/// no `parts` it never answers at all. Its address.
fn server_writing(parts: Option<Vec<(Duration, &'static str)>>) -> (Server, String) {
    let response = match parts {
        None => Response::silent(),
        Some(parts) => Response::new(200)
            .header("content-type", "text/event-stream")
            .timeline(
                parts
                    .into_iter()
                    .map(|(delay, text)| (delay, text.as_bytes().to_vec()))
                    .collect(),
            )
            .held_open(),
    };
    let server = Server::reply(response);
    let url = format!("{}/api/workspace", server.url());
    (server, url)
}

const KEEPALIVE: &str = ": keep-alive\n\n";
const NOW: Duration = Duration::ZERO;

fn stream_limits() -> StreamLimits {
    StreamLimits {
        open: Duration::from_millis(300),
        idle: Duration::from_millis(300),
    }
}

/// A server that takes the request and never answers is given up on, so
/// the host reconnects instead of waiting on it for good.
#[tokio::test]
async fn a_command_stream_that_never_opens_is_given_up_on() {
    let (_server, url) = server_writing(None);
    let client = RemoteClient::new(&url, "t").unwrap();
    let opened = tokio::time::timeout(
        Duration::from_secs(15),
        client.commands_within(0, stream_limits()),
    )
    .await
    .expect("the wait for the stream to open is bounded");
    assert!(opened.is_err());
}

/// A stream that goes silent, keepalives included, ends with an error, so
/// the host's loop reconnects instead of waiting on a dead connection.
#[tokio::test]
async fn a_command_stream_that_goes_silent_ends() {
    let (_server, url) = server_writing(Some(vec![(NOW, KEEPALIVE)]));
    let client = RemoteClient::new(&url, "t").unwrap();
    let stream = client.commands_within(0, stream_limits()).await.unwrap();
    futures::pin_mut!(stream);
    let next = tokio::time::timeout(Duration::from_secs(15), stream.next())
        .await
        .expect("a silent stream ends");
    assert!(matches!(next, Some(Err(_))), "{next:?}");
}

/// Keepalives are not commands, but they prove the server is there: a
/// stream that carries only keepalives for longer than the idle limit
/// stays open, and delivers the command that follows.
#[tokio::test]
async fn keepalives_hold_a_quiet_command_stream_open() {
    let tick = Duration::from_millis(100);
    let (_server, url) = server_writing(Some(vec![
        (tick, KEEPALIVE),
        (tick, KEEPALIVE),
        (tick, KEEPALIVE),
        (tick, KEEPALIVE),
        (tick, KEEPALIVE),
        (
            tick,
            "data: {\"seq\":3,\"command\":{\"type\":\"list_slash_commands\"}}\n\n",
        ),
    ]));
    let client = RemoteClient::new(&url, "t").unwrap();
    let stream = client.commands_within(0, stream_limits()).await.unwrap();
    futures::pin_mut!(stream);
    let next = tokio::time::timeout(Duration::from_secs(15), stream.next())
        .await
        .expect("the command arrives");
    assert_eq!(next.unwrap().unwrap().seq, 3);
}

/// What the fake server saw of an upload: each request's method and path,
/// and the bytes the store was sent.
#[derive(Debug, Default)]
struct UploadSeen {
    requests: Vec<String>,
    stored: Vec<u8>,
}

/// A server that declares, stores (as a presigned PUT does: it refuses a
/// body without a length) and completes uploads; `store_status` is what the
/// store answers.
fn upload_server(store_status: u16) -> (Server, std::sync::Arc<std::sync::Mutex<UploadSeen>>) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(UploadSeen::default()));
    let record = seen.clone();
    let server = Server::start(move |request| {
        let (method, path) = (request.method.as_str(), request.path.as_str());
        record
            .lock()
            .unwrap()
            .requests
            .push(format!("{method} {path}"));
        let chunked = request
            .header("transfer-encoding")
            .is_some_and(|v| v.contains("chunked"));
        if method == "PUT" && (chunked || request.header("content-length").is_none()) {
            return Response::json(411, "");
        }
        let origin = format!("http://{}", request.header("host").unwrap_or_default());
        match (method, path) {
            // A share of bytes the conversation already has: that file.
            (
                "POST",
                "/api/conversations/00000000-0000-0000-0000-000000000000/files?origin=shared",
            ) => Response::json(200, r#"{"file":{"uri":"mcp-file://files/f-0"}}"#),
            ("POST", "/api/conversations/00000000-0000-0000-0000-000000000000/files") => {
                Response::json(
                    201,
                    format!(
                        r#"{{"file":{{"uri":"mcp-file://files/f-1"}},"upload":{{"url":"{origin}/store","headers":{{}}}}}}"#
                    ),
                )
            }
            ("PUT", "/store") => {
                record.lock().unwrap().stored = request.body.clone();
                Response::json(store_status, "")
            }
            _ => Response::json(200, "{}"),
        }
    });
    (server, seen)
}

#[tokio::test]
async fn a_file_is_streamed_to_the_store_with_its_length_and_completed() {
    let (server, seen) = upload_server(200);
    let base = server.url();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.json");
    let content: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &content).unwrap();
    let client = RemoteClient::new(&format!("{base}/api"), "token").unwrap();
    let source = UploadSource::open(&path, "application/json").unwrap();
    let id = client
        .upload_to_conversation(Uuid::nil(), source)
        .await
        .unwrap();
    assert_eq!(id, "f-1");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.stored, content,
        "the store got every byte, with its length"
    );
    assert!(
        seen.requests
            .iter()
            .any(|r| r.ends_with("/files/f-1/complete")),
        "{:?}",
        seen.requests
    );
    assert!(
        !seen.requests.iter().any(|r| r.starts_with("DELETE")),
        "{:?}",
        seen.requests
    );
}

#[tokio::test]
async fn an_upload_the_store_refuses_is_taken_back() {
    let (server, seen) = upload_server(403);
    let base = server.url();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "x").unwrap();
    let client = RemoteClient::new(&format!("{base}/api"), "token").unwrap();
    let source = UploadSource::open(&path, "text/plain").unwrap();
    assert!(client
        .upload_to_conversation(Uuid::nil(), source)
        .await
        .is_err());
    // The taking back runs beside the caller: wait for it, as long as a
    // loaded host needs.
    for _ in 0..3000 {
        if seen
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|r| r.starts_with("DELETE"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let seen = seen.lock().unwrap();
    assert!(
        seen.requests.iter().any(
            |r| r == "DELETE /api/conversations/00000000-0000-0000-0000-000000000000/files/f-1"
        ),
        "{:?}",
        seen.requests
    );
    assert!(!seen.requests.iter().any(|r| r.ends_with("/complete")));
}

#[tokio::test]
async fn a_share_says_so_and_bytes_already_shared_are_not_sent_again() {
    let (server, seen) = upload_server(200);
    let base = server.url();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.pdf");
    std::fs::write(&path, "%PDF-1.7").unwrap();
    let client = RemoteClient::new(&format!("{base}/api"), "token").unwrap();
    let source = UploadSource::open(&path, "application/pdf").unwrap();
    let id = client
        .share_to_conversation(Uuid::nil(), source)
        .await
        .unwrap();
    assert_eq!(id, "f-0", "the file the conversation already has");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.requests,
        ["POST /api/conversations/00000000-0000-0000-0000-000000000000/files?origin=shared"],
        "declared as a share, and nothing uploaded or completed"
    );
}

/// A host attached to a server that answers `usage` to its usage reports.
async fn reporting_client(
    usage: u16,
) -> (
    Server,
    RemoteClient,
    Uuid,
    Uuid,
    sven_control::remote::UsageReport,
) {
    let environment = Uuid::from_u128(7);
    let server = Server::start(move |request| {
        if request.path.starts_with("/api/environment/usage") {
            Response::new(usage)
        } else {
            Response::json(200, format!(r#"{{"environment_id":"{environment}"}}"#))
        }
    });
    let mut client = RemoteClient::new(&format!("{}/api", server.url()), "secret-token").unwrap();
    let run = Uuid::from_u128(9);
    client
        .attach_environment("/work", run, sven_control::HostOffers::default())
        .await
        .unwrap();
    let report = sven_control::remote::UsageReport {
        cpu_millicores: 1500,
        cpu_capacity_millicores: 8000,
        memory_bytes: 3 << 30,
        memory_capacity_bytes: 16 << 30,
        disk_used_bytes: 40 << 30,
        disk_capacity_bytes: 500 << 30,
    };
    (server, client, environment, run, report)
}

/// The contract with the server: a POST to `environment/usage` with the
/// environment and run of the host's other requests, its bearer key, and the
/// six figures as JSON.
#[tokio::test]
async fn a_usage_report_is_posted_as_the_server_reads_it() {
    let (server, client, environment, run, report) = reporting_client(204).await;
    assert_eq!(
        client.report_usage(&report).await.unwrap(),
        crate::usage::Delivery::Accepted
    );
    let request = server.requests().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.path,
        format!("/api/environment/usage?environment={environment}&run={run}")
    );
    assert_eq!(request.header("authorization"), Some("Bearer secret-token"));
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "cpu_millicores": 1500,
            "cpu_capacity_millicores": 8000,
            "memory_bytes": 3_221_225_472_u64,
            "memory_capacity_bytes": 17_179_869_184_u64,
            "disk_used_bytes": 42_949_672_960_u64,
            "disk_capacity_bytes": 536_870_912_000_u64,
        })
    );
}

/// An older server has no such route: that is a "no", not a failure.
#[tokio::test]
async fn a_server_without_the_route_is_told_apart_from_one_that_failed() {
    for status in [404, 405] {
        let (_server, client, _, _, report) = reporting_client(status).await;
        assert_eq!(
            client.report_usage(&report).await.unwrap(),
            crate::usage::Delivery::Unsupported,
            "{status}"
        );
    }
    for status in [401, 500, 503] {
        let (_server, client, _, _, report) = reporting_client(status).await;
        assert!(client.report_usage(&report).await.is_err(), "{status}");
    }
}
