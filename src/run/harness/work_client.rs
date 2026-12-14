// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The worker's side of the run protocol's HTTP calls ([`sven_control::work`]):
//! every request with the run's token, a `409` read as [`Superseded`], files
//! moved by presigned transfer and checked against their digests, and a
//! boundary's uploads committed together.
//!
//! Swedish Embedded AB implements solutions for running agent workflows on
//! disposable workers without losing work for its clients. If your team
//! needs expertise in durable agent execution then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sven_control::work::{
    Commit, CommittedFile, Declared, FileRef, Granted, RunDescriptor, Transfer, UploadsGranted,
    UploadsRequest, WorkLogin,
};
use sven_sdk::HarnessCheckpoint;
use sven_tool_api::{OpenMode, PathScope};

/// The server answered 409: this worker no longer owns the run.
#[derive(Debug)]
pub(super) struct Superseded;

impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another worker owns this run now")
    }
}

impl std::error::Error for Superseded {}

#[derive(Clone)]
pub(super) struct Client {
    pub(super) http: reqwest::Client,
    pub(super) login: Arc<WorkLogin>,
}

impl Client {
    fn url(&self, endpoint: &str) -> String {
        format!("{}/{endpoint}", self.login.run_url.trim_end_matches('/'))
    }

    async fn answer<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
        match response.status().as_u16() {
            409 => Err(anyhow!(Superseded)),
            200..=299 => Ok(response.json().await?),
            status => bail!("the server answered {status}"),
        }
    }

    pub(super) async fn descriptor(&self) -> Result<RunDescriptor> {
        let response = self
            .http
            .get(self.url("descriptor"))
            .bearer_auth(&self.login.token)
            .send()
            .await?;
        Self::answer(response).await
    }

    pub(super) async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        endpoint: &str,
        body: &B,
    ) -> Result<T> {
        let response = self
            .http
            .post(self.url(endpoint))
            .bearer_auth(&self.login.token)
            .json(body)
            .send()
            .await?;
        Self::answer(response).await
    }

    pub(super) async fn fetch(&self, file: &FileRef) -> Result<Vec<u8>> {
        let bytes = self.transfer(&file.download, None).await?;
        if digest(&bytes) != file.sha256.trim_end_matches('=') {
            bail!("{} did not match its digest", file.name);
        }
        Ok(bytes)
    }

    pub(super) async fn transfer(
        &self,
        transfer: &Transfer,
        body: Option<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let method = reqwest::Method::from_bytes(transfer.method.as_bytes())?;
        let mut request = self.http.request(method, &transfer.url);
        for (name, value) in &transfer.headers {
            if !name.eq_ignore_ascii_case("content-length") {
                request = request.header(name, value);
            }
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request.send().await?;
        if !response.status().is_success() {
            bail!("the store answered {}", response.status());
        }
        Ok(response.bytes().await?.to_vec())
    }
}

pub(super) fn digest(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

/// `path` under `root`, refused when it climbs out.
pub(super) fn inside(root: &Path, path: &str) -> Result<PathBuf> {
    if path.is_empty() || path.starts_with('/') || path.split('/').any(|part| part == "..") {
        bail!("{path} is not a path inside the workspace");
    }
    Ok(root.join(path))
}

/// One of the run's records: its name ([`sven_control::work::RECORD_NAMES`])
/// and content.
pub(super) struct Record {
    pub(super) name: &'static str,
    pub(super) bytes: Vec<u8>,
}

fn declare(path: &str, bytes: &[u8], mime: &str) -> Declared {
    Declared {
        path: path.to_string(),
        size: bytes.len() as u64,
        sha256: digest(bytes),
        mime_type: mime.to_string(),
    }
}

fn record_type(name: &str) -> &'static str {
    if name.ends_with(".jsonl") {
        "application/jsonl"
    } else {
        "application/json"
    }
}

fn committed(grants: &[Granted]) -> Vec<CommittedFile> {
    grants
        .iter()
        .map(|grant| CommittedFile {
            path: grant.path.clone(),
            uri: grant.uri.clone(),
        })
        .collect()
}

/// Asks where `files`, `checkpoint` and `records` go, and uploads each: the
/// grants, in order, ready to be committed. A server that grants fewer than
/// were declared is refused.
async fn upload(
    client: &Client,
    files: Vec<(String, Vec<u8>)>,
    checkpoint: Option<Vec<u8>>,
    records: &[Record],
) -> Result<UploadsGranted> {
    let request = UploadsRequest {
        generation: client.login.generation,
        files: files
            .iter()
            .map(|(path, bytes)| declare(path, bytes, "application/octet-stream"))
            .collect(),
        checkpoint: checkpoint
            .as_ref()
            .map(|bytes| declare("checkpoint.json", bytes, "application/json")),
        records: records
            .iter()
            .map(|r| declare(r.name, &r.bytes, record_type(r.name)))
            .collect(),
    };
    let granted: UploadsGranted = client.post("uploads", &request).await?;
    if granted.files.len() != files.len()
        || granted.records.len() != records.len()
        || granted.checkpoint.is_some() != checkpoint.is_some()
    {
        bail!(
            "the server granted {} uploads for {} files and {} for {} records",
            granted.files.len(),
            files.len(),
            granted.records.len(),
            records.len()
        );
    }
    for (grant, (_, bytes)) in granted.files.iter().zip(files) {
        client.transfer(&grant.upload, Some(bytes)).await?;
    }
    for (grant, record) in granted.records.iter().zip(records) {
        client
            .transfer(&grant.upload, Some(record.bytes.clone()))
            .await?;
    }
    if let (Some(grant), Some(bytes)) = (&granted.checkpoint, checkpoint) {
        client.transfer(&grant.upload, Some(bytes)).await?;
    }
    Ok(granted)
}

/// Uploads a boundary's files (read from the workspace), `checkpoint` and
/// the run's `records` (revision 2; none for a server of revision 1), and
/// commits them together.
pub(super) async fn commit(
    client: &Client,
    workspace: &Path,
    task: Option<String>,
    paths: &[String],
    checkpoint: &HarnessCheckpoint,
    records: &[Record],
) -> Result<()> {
    // The workspace is written by the agent's confined processes: each file
    // is opened beneath it inside the kernel, so a link swapped in cannot make
    // this unconfined worker upload a file from outside it.
    let scope = PathScope::confined(workspace)?.race_free()?;
    let mut files = Vec::new();
    for path in paths {
        inside(workspace, path)?;
        let mut bytes = Vec::new();
        scope
            .open(path, OpenMode::Read)
            .map_err(anyhow::Error::from)
            .and_then(|mut file| Ok(std::io::Read::read_to_end(&mut file, &mut bytes)?))
            .with_context(|| format!("reading {path}"))?;
        files.push((path.clone(), bytes));
    }
    let granted = upload(
        client,
        files,
        Some(serde_json::to_vec(checkpoint)?),
        records,
    )
    .await?;
    let checkpoint = granted
        .checkpoint
        .ok_or_else(|| anyhow!("the server granted no checkpoint upload"))?;
    let _: Value = client
        .post(
            "commit",
            &Commit {
                generation: client.login.generation,
                task,
                files: committed(&granted.files),
                checkpoint_uri: checkpoint.uri,
                records: committed(&granted.records),
            },
        )
        .await?;
    Ok(())
}

/// Uploads the run's `records` for its finish to name (revision 2).
pub(super) async fn upload_records(
    client: &Client,
    records: &[Record],
) -> Result<Vec<CommittedFile>> {
    let granted = upload(client, Vec::new(), None, records).await?;
    Ok(committed(&granted.records))
}
