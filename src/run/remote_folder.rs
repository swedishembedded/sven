// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting a server act on a
// customer's computer without reaching beyond the project for its clients.
// If your team needs expertise in kernel-enforced sandboxing then you can
// procure our services by sending an email to info@swedishembedded.com.
//! Preparing `sven rc` on a person's computer before any thread starts
//! (ADR 0008): what the host reads while it still can (its configuration and
//! sign-in), and the kernel confinement to its folder
//! (`sven_remote::sandbox::folder`).

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use sven_bootstrap::Config;
use sven_remote::sandbox::folder::{self, FolderConfinement, FolderReach};

use super::remote::Front;

/// A folder host, prepared: read and, unless the person opted out, confined.
pub(crate) struct FolderStart {
    pub(crate) config: Config,
    pub(crate) working_dir: PathBuf,
    pub(crate) login: FolderLogin,
    /// How its sessions run; `None` for a front that serves none (the
    /// relay to the folder's host, `--endpoint`).
    pub(crate) confinement: Option<FolderConfinement>,
}

/// The sign-in a folder host starts with, read before the confinement.
pub(crate) enum FolderLogin {
    /// The one `sven auth login` saved, if any.
    Saved(Option<sven_remote::RemoteLogin>),
    /// A start credential (`--login-file`), traded for a token once the host
    /// runs.
    StartCredential(sven_remote::start::LoginFile),
}

/// Reads what the host of `args` needs from outside its folder, then confines
/// this process to it (ADR 0008). Must run while the process has one thread.
///
/// # Errors
///
/// The working directory, a named path, the configuration or the sign-in
/// cannot be read; or the system cannot confine the host and the person did
/// not pass `--unconfined`.
pub(crate) fn prepare(
    args: &crate::cli::RcArgs,
    front: Front,
    config: Config,
) -> anyhow::Result<FolderStart> {
    let working_dir = match &args.working_dir {
        Some(dir) => dir.clone(),
        None => std::env::current_dir().context("the current directory")?,
    };
    let working_dir = working_dir.canonicalize().with_context(|| {
        format!(
            "{} is not a directory sessions can work in",
            working_dir.display()
        )
    })?;
    let login = match &args.login_file {
        Some(path) => FolderLogin::StartCredential(sven_remote::start::read_login_file(path)?),
        None => FolderLogin::Saved(sven_remote::login::load()?),
    };
    let confinement = serves_sessions(args, front)
        .then(|| {
            folder::choose(&working_dir, folder::landlock_shortfall(), args.unconfined)
                .map_err(anyhow::Error::msg)
        })
        .transpose()?;
    if confinement == Some(FolderConfinement::Confined) {
        reach(args, front, &working_dir)?.confine()?;
    }
    Ok(FolderStart {
        config,
        working_dir,
        login,
        confinement,
    })
}

/// Whether this front runs a host with sessions. The relay to the folder's
/// host and `--endpoint` start none; the folder's host confines itself.
fn serves_sessions(args: &crate::cli::RcArgs, front: Front) -> bool {
    match front {
        Front::None | Front::ServeLocal => true,
        Front::Acp => !cfg!(unix) || args.login_file.is_some(),
        Front::Endpoint => false,
    }
}

/// What the host of `working_dir` may reach, with the host's own directories
/// made, and its private temporary directory made this process's `TMPDIR`.
fn reach(
    args: &crate::cli::RcArgs,
    front: Front,
    working_dir: &Path,
) -> anyhow::Result<FolderReach> {
    let named = |paths: &[PathBuf], flag: &str| -> anyhow::Result<Vec<PathBuf>> {
        paths
            .iter()
            .map(|path| {
                path.canonicalize()
                    .ok()
                    .filter(|dir| dir.is_dir())
                    .ok_or_else(|| anyhow::anyhow!("{flag} {}: not a directory", path.display()))
            })
            .collect()
    };
    let mut host_dirs = Vec::new();
    #[cfg(unix)]
    if front == Front::ServeLocal {
        // Found first, before `TMPDIR` moves below: where its clients
        // (`sven rc --endpoint`, unconfined) look.
        let socket = super::remote_local::endpoint(working_dir)?;
        host_dirs.extend(socket.parent().map(Path::to_path_buf));
    }
    #[cfg(not(unix))]
    let _ = front;
    if let Some(sessions) = sven_remote::sessions::default_dir() {
        std::fs::create_dir_all(&sessions).with_context(|| sessions.display().to_string())?;
        host_dirs.push(sessions);
    }
    if let Some(cache) = sven_roots::cache_dir() {
        let cache = cache.join("sven");
        let temp = private_dir(&cache.join("tmp"))?;
        host_dirs.push(cache);
        // The shared temporary directory is out of reach: the host and
        // everything it starts use this one. No other thread exists yet.
        // SAFETY: nothing reads the environment while it changes.
        unsafe { std::env::set_var("TMPDIR", &temp) };
    }
    let audit = sven_bootstrap::default_audit_log(Some(working_dir));
    if let Some(dir) = audit.parent() {
        std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&audit)
        .with_context(|| audit.display().to_string())?;
    Ok(FolderReach {
        working_dir: working_dir.to_path_buf(),
        allow_write: named(&args.allow_path, "--allow-path")?,
        allow_read: named(&args.allow_read, "--allow-read")?,
        home: sven_roots::home_dir(),
        host_dirs,
        host_files: vec![audit],
    })
}

/// `dir`, made private to this user when missing.
fn private_dir(dir: &Path) -> anyhow::Result<PathBuf> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .with_context(|| dir.display().to_string())?;
    Ok(dir.to_path_buf())
}

/// What a host says about its confinement when it starts: never silent
/// about running without it.
pub(crate) fn confinement_line(working_dir: &Path, confinement: FolderConfinement) -> String {
    match confinement {
        FolderConfinement::Confined => format!(
            "Confined to {} (and the paths named with --allow-path and --allow-read); \
             --unconfined lifts it.",
            working_dir.display()
        ),
        FolderConfinement::Unconfined => folder::unconfined_notice(working_dir),
    }
}
