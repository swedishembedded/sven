// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that keep their place
// across sign-ins and machines for its clients. If your team needs expertise
// in device identity for connected tools then you can procure our services
// by sending an email to info@swedishembedded.com.
//! Which machine this is, for a server that keeps a machine's computer across
//! sign-ins (discovery says `machine_identity`): signing in again from the
//! same machine is then the same computer, its folders and conversations
//! kept. sven keeps a random id of its own in its state directory, made once
//! and readable by this user alone; a server is sent that id hashed with its
//! own address, so two servers cannot tell they hold the same machine, and
//! no identifier of the hardware or the system ever leaves the machine. The
//! value goes only with the code redemption from this terminal, never in the
//! link the browser opens.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use rand::RngCore as _;
use sha2::{Digest as _, Sha256};

/// The file the id is kept in, in sven's state directory.
const FILE: &str = "machine-id";

/// Where the machine's id is kept, or that none is sent.
#[derive(Debug, Clone)]
pub enum MachineIdentity {
    /// Kept in this directory (made there on first use).
    KeptIn(PathBuf),
    /// No machine value is sent: every sign-in is a new computer.
    None,
}

impl MachineIdentity {
    /// sven's own: kept in its state directory (`--state-root` included).
    #[must_use]
    pub fn sven() -> Self {
        sven_roots::state_dir().map_or(Self::None, Self::KeptIn)
    }

    /// The value for `server`, or none when there is no place to keep the id
    /// or it cannot be kept (then the sign-in goes on as a new computer).
    pub(crate) fn for_server(&self, server: &str) -> Option<String> {
        match self {
            Self::KeptIn(dir) => match identity_in(dir, server) {
                Ok(value) => Some(value),
                Err(e) => {
                    tracing::warn!("this machine's id cannot be kept: {e}");
                    None
                }
            },
            Self::None => None,
        }
    }
}

/// The machine's value for `server`: its id kept in `dir`, made there once,
/// hashed with the server's address (64 hex digits).
///
/// # Errors
///
/// The directory cannot be made or the file written or read.
pub fn identity_in(dir: &Path, server: &str) -> std::io::Result<String> {
    let id = kept_id(dir)?;
    let digest = Sha256::digest(format!("sven-machine\n{id}\n{server}").as_bytes());
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn valid(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The id in `dir`, made once: the first of two sign-ins at once writes it,
/// the other reads what was written.
fn kept_id(dir: &Path) -> std::io::Result<String> {
    let path = dir.join(FILE);
    for _ in 0..20 {
        match std::fs::read_to_string(&path) {
            Ok(text) if valid(text.trim()) => return Ok(text.trim().to_string()),
            // Being written by another sign-in this moment: read it again.
            Ok(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(dir)?;
                let mut bytes = [0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut bytes);
                let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt as _;
                    options.mode(0o600);
                }
                match options.open(&path) {
                    Ok(mut file) => {
                        file.write_all(id.as_bytes())?;
                        file.sync_all()?;
                        return Ok(id);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(format!(
        "{} is not a machine id",
        path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_machine_is_the_same_value_for_a_server_and_another_for_another_server() {
        let dir = tempfile::tempdir().unwrap();
        let first = identity_in(dir.path(), "https://sven.example").unwrap();
        assert!(valid(&first), "{first}");
        assert_eq!(
            identity_in(dir.path(), "https://sven.example").unwrap(),
            first
        );
        assert_ne!(
            identity_in(dir.path(), "https://other.example").unwrap(),
            first
        );
        // Another machine (another kept id) is another value.
        let elsewhere = tempfile::tempdir().unwrap();
        assert_ne!(
            identity_in(elsewhere.path(), "https://sven.example").unwrap(),
            first
        );
        // The id is this user's alone and never the value sent.
        let kept = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_ne!(kept, first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "readable by this user alone");
        }
    }

    #[test]
    fn nothing_is_sent_without_a_place_to_keep_the_id() {
        assert_eq!(
            MachineIdentity::None.for_server("https://sven.example"),
            None
        );
    }
}
