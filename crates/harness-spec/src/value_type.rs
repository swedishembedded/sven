// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The type a workflow declares for a value: a run's inputs and outputs and
//! its variables all check their values against it.

use serde::{Deserialize, Serialize};

/// The type of an input or output value. Serialized as its lowercase name
/// (`string`, `number`, `boolean`, `json`, `file`, `artifact`) — the form
/// harness documents write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IOType {
    /// A UTF-8 string.
    String,
    /// A JSON number.
    Number,
    /// A JSON boolean.
    Boolean,
    /// Any JSON value (object, array, scalar).
    Json,
    /// A file in the run's workspace, given as its workspace-relative path
    /// (a string). The host checks the path stays in the workspace and the
    /// file is there before the run starts; templates read the path.
    File,
    /// A published file version, `{id, digest}` ([`ArtifactRef`]): the host
    /// resolves an input to a local file and adds its `path`; an output
    /// written as a workspace path becomes the artifact of that file.
    Artifact,
}

impl IOType {
    /// `true` when `value` fits this type.
    #[must_use]
    pub fn matches(&self, value: &serde_json::Value) -> bool {
        match self {
            Self::String => value.is_string(),
            Self::Number => value.is_number(),
            Self::Boolean => value.is_boolean(),
            Self::Json => true,
            Self::File => value.as_str().is_some_and(is_workspace_path),
            Self::Artifact => ArtifactRef::from_value(value).is_some(),
        }
    }

    /// Reads as text in a template: a string or a file's path.
    #[must_use]
    pub fn is_text(&self) -> bool {
        matches!(self, Self::String | Self::File)
    }
}

/// Whether `path` names a place inside a workspace: relative, not empty, and
/// never climbing out through `..`.
#[must_use]
pub fn is_workspace_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|part| part != "..")
}

/// An artifact version as a workflow value: an identity the host that
/// stores it gave it, the digest of its bytes (`sha256:` and 64 lowercase
/// hexadecimal digits) and, once a host resolved it, the local file that
/// holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactRef {
    /// The version's identity.
    pub id: String,
    /// `sha256:<hex>` of its bytes.
    pub digest: String,
    /// Where its bytes are, once resolved: a workspace-relative path or the
    /// absolute path a resolver gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl ArtifactRef {
    /// The artifact `value` describes, if it is one: an object with a
    /// non-empty `id`, a well-formed `digest` and optionally a `path`.
    #[must_use]
    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        let artifact: Self = serde_json::from_value(value.clone()).ok()?;
        (!artifact.id.trim().is_empty() && is_digest(&artifact.digest)).then_some(artifact)
    }

    /// The value a template reads.
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// Whether `digest` is `sha256:` and 64 lowercase hexadecimal digits.
#[must_use]
pub fn is_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    })
}
