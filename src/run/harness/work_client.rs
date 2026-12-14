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
    Commit, CommittedFile, Declared, FileRef, RunDescriptor, Transfer, UploadsGranted,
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

/// Uploads a boundary's files (read from the workspace) and `checkpoint`,
/// and commits them together.
pub(super) async fn commit(
    client: &Client,
    workspace: &Path,
    task: Option<String>,
    paths: &[String],
    checkpoint: &HarnessCheckpoint,
) -> Result<()> {
    let generation = client.login.generation;
    // The workspace is written by the agent's confined processes: each file
    // is opened beneath it inside the kernel, so a link swapped in cannot make
    // this unconfined worker upload a file from outside it.
    let scope = PathScope::confined(workspace)?.race_free()?;
    let mut contents = Vec::new();
    for path in paths {
        inside(workspace, path)?;
        let mut bytes = Vec::new();
        scope
            .open(path, OpenMode::Read)
            .map_err(anyhow::Error::from)
            .and_then(|mut file| Ok(std::io::Read::read_to_end(&mut file, &mut bytes)?))
            .with_context(|| format!("reading {path}"))?;
        contents.push(bytes);
    }
    let checkpoint_bytes = serde_json::to_vec(checkpoint)?;
    let declare = |path: &str, bytes: &[u8], mime: &str| Declared {
        path: path.to_string(),
        size: bytes.len() as u64,
        sha256: digest(bytes),
        mime_type: mime.to_string(),
    };
    let request = UploadsRequest {
        generation,
        files: paths
            .iter()
            .zip(&contents)
            .map(|(path, bytes)| declare(path, bytes, "application/octet-stream"))
            .collect(),
        checkpoint: declare("checkpoint.json", &checkpoint_bytes, "application/json"),
    };
    let granted: UploadsGranted = client.post("uploads", &request).await?;
    if granted.files.len() != paths.len() {
        bail!(
            "the server granted {} uploads for {} files",
            granted.files.len(),
            paths.len()
        );
    }
    for (grant, bytes) in granted.files.iter().zip(contents) {
        client.transfer(&grant.upload, Some(bytes)).await?;
    }
    client
        .transfer(&granted.checkpoint.upload, Some(checkpoint_bytes))
        .await?;
    let _: Value = client
        .post(
            "commit",
            &Commit {
                generation,
                task,
                files: granted
                    .files
                    .iter()
                    .map(|grant| CommittedFile {
                        path: grant.path.clone(),
                        uri: grant.uri.clone(),
                    })
                    .collect(),
                checkpoint_uri: granted.checkpoint.uri,
            },
        )
        .await?;
    Ok(())
}
