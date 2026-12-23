// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven harness edit` and `get`: change a harness document by key-path
//! operations, and read it or one part of it.
//!
//! The operations and their validation are `sven_harness_spec::edit`; this
//! module reads the file (with the package its imports come from) and
//! rewrites it only when the edit applied.
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in changing agent workflows
//! safely while they are in use then you can procure our services by sending
//! an email to info@swedishembedded.com.

use std::path::Path;

use serde_json::json;
use sven_harness_spec::edit::{apply_edits, read_part, revision_digest, EditOp, EditRefusal};
use sven_harness_spec::package::load_revision;
use sven_harness_spec::HarnessBundle;

use super::args::read;
use super::source::main_document;
use super::{kit, print_json, usage, Failure, Outcome};

/// The main document at `path` and the revision it belongs to.
fn open(path: &Path) -> Result<(std::path::PathBuf, HarnessBundle), Failure> {
    let main = main_document(path).map_err(kit)?;
    let bundle = load_revision(&main).map_err(|e| usage(e.to_string()))?;
    let is_bundle_file = serde_yaml::from_str::<serde_yaml::Value>(&bundle.document)
        .ok()
        .is_some_and(|v| v.get("document").is_some());
    if is_bundle_file {
        return Err(usage(format!(
            "{} is a bundle file; edit the documents of its package instead",
            main.display()
        )));
    }
    Ok((main, bundle))
}

/// `sven harness edit`: exit 0 when the file was rewritten, 1 when the edit
/// was refused (nothing written).
pub(super) fn edit(
    path: &Path,
    ops: Option<&str>,
    ops_file: Option<&Path>,
    base: Option<&str>,
    json: bool,
) -> Outcome {
    let (text, from) = match (ops, ops_file) {
        (Some(text), _) => (text.to_string(), "--ops".to_string()),
        (None, Some(file)) => (read(file)?, file.display().to_string()),
        (None, None) => return Err(usage("give --ops or --ops-file")),
    };
    let ops: Vec<EditOp> = serde_json::from_str(&text)
        .map_err(|e| usage(format!("{from}: not a list of operations: {e}")))?;
    let (main, bundle) = open(path)?;
    match apply_edits(&bundle, &ops, base) {
        Ok(edited) => {
            std::fs::write(&main, &edited.document)
                .map_err(|e| usage(format!("cannot write {}: {e}", main.display())))?;
            if json {
                print_json(&json!({
                    "written": true,
                    "summary": edited.text,
                    "changes": edited.summary,
                    "revision_digest": edited.revision_digest,
                    "plan_digest": edited.plan_digest,
                }))?;
            } else {
                println!("{}: {}", main.display(), edited.text);
                println!("  revision: {}", edited.revision_digest);
            }
            Ok(0)
        }
        Err(refusal) => {
            if json {
                print_json(&refusal)?;
            } else {
                println!("NOT CHANGED {}", main.display());
            }
            match &refusal {
                EditRefusal::Stale { current } => {
                    eprintln!("error: the document is no longer the base revision; it is {current}")
                }
                EditRefusal::Invalid { errors } => {
                    for error in errors {
                        let op = error.op.map_or_else(String::new, |i| format!("op {i}: "));
                        let at = if error.path.is_empty() {
                            "document"
                        } else {
                            &error.path
                        };
                        eprintln!("error: {op}{at}: {}", error.message);
                    }
                }
            }
            Ok(1)
        }
    }
}

/// `sven harness get`: exit 1 when the path leads nowhere.
pub(super) fn get(path: &Path, key: Option<&str>, json: bool) -> Outcome {
    let (_, bundle) = open(path)?;
    let value = match read_part(&bundle.document, key) {
        Ok(value) => value,
        Err(error) => {
            return Err(Failure {
                code: 1,
                message: format!("{}: {}", error.path, error.message),
            })
        }
    };
    if json {
        print_json(&json!({
            "revision_digest": revision_digest(&bundle),
            "path": key.unwrap_or(""),
            "value": value,
        }))?;
    } else {
        print!(
            "{}",
            serde_yaml::to_string(&value).map_err(|e| usage(e.to_string()))?
        );
    }
    Ok(0)
}
