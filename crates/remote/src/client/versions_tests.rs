// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a publication is a version only after the server verified the bytes
//! and the digest it answers is the file's; a fetched version is a file only
//! when its bytes hash to the digest the server names.

use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use sven_test_support::http::{Response, Server};

use super::*;

const CONVERSATION: &str = "00000000-0000-0000-0000-000000000000";

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn file(dir: &tempfile::TempDir, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join("report.md");
    std::fs::write(&path, bytes).unwrap();
    path
}

const STEP: VersionedFile<'static> = VersionedFile {
    path: "out/report.md",
    run: "run-1",
    step: "publish",
    attempt: 1,
};

/// What the emulated server saw, in order.
#[derive(Default)]
struct Seen {
    requests: Vec<String>,
    declared: Option<serde_json::Value>,
    stored: Vec<u8>,
}

/// A server that numbers a version only when the stored bytes hash to the
/// digest declared (`400 invalid` otherwise), and answers `lie` as the
/// version's digest when it is given one.
fn publishing_server(store: &[u8], lie: Option<&'static str>) -> (Server, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let record = Arc::clone(&seen);
    let store = store.to_vec();
    let server = Server::start(move |request| {
        let mut seen = record.lock().unwrap();
        seen.requests
            .push(format!("{} {}", request.method, request.path));
        let origin = format!("http://{}", request.header("host").unwrap_or_default());
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", p) if p.ends_with("/files?origin=shared") => {
                seen.declared = serde_json::from_slice(&request.body).ok();
                Response::json(
                    201,
                    format!(
                        r#"{{"file":{{"uri":"mcp-file://files/f-1"}},"upload":{{"url":"{origin}/store","headers":{{}}}}}}"#
                    ),
                )
            }
            ("PUT", "/store") => {
                seen.stored = if store.is_empty() {
                    request.body.clone()
                } else {
                    store.clone()
                };
                Response::json(200, "")
            }
            ("POST", p) if p.ends_with("/files/f-1/complete") => {
                let declared = seen.declared.clone().unwrap();
                if hex(&seen.stored) != declared["sha256"].as_str().unwrap() {
                    return Response::json(400, r#"{"error":"digest mismatch","code":"invalid"}"#);
                }
                let digest = lie.map_or_else(|| hex(&seen.stored), str::to_string);
                Response::json(
                    200,
                    format!(
                        r#"{{"file":{{"uri":"mcp-file://files/f-1"}},"version":{{"id":"v-7","artifact":"a-1","number":1,"path":"out/report.md","digest":{{"algorithm":"sha-256","value":"{digest}"}},"state":"available"}}}}"#
                    ),
                )
            }
            _ => Response::json(404, "{}"),
        }
    });
    (server, seen)
}

fn client(server: &Server) -> RemoteClient {
    RemoteClient::new(&format!("{}/api", server.url()), "key").unwrap()
}

#[tokio::test]
async fn a_publication_is_declared_with_its_path_and_step_and_is_a_version_after_verification() {
    let (server, seen) = publishing_server(b"", None);
    let dir = tempfile::tempdir().unwrap();
    let path = file(&dir, b"# report");
    let version = client(&server)
        .publish_version(Uuid::nil(), &path, "text/markdown", &STEP)
        .await
        .unwrap();
    assert_eq!(
        version,
        PublishedVersion {
            id: "v-7".into(),
            digest: hex(b"# report")
        }
    );
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.declared.clone().unwrap(),
        serde_json::json!({
            "name": "report.md", "mimeType": "text/markdown", "size": 8,
            "sha256": hex(b"# report"), "path": "out/report.md",
            "producer": {"run": "run-1", "step": "publish", "attempt": 1}
        })
    );
    assert_eq!(
        seen.requests,
        [
            format!("POST /api/conversations/{CONVERSATION}/files?origin=shared"),
            "PUT /store".to_string(),
            format!("POST /api/conversations/{CONVERSATION}/files/f-1/complete"),
        ],
        "declared, stored, then completed: the version exists after the last"
    );
}

#[tokio::test]
async fn a_store_that_kept_other_bytes_makes_no_version() {
    let (server, _) = publishing_server(b"tampered", None);
    let dir = tempfile::tempdir().unwrap();
    let path = file(&dir, b"# report");
    let error = client(&server)
        .publish_version(Uuid::nil(), &path, "text/markdown", &STEP)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("digest mismatch"),
        "{error:#}"
    );
}

#[tokio::test]
async fn a_version_whose_digest_is_not_the_files_is_refused() {
    let (server, _) = publishing_server(b"", Some("deadbeef"));
    let dir = tempfile::tempdir().unwrap();
    let path = file(&dir, b"# report");
    let error = client(&server)
        .publish_version(Uuid::nil(), &path, "text/markdown", &STEP)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("deadbeef"), "{error:#}");
}

#[tokio::test]
async fn a_server_that_answers_no_version_keeps_none() {
    let server = Server::start(|request| {
        let origin = format!("http://{}", request.header("host").unwrap_or_default());
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", p) if p.ends_with("/files?origin=shared") => Response::json(
                201,
                format!(
                    r#"{{"file":{{"uri":"mcp-file://files/f-1"}},"upload":{{"url":"{origin}/store","headers":{{}}}}}}"#
                ),
            ),
            _ => Response::json(200, "{}"),
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let path = file(&dir, b"# report");
    let error = client(&server)
        .publish_version(Uuid::nil(), &path, "text/markdown", &STEP)
        .await
        .unwrap_err();
    assert!(error.is::<VersionsUnavailable>(), "{error:#}");
}

/// A server that resolves version `v-7` to a download of `served`, whose
/// digest it states as that of `claimed`.
fn resolving_server(claimed: &'static [u8], served: &'static [u8]) -> Server {
    Server::start(move |request| {
        let origin = format!("http://{}", request.header("host").unwrap_or_default());
        match request.path.as_str() {
            p if p.ends_with("/artifacts/v-7") => Response::json(
                200,
                format!(
                    r#"{{"version":{{"id":"v-7","name":"spec.pdf","size":{},"digest":{{"algorithm":"sha-256","value":"{}"}}}},"download":{{"method":"GET","url":"{origin}/blob","expiresAt":"2026-12-24T12:00:00Z"}}}}"#,
                    claimed.len(),
                    hex(claimed)
                ),
            ),
            "/blob" => Response::new(200).body(served.to_vec()),
            p if p.ends_with("/artifacts/v-9") => Response::json(
                404,
                r#"{"error":"no such version","code":"version_not_found"}"#,
            ),
            _ => Response::json(404, "{}"),
        }
    })
}

#[tokio::test]
async fn a_version_is_fetched_by_id_into_a_file_of_the_digest_it_named() {
    let server = resolving_server(b"%PDF", b"%PDF");
    let dir = tempfile::tempdir().unwrap();
    let (path, digest) = client(&server)
        .fetch_version(Uuid::nil(), "v-7", dir.path())
        .await
        .unwrap();
    assert_eq!(digest, format!("sha256:{}", hex(b"%PDF")));
    assert_eq!(path, dir.path().join("v-7").join("spec.pdf"));
    assert_eq!(std::fs::read(path).unwrap(), b"%PDF");
}

#[tokio::test]
async fn a_download_that_is_not_the_version_is_refused_and_leaves_no_file() {
    let server = resolving_server(b"%PDF", b"other");
    let dir = tempfile::tempdir().unwrap();
    let error = client(&server)
        .fetch_version(Uuid::nil(), "v-7", dir.path())
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("digest"), "{error:#}");
    assert!(!dir.path().join("v-7").exists());
}

#[tokio::test]
async fn an_unknown_version_and_a_server_without_versions_are_told_apart() {
    let server = resolving_server(b"%PDF", b"%PDF");
    let dir = tempfile::tempdir().unwrap();
    let unknown = client(&server)
        .fetch_version(Uuid::nil(), "v-9", dir.path())
        .await
        .unwrap_err();
    let refused = unknown.downcast_ref::<ServerRefused>().unwrap();
    assert_eq!(refused.code.as_deref(), Some("version_not_found"));
    let older = client(&server)
        .fetch_version(Uuid::nil(), "v-1", dir.path())
        .await
        .unwrap_err();
    assert!(older.is::<VersionsUnavailable>(), "{older:#}");
    let hostile = client(&server)
        .fetch_version(Uuid::nil(), "../x", dir.path())
        .await
        .unwrap_err();
    assert!(format!("{hostile}").contains("cannot name a version"));
}

#[test]
fn a_version_is_saved_under_a_name_that_stays_in_its_directory() {
    assert_eq!(file_name(Some("../../etc/passwd")), "passwd");
    assert_eq!(file_name(Some("..")), "artifact");
    assert_eq!(file_name(None), "artifact");
}

#[test]
fn a_plain_share_is_declared_without_version_fields() {
    let plain = declaration("a.md", "text/markdown", 3, "ab", None);
    assert_eq!(
        plain,
        serde_json::json!({"name": "a.md", "mimeType": "text/markdown", "size": 3, "sha256": "ab"})
    );
}
