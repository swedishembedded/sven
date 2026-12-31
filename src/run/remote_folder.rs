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
        Some(path) => {
            #[cfg(feature = "tui")]
            super::first_approval::mark_provisioned();
            FolderLogin::StartCredential(sven_remote::start::read_login_file(path)?)
        }
        None => {
            let saved = sven_remote::login::load()?;
            // The record is out of reach once confined: its sessions use this.
            sven_model_drivers::sven_service::install_signed_in(
                saved.as_ref().map(sven_remote::RemoteLogin::signed_in),
            );
            FolderLogin::Saved(saved)
        }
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
    let home = sven_roots::home_dir();
    let state = sven_bootstrap::prepare_session_state(working_dir, home.as_deref())?;
    host_dirs.extend(state.dirs);
    Ok(FolderReach {
        working_dir: working_dir.to_path_buf(),
        allow_write: named(&args.allow_path, "--allow-path")?,
        allow_read: named(&args.allow_read, "--allow-read")?,
        home,
        host_dirs,
        host_files: state.files,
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

/// The folder host's confinement as the sessions it serves meet it, in a
/// process confined for real: the sessions' own state is reachable and the
/// sign-in is not. The confined side is this test binary run again, since
/// Landlock confines for good.
#[cfg(all(test, target_os = "linux"))]
mod confined {
    use std::path::Path;
    use std::process::Command;

    use clap::Parser as _;
    use sven_remote::sandbox::folder::FolderConfinement;

    use super::{prepare, FolderLogin};
    use crate::cli::{Cli, Commands};
    use crate::run::remote::Front;

    /// Left in the working directory of the confined side, which starts there.
    const CHILD_MARKER: &str = ".confined-host-child";
    const SECRET: &str = "sk-the-stored-sign-in";

    fn sign_in_record() -> String {
        format!(
            "server: http://localhost:3000\ncontrol_url: http://localhost:3000/api/workspace\n\
             openai_base_url: http://localhost:3000/v1\ntoken: {SECRET}\n\
             workspace_id: 00000000-0000-0000-0000-000000000001\nworkspace_name: box\n\
             account: me\n"
        )
    }

    #[test]
    fn a_confined_hosts_sessions_keep_their_state_and_never_read_the_stored_sign_in() {
        if sven_remote::sandbox::folder::landlock_shortfall().is_some() {
            return child_needs_landlock();
        }
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        std::fs::create_dir_all(home.join(".config/sven")).unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(CHILD_MARKER), "").unwrap();
        std::fs::write(home.join(".config/sven/remote.yaml"), sign_in_record()).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "run::remote_folder::confined::inside_the_confined_host",
                "--nocapture",
                "--test-threads=1",
            ])
            .current_dir(&project)
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_DATA_HOME")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        assert!(log.contains("1 passed"), "the confined side ran: {log}");
        assert!(!log.contains("Permission denied"), "{log}");
        assert!(!log.contains("ignoring the sign-in"), "{log}");
    }

    /// Only the confined side of the test above, in a process of its own.
    #[test]
    fn inside_the_confined_host() {
        if !Path::new(CHILD_MARKER).exists() {
            return;
        }
        let working_dir = std::env::current_dir().unwrap();
        let cli =
            Cli::try_parse_from(["sven", "rc", "--working-dir", working_dir.to_str().unwrap()])
                .unwrap();
        let Some(Commands::Rc(args)) = cli.command else {
            panic!("not `rc`");
        };
        let start = prepare(&args, Front::None, sven_bootstrap::Config::default()).unwrap();
        assert_eq!(start.confinement, Some(FolderConfinement::Confined));
        assert!(matches!(start.login, FolderLogin::Saved(Some(_))));
        let working_dir = start.working_dir;
        let home = sven_roots::home_dir().unwrap();

        // The session's audit log: what the executor writes at every tool call.
        let audit = sven_bootstrap::default_audit_log(Some(&working_dir));
        sven_chain::append_chain(&audit, vec![serde_json::json!({"event": "tool"})])
            .expect("the session's audit log is written");
        sven_chain::verify_chain(&audit).expect("and it chains");

        // The session's memory store: opened, and written to by its migrations.
        sven_memory_sqlite::SqliteMemory::open_in_home(Some(&home))
            .expect("the semantic memory store opens");

        // The session's sign-in: the one the host read before confining.
        let signed_in = sven_model_drivers::sven_service::signed_in().expect("signed in");
        assert_eq!(signed_in.key, SECRET);

        // The stored sign-in itself, and the rest of sven's folder: refused, to
        // the host and to what a remote-chosen command runs.
        let record = home.join(".config/sven/remote.yaml");
        let refused = std::fs::read_to_string(&record).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(!sh(&record, "exec 3< "));
        assert!(std::fs::write(home.join(".config/sven/planted"), "x").is_err());
        assert!(std::fs::write(audit.with_file_name("other.jsonl"), "x").is_err());
    }

    fn sh(path: &Path, prefix: &str) -> bool {
        Command::new("/bin/sh")
            .args(["-c", &format!("{prefix}'{}'", path.display())])
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn child_needs_landlock() {
        panic!("this test needs Landlock; folder::tests::this_kernel_can_confine states the same");
    }
}
