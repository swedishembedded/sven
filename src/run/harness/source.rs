// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Reading a harness: a file, or a directory holding `harness.yaml`; a bare
//! document, a package or a bundle, compiled offline.
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in auditing what an agent
//! workflow may do before it runs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};

use sven_harness_spec::package::load_package_file;
use sven_harness_spec::{HarnessBundle, HarnessDocument, HarnessPlan};

use super::error::HarnessError;

/// A harness file, read and compiled.
pub(super) struct Source {
    pub path: PathBuf,
    /// The file's text, as the engine loads it.
    pub text: String,
    pub plan: HarnessPlan,
    /// The bundle's content digest, when the file is a bundle.
    pub bundle_digest: Option<String>,
    /// The revision: the main document with what it imports and carries.
    pub bundle: HarnessBundle,
}

/// The main document of a harness directory.
const MAIN_NAME: &str = "harness.yaml";

/// The main document of the harness at `path`: the file itself, or the
/// `harness.yaml` of a directory.
///
/// # Errors
///
/// [`HarnessError::Io`] for an unreadable path, [`HarnessError::Layout`] for
/// a directory without `harness.yaml`.
pub(super) fn main_document(path: &Path) -> Result<PathBuf, HarnessError> {
    let meta = std::fs::metadata(path).map_err(|source| HarnessError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.is_file() {
        return Ok(path.to_path_buf());
    }
    let main = path.join(MAIN_NAME);
    if main.is_file() {
        Ok(main)
    } else {
        Err(HarnessError::Layout(format!(
            "{} must hold {MAIN_NAME}",
            path.display()
        )))
    }
}

impl Source {
    /// Locates, reads and compiles the harness at `path`.
    pub(super) fn open(path: &Path) -> Result<Self, HarnessError> {
        Self::read(&main_document(path)?)
    }

    /// Reads and compiles `path`. A top-level `document` key makes it a
    /// bundle, the same test the SDK applies.
    fn read(path: &Path) -> Result<Self, HarnessError> {
        let text = std::fs::read_to_string(path).map_err(|source| HarnessError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let harness =
            |message: String| HarnessError::Harness(format!("{}: {message}", path.display()));
        let value: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| harness(format!("not valid YAML: {e}")))?;
        let is_bundle = value
            .as_mapping()
            .is_some_and(|m| m.contains_key("document"));
        if is_bundle {
            let bundle: HarnessBundle = serde_yaml::from_value(value)
                .map_err(|e| harness(format!("not a valid bundle: {e}")))?;
            let compiled = bundle.compile().map_err(|e| harness(e.to_string()))?;
            Ok(Self {
                path: path.to_path_buf(),
                text,
                plan: compiled.plan,
                bundle_digest: Some(compiled.digest),
                bundle,
            })
        } else if !HarnessDocument::imports_of(&text)
            .map_err(|e| harness(e.to_string()))?
            .is_empty()
            || path
                .parent()
                .is_some_and(sven_harness_spec::resources::has_resources)
        {
            // A document with imports, or with skills or scripts beside it, is
            // a package: the files it imports and carries are read from its
            // directory and travel with it as a bundle.
            let bundle = load_package_file(path).map_err(|e| harness(e.to_string()))?;
            let compiled = bundle.compile().map_err(|e| harness(e.to_string()))?;
            Ok(Self {
                path: path.to_path_buf(),
                text: serde_yaml::to_string(&bundle).map_err(|e| harness(e.to_string()))?,
                plan: compiled.plan,
                bundle_digest: Some(compiled.digest),
                bundle,
            })
        } else {
            let plan = sven_harness_spec::compile_str(&text).map_err(|e| harness(e.to_string()))?;
            Ok(Self {
                path: path.to_path_buf(),
                bundle: HarnessBundle {
                    document: text.clone(),
                    ..HarnessBundle::default()
                },
                text,
                plan,
                bundle_digest: None,
            })
        }
    }
}
