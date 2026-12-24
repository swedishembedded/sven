// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the files that
// automated agents produce versioned, verified and downloadable for its
// clients. If your team needs expertise in verified artifact storage then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Artifact versions of a conversation (capability `artifact-versions`,
//! `docs/guides/remote-control.md`): publishing a file as a version of a path
//! made by a step, and fetching a version by id.
//!
//! A publication counts as done only when the server answers the version
//! after it checked the bytes, and the digest it answers is the one this host
//! computed from the file. A fetched version is written to disk only after
//! its bytes hash to the digest the server names.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sven_control::remote::conversation_artifact_endpoint;
use uuid::Uuid;

use super::errors::{refusal_error, ServerRefused, Subject};
use super::upload::UploadSource;
use super::{RemoteClient, REQUEST_TIMEOUT};

/// Where a published file came from: its path and the step execution.
#[derive(Debug, Clone, Copy)]
pub struct VersionedFile<'a> {
    /// The workspace-relative path, the key of the file's versions.
    pub path: &'a str,
    pub run: &'a str,
    pub step: &'a str,
    pub attempt: u64,
}

/// A version the server numbered after verifying its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedVersion {
    pub id: String,
    /// Lowercase hex SHA-256 of the bytes, as the server verified them.
    pub digest: String,
}

/// The server has no artifact versions for this host: it answered no version,
/// or has no endpoint for one. The host then keeps its own record.
#[derive(Debug)]
pub struct VersionsUnavailable(pub String);

impl std::fmt::Display for VersionsUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server keeps no artifact versions: {}", self.0)
    }
}

impl std::error::Error for VersionsUnavailable {}

/// The declaration of a file: a version's `path` and `producer` only when
/// `versioned`, so a plain share is declared as it always was.
pub(super) fn declaration(
    name: &str,
    mime_type: &str,
    size: u64,
    sha256: &str,
    versioned: Option<&VersionedFile<'_>>,
) -> Value {
    let mut declared = json!({
        "name": name,
        "mimeType": mime_type,
        "size": size,
        "sha256": sha256,
    });
    if let Some(file) = versioned {
        declared["path"] = json!(file.path);
        declared["producer"] = json!({
            "run": file.run,
            "step": file.step,
            "attempt": file.attempt,
        });
    }
    declared
}

/// The version `answer` names, when it names one; an error when the server's
/// digest of it is not `sha256`, the bytes this host sent.
pub(super) fn accept(answer: &Value, sha256: &str) -> anyhow::Result<Option<PublishedVersion>> {
    let Some(version) = answer.get("version").filter(|v| v.is_object()) else {
        return Ok(None);
    };
    let id = version["id"].as_str().filter(|id| !id.is_empty());
    let digest = version["digest"]["value"].as_str();
    let (Some(id), Some(digest)) = (id, digest) else {
        anyhow::bail!("the server's version names no id or digest");
    };
    anyhow::ensure!(
        digest.eq_ignore_ascii_case(sha256),
        "the server verified version {id} as {digest}, not the {sha256} that was sent"
    );
    Ok(Some(PublishedVersion {
        id: id.to_string(),
        digest: digest.to_ascii_lowercase(),
    }))
}

impl RemoteClient {
    /// Publishes `file` as the next version of `versioned.path` of
    /// conversation `id`. The server answers a version only once it holds the
    /// bytes and has verified them; sharing the same bytes at the same path
    /// again answers the existing version.
    ///
    /// # Errors
    ///
    /// The server refuses or cannot be asked, the bytes it verified are not
    /// the file's ([`anyhow::Error`]), or it keeps no versions
    /// ([`VersionsUnavailable`]).
    pub async fn publish_version(
        &self,
        id: Uuid,
        file: &Path,
        mime_type: &str,
        versioned: &VersionedFile<'_>,
    ) -> anyhow::Result<PublishedVersion> {
        let source = UploadSource::open(file, mime_type)?;
        let (_, version) = self
            .declare_upload_versioned(id, source, true, Some(versioned))
            .await?;
        version.ok_or_else(|| {
            VersionsUnavailable(format!("it answered no version for {}", versioned.path)).into()
        })
    }

    /// Downloads version `version` of conversation `id` into `dir`, as a file
    /// named as the version is; its path and digest (`sha256:<hex>`). The
    /// file exists only if its bytes hash to the digest the server names.
    ///
    /// # Errors
    ///
    /// The version is not one this host reaches, the server keeps no versions
    /// ([`VersionsUnavailable`]), the download fails, or its bytes are not the
    /// version's.
    pub async fn fetch_version(
        &self,
        id: Uuid,
        version: &str,
        dir: &Path,
    ) -> anyhow::Result<(PathBuf, String)> {
        anyhow::ensure!(
            !version.is_empty() && !version.contains(['/', '\\', '?', '#', '\0']),
            "`{version}` cannot name a version"
        );
        let response = self
            .http
            .get(self.url(&conversation_artifact_endpoint(id, version)))
            .bearer_auth(&self.token)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            let error =
                refusal_error(response, Subject::Environment, "resolving the version").await;
            let no_route = error
                .downcast_ref::<ServerRefused>()
                .is_some_and(|r| matches!(r.status, 404 | 405) && r.code.is_none());
            return Err(if no_route {
                VersionsUnavailable(format!("{error:#}")).into()
            } else {
                error
            });
        }
        let answer: Value = response.json().await?;
        let digest = answer["version"]["digest"]["value"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("the server named no digest for version {version}"))?
            .to_ascii_lowercase();
        let url = answer["download"]["url"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("the server named no download for version {version}"))?;
        // The URL is the store's, signed for this download: no key is sent.
        let bytes = self
            .http
            .get(url)
            .timeout(super::upload::upload_timeout(
                answer["version"]["size"].as_u64().unwrap_or(0),
            ))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let actual = format!("{:x}", Sha256::digest(&bytes));
        anyhow::ensure!(
            actual == digest,
            "the download of version {version} has digest {actual}, not the {digest} the server named"
        );
        let name = file_name(answer["version"]["name"].as_str());
        let dir = dir.join(version);
        tokio::fs::create_dir_all(&dir).await?;
        let file = dir.join(name);
        tokio::fs::write(&file, &bytes).await?;
        Ok((file, format!("sha256:{actual}")))
    }
}

/// A file name a version can be saved under: its own, with nothing that
/// leaves the directory.
fn file_name(name: Option<&str>) -> String {
    name.and_then(|n| Path::new(n).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty() && n != "..")
        .unwrap_or_else(|| "artifact".to_string())
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
