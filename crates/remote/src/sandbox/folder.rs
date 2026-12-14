// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Confining a host on a person's computer to its folder (`sven rc`, ADR
//! 0008).
//!
//! The server chooses a remotely driven session's tool calls and relays its
//! approvals, so neither holds the server back. The kernel does: before any
//! thread starts, the host confines its whole process, and so everything it
//! starts, to [`FolderReach`]: read, write and run in the working directory
//! and the directories the person named (`--allow-path`), read and run in
//! those named read-only (`--allow-read`), plus the declared lists below.
//! Everything else on the machine (the home directory, `~/.ssh`, sven's
//! sign-in and stored keys, other projects, the shared `/tmp`) is refused.
//!
//! TCP is not judged here: Landlock judges a connection by port, which
//! cannot tell the public internet from the LAN, and a developer's commands
//! need their tools' ports. The host's network reach stays with the tool
//! controls (`web_fetch` public-only, `--preview`, `--terminal`, the tool
//! allow list). Signals to, and abstract unix sockets of, processes outside
//! the host are refused.
//!
//! Swedish Embedded AB implements solutions for letting a server act on a
//! customer's computer without reaching beyond the project for its clients.
//! If your team needs expertise in kernel-enforced sandboxing then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};

/// What a confined host reads and runs from the system: programs, libraries,
/// configuration, and the machine's process and device information. No one's
/// data: what in `/etc` is secret is readable by root alone. Missing ones are
/// skipped.
pub const SYSTEM_READ: &[&str] = &[
    "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
    "/snap", "/proc", "/sys",
];

/// Device files a confined host and its commands may read and write: the
/// usual sinks and sources, and the terminal devices its shells run on.
pub const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
    "/dev/tty",
    "/dev/ptmx",
    "/dev/pts",
];

/// The person's toolchains, below the home directory: read and run, never
/// written, so a command cannot replace the compiler another project uses.
pub const HOME_TOOLCHAINS: &[&str] = &[
    ".cargo/bin",
    ".rustup",
    ".local/bin",
    ".local/lib",
    ".nvm",
    ".pyenv",
    ".volta",
    "go/bin",
    ".gitconfig",
    ".config/git",
];

/// The person's package caches, below the home directory: read and written,
/// so a build fetches and keeps its dependencies. Shared with the person's
/// other projects (ADR 0008 states the consequence).
pub const HOME_CACHES: &[&str] = &[
    ".cargo/registry",
    ".cargo/git",
    ".npm",
    ".cache/pip",
    ".cache/uv",
    ".cache/yarn",
    ".cache/go-build",
    "go/pkg/mod",
    ".cache/ccache",
];

/// The parts of a user-level agent folder (`~/.sven`, `~/.agents`, ...) a
/// session reads: its skills and commands, never the rest (`~/.claude`
/// holds another program's credentials).
const AGENT_FOLDER_PARTS: &[&str] = &["skills", "commands"];

/// What a host on a person's computer may reach.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderReach {
    /// Where its sessions work: read, write, create, run.
    pub working_dir: PathBuf,
    /// Further directories the person named (`--allow-path`): as the
    /// working directory.
    pub allow_write: Vec<PathBuf>,
    /// Directories the person named read-only (`--allow-read`): read and run.
    pub allow_read: Vec<PathBuf>,
    /// The home directory the declared lists are below; `None` leaves them
    /// out.
    pub home: Option<PathBuf>,
    /// What the host itself keeps and writes: its kept sessions, sven's cache
    /// directory (scratch and temporary files), the folder host's socket
    /// directory. Read, write, create.
    pub host_dirs: Vec<PathBuf>,
    /// Single files the host writes and nothing else beside them: this
    /// project's audit log. Read and write; they must exist.
    pub host_files: Vec<PathBuf>,
}

impl FolderReach {
    /// Every directory (or file) a confined host may read, write and create
    /// in: the working directory, the named ones, the package caches, the
    /// host's own, the devices.
    #[must_use]
    pub fn writable(&self) -> Vec<PathBuf> {
        let mut paths = vec![self.working_dir.clone()];
        paths.extend(self.allow_write.iter().cloned());
        paths.extend(self.below_home(HOME_CACHES));
        paths.extend(self.host_dirs.iter().cloned());
        paths.extend(self.host_files.iter().cloned());
        paths.extend(DEVICES.iter().map(PathBuf::from));
        paths
    }

    /// Every directory (or file) a confined host may only read and run
    /// from: the named ones, the system, the toolchains, the user-level
    /// skills and commands, its own program.
    #[must_use]
    pub fn readable(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.allow_read.clone();
        paths.extend(SYSTEM_READ.iter().map(PathBuf::from));
        paths.extend(self.below_home(HOME_TOOLCHAINS));
        let agent_folders = sven_workspace::CONFIG_DIRS.iter().flat_map(|folder| {
            AGENT_FOLDER_PARTS
                .iter()
                .map(move |part| format!("{folder}/{part}"))
        });
        if let Some(home) = &self.home {
            paths.extend(agent_folders.map(|relative| home.join(relative)));
        }
        paths.extend(super::own_program());
        paths
    }

    fn below_home(&self, relative: &[&str]) -> Vec<PathBuf> {
        self.home.as_ref().map_or_else(Vec::new, |home| {
            relative.iter().map(|path| home.join(path)).collect()
        })
    }

    /// Confines this process, from now on, to this reach. Irreversible, and
    /// only the calling thread and what it starts afterwards: call it while
    /// the process has one thread.
    ///
    /// # Errors
    ///
    /// The kernel cannot enforce all of it, the working directory is not a
    /// directory, or the rules cannot be built. The host must not go on.
    #[cfg(target_os = "linux")]
    pub fn confine(&self) -> anyhow::Result<()> {
        use landlock::{
            path_beneath_rules, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr,
            RulesetCreatedAttr, Scope,
        };
        use sven_tools_exec::confine::ABI_REQUIRED;
        anyhow::ensure!(
            self.working_dir.is_dir(),
            "{} is not a directory sessions can work in",
            self.working_dir.display()
        );
        let abi = ABI_REQUIRED;
        let status = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(abi))?
            .scope(Scope::from_all(abi))?
            .create()?
            .add_rules(path_beneath_rules(self.writable(), AccessFs::from_all(abi)))?
            .add_rules(path_beneath_rules(
                self.readable(),
                AccessFs::from_read(abi),
            ))?
            .restrict_self()?;
        super::require_full(status.ruleset, status.no_new_privs)
    }

    /// Elsewhere there is no confinement this host trusts.
    ///
    /// # Errors
    ///
    /// Always.
    #[cfg(not(target_os = "linux"))]
    pub fn confine(&self) -> anyhow::Result<()> {
        anyhow::bail!("{}", landlock_shortfall().unwrap_or_default())
    }
}

/// Why this system cannot confine a host, or `None` when it can.
#[must_use]
pub fn landlock_shortfall() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let version = sven_tools_exec::confine::kernel_abi();
        let needed = i64::from(sven_tools_exec::confine::ABI_REQUIRED as i32);
        if version < 0 {
            return Some("this kernel has Landlock disabled or lacks it".to_string());
        }
        (version < needed).then(|| {
            format!(
                "this kernel enforces Landlock ABI {version}, and the confinement needs ABI \
                 {needed} (Linux 6.12 or newer)"
            )
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        Some("this system has no Landlock (it is Linux's)".to_string())
    }
}

/// How a host on a person's computer runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderConfinement {
    /// Confined by the kernel to its [`FolderReach`].
    Confined,
    /// The person asked for no confinement (`--unconfined`).
    Unconfined,
}

/// Whether a host in `working_dir` is confined: always where the system can
/// (`shortfall` is `None`), unless the person passed `--unconfined`
/// (`unconfined`). Where the system cannot, only an explicit opt-out runs it.
///
/// # Errors
///
/// The system cannot confine and the person did not opt out; the message says
/// why and what to do.
pub fn choose(
    working_dir: &Path,
    shortfall: Option<String>,
    unconfined: bool,
) -> Result<FolderConfinement, String> {
    match (shortfall, unconfined) {
        (_, true) => Ok(FolderConfinement::Unconfined),
        (None, false) => Ok(FolderConfinement::Confined),
        (Some(why), false) => Err(format!(
            "sven rc confines the server's sessions to {} with Linux Landlock, but {why}. Run it \
             in a container with only the project mounted and pass --unconfined there, or pass \
             --unconfined to let the server's sessions reach everything you can.",
            working_dir.display()
        )),
    }
}

/// What an unconfined host says on its console when it starts, so the choice
/// is never silent.
#[must_use]
pub fn unconfined_notice(working_dir: &Path) -> String {
    format!(
        "Not confined (--unconfined): the server's sessions can reach everything you can on this \
         computer, not only {}.",
        working_dir.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host is confined wherever the system can do it; only the person's
    /// explicit opt-out runs it without, and where the system cannot, it does
    /// not start unless the person opted out, told why and what to do.
    #[test]
    fn a_host_is_confined_unless_the_person_opts_out_and_never_silently_unconfined() {
        let dir = Path::new("/w/project");
        assert_eq!(choose(dir, None, false), Ok(FolderConfinement::Confined));
        assert_eq!(choose(dir, None, true), Ok(FolderConfinement::Unconfined));
        assert_eq!(
            choose(dir, Some("no Landlock".into()), true),
            Ok(FolderConfinement::Unconfined)
        );
        let refused = choose(dir, Some("this kernel lacks it".into()), false).unwrap_err();
        assert!(refused.contains("this kernel lacks it"), "{refused}");
        assert!(refused.contains("--unconfined"), "{refused}");
        assert!(refused.contains("/w/project"), "{refused}");
        assert!(unconfined_notice(dir).contains("--unconfined"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_kernel_can_confine_a_host() {
        assert_eq!(landlock_shortfall(), None);
    }

    /// The declared lists are below the home directory given, and the host's
    /// own state is writable: the parts a test cannot reach by confining.
    #[test]
    fn the_declared_lists_are_below_home_and_never_the_home_itself() {
        let reach = FolderReach {
            working_dir: "/w".into(),
            home: Some("/h".into()),
            ..FolderReach::default()
        };
        let writable = reach.writable();
        let readable = reach.readable();
        assert!(writable.contains(&PathBuf::from("/h/.cargo/registry")));
        assert!(readable.contains(&PathBuf::from("/h/.rustup")));
        assert!(readable.contains(&PathBuf::from("/h/.sven/skills")));
        for list in [&writable, &readable] {
            assert!(!list.contains(&PathBuf::from("/h")), "the home directory");
            assert!(!list.iter().any(|p| p.starts_with("/h/.ssh")), "~/.ssh");
            assert!(
                !list.iter().any(|p| p.starts_with("/h/.config/sven")),
                "sven's sign-in"
            );
            assert!(!list.contains(&PathBuf::from("/tmp")), "the shared /tmp");
        }
    }
}

/// The confinement itself, on this kernel. Landlock confines the thread that
/// asks and what it starts, so the confined side runs on a thread of its own
/// and the rest of the test process stays as it was.
#[cfg(all(test, target_os = "linux"))]
mod confined {
    use super::FolderReach;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    struct Layout {
        _root: tempfile::TempDir,
        project: PathBuf,
        other_project: PathBuf,
        home: PathBuf,
        extra: PathBuf,
        reference: PathBuf,
        kept: PathBuf,
        audit: PathBuf,
    }

    fn layout() -> Layout {
        let root = tempfile::tempdir().unwrap();
        let at = |p: &str| root.path().join(p);
        let (project, other_project, home) = (at("project"), at("other"), at("home"));
        let (extra, reference, kept) = (at("extra"), at("reference"), at("state/sessions"));
        for dir in [&project, &other_project, &extra, &reference, &kept] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for dir in [
            ".ssh",
            ".config/sven",
            ".cargo/registry",
            ".rustup/toolchains",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join(".ssh/id_ed25519"), "private key").unwrap();
        std::fs::write(home.join(".config/sven/remote.yaml"), "token: secret").unwrap();
        std::fs::write(home.join(".rustup/toolchains/rustc"), "compiler").unwrap();
        std::fs::write(other_project.join("notes.txt"), "another project").unwrap();
        std::fs::write(reference.join("spec.txt"), "reference").unwrap();
        let audit = root.path().join("state/audit/project.jsonl");
        std::fs::create_dir_all(audit.parent().unwrap()).unwrap();
        std::fs::write(&audit, "").unwrap();
        let canonical = |p: PathBuf| p.canonicalize().unwrap();
        Layout {
            project: canonical(project),
            other_project: canonical(other_project),
            home: canonical(home),
            extra: canonical(extra),
            reference: canonical(reference),
            kept: canonical(kept),
            audit: canonical(audit),
            _root: root,
        }
    }

    fn denied(result: std::io::Result<()>, what: &str) {
        let error = result.expect_err(what);
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied,
            "{what}: {error}"
        );
    }

    /// A shell command started by the confined host, as the `shell` tool and
    /// the server's terminals start theirs; true if it succeeded. Builtins
    /// only, so the result does not depend on which coreutils the host has.
    fn shell(script: &str) -> bool {
        Command::new("/bin/sh")
            .args(["-c", script])
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[test]
    fn a_confined_host_reaches_its_folder_and_declared_paths_and_nothing_else() {
        let l = layout();
        let reach = FolderReach {
            working_dir: l.project.clone(),
            allow_write: vec![l.extra.clone()],
            allow_read: vec![l.reference.clone()],
            home: Some(l.home.clone()),
            host_dirs: vec![l.kept.clone()],
            host_files: vec![l.audit.clone()],
        };
        let paths = (l.project.clone(), l.home.clone(), l.other_project.clone());
        let (extra, reference, kept, audit) = (
            l.extra.clone(),
            l.reference.clone(),
            l.kept.clone(),
            l.audit.clone(),
        );
        std::thread::spawn(move || {
            let (project, home, other) = paths;
            reach.confine().expect("this kernel confines");

            // Its folder and the directories named read-write: everything.
            let mine = project.join("src/main.rs");
            std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
            std::fs::write(&mine, "fn main() {}").unwrap();
            std::fs::write(extra.join("out.bin"), "x").unwrap();
            // Read-only ones: read, never written.
            assert_eq!(
                std::fs::read_to_string(reference.join("spec.txt")).unwrap(),
                "reference"
            );
            denied(
                std::fs::write(reference.join("spec.txt"), "x"),
                "writing a read-only path",
            );
            // The package caches are written, the toolchains only read.
            std::fs::write(home.join(".cargo/registry/index"), "x").unwrap();
            assert!(std::fs::read(home.join(".rustup/toolchains/rustc")).is_ok());
            denied(
                std::fs::write(home.join(".rustup/toolchains/rustc"), "x"),
                "replacing a toolchain",
            );
            // What the host keeps itself.
            std::fs::write(kept.join("session.json"), "{}").unwrap();
            std::fs::write(&audit, "{}\n").unwrap();
            denied(
                std::fs::write(audit.with_file_name("other-project.jsonl"), "x"),
                "another project's audit log",
            );
            // The system: read, never written.
            assert!(std::fs::read_dir("/etc").is_ok(), "listing /etc");
            denied(std::fs::write("/etc/sven-escape", "x"), "writing /etc");

            // The rest of the machine: refused.
            denied(
                std::fs::read_to_string(home.join(".ssh/id_ed25519")).map(drop),
                "reading a private key",
            );
            denied(
                std::fs::read_to_string(home.join(".config/sven/remote.yaml")).map(drop),
                "reading sven's sign-in",
            );
            denied(
                std::fs::read_dir(&home).map(drop),
                "listing the home directory",
            );
            denied(
                std::fs::read_to_string(other.join("notes.txt")).map(drop),
                "reading another project",
            );
            denied(
                std::fs::write(std::env::temp_dir().join("sven-folder-escape"), "x"),
                "writing the shared temp directory",
            );

            // What it starts is held the same: a command reaches the folder
            // and nothing outside it.
            let quoted = |p: &Path| format!("'{}'", p.display());
            assert!(shell(&format!(
                "echo built > {}",
                quoted(&project.join("built"))
            )));
            assert!(!shell(&format!(
                "exec 3< {}",
                quoted(&home.join(".ssh/id_ed25519"))
            )));
            assert!(!shell(&format!(
                "echo x > {}",
                quoted(&other.join("planted"))
            )));
            // A program that reads its own process entry (rust coreutils
            // do, at start-up) still runs.
            assert!(shell("exec 3< /proc/self/auxv"));
        })
        .join()
        .expect("the confined side holds");
        assert!(!l.other_project.join("planted").exists());
        assert_eq!(
            std::fs::read_to_string(l.project.join("built")).unwrap(),
            "built\n"
        );
    }
}
