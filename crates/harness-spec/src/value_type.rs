// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The type a workflow declares for a value: a run's inputs and outputs and
//! its variables all check their values against it.

use serde::{Deserialize, Serialize};

/// The type of an input or output value. Serialized as its lowercase name
/// (`string`, `number`, `boolean`, `json`, `file`) — the form harness
/// documents write.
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
