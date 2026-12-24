// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for passing versioned, verified
// files between automated agent runs for its clients. If your team needs
// expertise in traceable agent inputs and outputs then you can procure our
// services by sending an email to info@swedishembedded.com.
//! A conversation's artifact versions on its server (capability
//! `artifact-versions`): the files a loop run publishes become versions the
//! server numbers after it verified the bytes, and a run's `artifact` inputs
//! are fetched by version id and checked against their digest.
//!
//! A server that has no versions (an older one) is asked once: the first
//! answer that says so ends the asking for the run, a publication is then
//! left to the run's own journal and an input is refused with that reason.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use sven_sdk::harness_plan::ArtifactRef;
use sven_sdk::{ArtifactPublisher, ArtifactResolver, PublishedAs};
use uuid::Uuid;

use crate::client::{RemoteClient, VersionedFile, VersionsUnavailable};

/// Where fetched versions are written, under the conversation's directory.
const FETCHED: &str = ".artifacts";

/// One conversation's versions on its server.
pub(super) struct ServerVersions {
    client: RemoteClient,
    conversation: Uuid,
    /// The conversation's directory: fetched versions go beneath it.
    workspace: PathBuf,
    /// The server said it keeps no versions; it is not asked again.
    unavailable: AtomicBool,
}

impl ServerVersions {
    pub(super) fn new(client: RemoteClient, conversation: Uuid, workspace: PathBuf) -> Self {
        Self {
            client,
            conversation,
            workspace,
            unavailable: AtomicBool::new(false),
        }
    }

    /// Notes that the server has no versions, when `error` says so.
    fn noting(&self, error: anyhow::Error) -> anyhow::Error {
        if error.is::<VersionsUnavailable>() {
            self.unavailable.store(true, Ordering::SeqCst);
        }
        error
    }
}

/// The media type a published file is declared with: by its extension, and
/// opaque bytes when it is not one the host knows.
fn media_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("md") => "text/markdown",
        Some("txt") => "text/plain",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("csv") => "text/csv",
        _ => "application/octet-stream",
    }
}

#[async_trait]
impl ArtifactPublisher for ServerVersions {
    async fn publish(
        &self,
        file: &Path,
        published: &PublishedAs<'_>,
    ) -> Result<Option<String>, String> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let versioned = VersionedFile {
            path: published.path,
            run: published.run,
            step: published.step,
            attempt: published.attempt,
        };
        match self
            .client
            .publish_version(self.conversation, file, media_type(file), &versioned)
            .await
        {
            Ok(version) => Ok(Some(version.id)),
            Err(e) => {
                let e = self.noting(e);
                if e.is::<VersionsUnavailable>() {
                    Ok(None)
                } else {
                    Err(format!("{e:#}"))
                }
            }
        }
    }
}

#[async_trait]
impl ArtifactResolver for ServerVersions {
    async fn resolve(&self, artifact: &ArtifactRef) -> Result<PathBuf, String> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err("the server keeps no artifact versions".into());
        }
        let dir = self.workspace.join(FETCHED);
        let (file, digest) = self
            .client
            .fetch_version(self.conversation, &artifact.id, &dir)
            .await
            .map_err(|e| format!("{:#}", self.noting(e)))?;
        if digest != artifact.digest {
            // The run checks the digest too; the file is not left for it.
            let _ = tokio::fs::remove_file(&file).await;
            return Err(format!(
                "version {} has digest {digest}, not {}",
                artifact.id, artifact.digest
            ));
        }
        Ok(file)
    }
}
