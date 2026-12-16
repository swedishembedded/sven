// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The sign-ins of the instances: one file per instance in one directory.
//!
//! A file is a YAML sign-in, the kind its profile's instances start from:
//!
//! - WK-003, WK-004: a start credential, what `sven rc --login-file` reads
//!   (`server:` and `start_credential:`; single use, so one per instance).
//! - WK-005, WK-006: a hosted host's sign-in, what `sven rc --hosted` reads
//!   from standard input (the `RemoteLogin` the server that starts a hosted
//!   host writes: `server`, `control_url`, `openai_base_url`, `token`, ...).
//!
//! The `*.yaml` and `*.yml` files of the directory, in name order, belong to
//! instances `i-0`, `i-1`, ...; the first N are used. Each must name the
//! server the run loads, so a sign-in of another server is refused before it
//! is sent anywhere. A file's content is never shown.

use std::path::{Path, PathBuf};

/// Which sign-in an instance starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginKind {
    /// `sven rc --login-file`.
    StartCredential,
    /// `sven rc --hosted`, the sign-in on standard input.
    Hosted,
}

/// One instance's sign-in file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// The file's name without its extension: how the instance is known to the
    /// server's side of a test.
    pub name: String,
    pub path: PathBuf,
}

/// The first `count` sign-ins of `dir`, each checked to be `kind` of `server`.
///
/// # Errors
///
/// The directory cannot be read, holds fewer than `count` sign-ins, or one of
/// the first `count` is not a sign-in of `kind` for `server`.
pub fn select(
    dir: &Path,
    count: usize,
    kind: LoginKind,
    server: &str,
) -> Result<Vec<Login>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("the logins directory {}: {e}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext == "yaml" || ext == "yml")
        })
        .collect();
    files.sort();
    if files.len() < count {
        return Err(format!(
            "{} holds {} sign-ins for {count} instances",
            dir.display(),
            files.len()
        ));
    }
    let wanted = sven_remote::normalize_server(server).map_err(|e| format!("{e:#}"))?;
    files
        .into_iter()
        .take(count)
        .map(|path| {
            check(&path, kind, &wanted)?;
            let name = path
                .file_stem()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            Ok(Login { name, path })
        })
        .collect()
}

fn check(path: &Path, kind: LoginKind, wanted: &str) -> Result<(), String> {
    let shown = path.display();
    let named = match kind {
        LoginKind::StartCredential => sven_remote::start::read_login_file(path)
            .map(|file| file.server)
            .map_err(|e| format!("{e:#}"))?,
        LoginKind::Hosted => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("the sign-in {shown}: {e}"))?;
            sven_remote::login::parse(&text, &format!("the sign-in {shown}"))
                .map(|login| login.server)
                .map_err(|e| format!("{e:#}"))?
        }
    };
    let named =
        sven_remote::normalize_server(&named).map_err(|e| format!("the sign-in {shown}: {e:#}"))?;
    if named == wanted {
        Ok(())
    } else {
        Err(format!(
            "the sign-in {shown} is for {named}, not for {wanted}"
        ))
    }
}
