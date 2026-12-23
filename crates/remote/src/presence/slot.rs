// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A client's presence slot: the instance id it renews as and the last
//! generation it used, kept in `<dir>/<client>-<n>.json` and locked
//! (`flock`) while the process lives, so two clients running at once never
//! share an instance and the next one in a freed slot continues its
//! generations. Without a directory, or where a slot cannot be locked or
//! kept, the client renews as a fresh instance of its own: presence still
//! works, a crashed client's lease just lapses instead of being replaced.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sven_control::presence::{is_instance_id, PresenceClient, MAX_GENERATION};

use super::Generations;

/// The most slots one client kind uses on a computer: as many of its
/// clients running at once.
const SLOTS: usize = 64;

#[derive(Serialize, Deserialize)]
struct Kept {
    instance: String,
    generation: u64,
}

/// A claimed slot, held until dropped.
pub(crate) struct Slot {
    client: PresenceClient,
    instance: String,
    generation: u64,
    /// The locked file it is kept in; none for a slot of this process only.
    file: Option<File>,
}

impl Slot {
    /// Claims the first free slot of `client` in `dir`, as a new connection
    /// of its instance (a generation larger than the slot's last).
    pub(crate) fn claim(dir: Option<&Path>, client: PresenceClient) -> Self {
        let claimed = dir.and_then(|dir| {
            std::fs::create_dir_all(dir)
                .map_err(|e| tracing::debug!("presence: {}: {e}", dir.display()))
                .ok()?;
            (0..SLOTS).find_map(|n| {
                Self::try_claim(&dir.join(format!("{}-{n}.json", client.as_str())), client)
            })
        });
        claimed.unwrap_or_else(|| Self {
            client,
            instance: new_instance(client),
            generation: 1,
            file: None,
        })
    }

    fn try_claim(path: &Path, client: PresenceClient) -> Option<Self> {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()?;
        if !lock(&file) {
            return None;
        }
        let mut text = String::new();
        let kept = file
            .read_to_string(&mut text)
            .ok()
            .and_then(|_| serde_json::from_str::<Kept>(&text).ok())
            .filter(|kept| is_instance_id(&kept.instance) && kept.generation < MAX_GENERATION);
        let mut slot = match kept {
            Some(kept) => Self {
                client,
                instance: kept.instance,
                generation: kept.generation,
                file: Some(file),
            },
            None => Self {
                client,
                instance: new_instance(client),
                generation: 0,
                file: Some(file),
            },
        };
        slot.next();
        Some(slot)
    }

    fn keep(&mut self) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let text = serde_json::to_string(&Kept {
            instance: self.instance.clone(),
            generation: self.generation,
        })
        .unwrap_or_default();
        let written = file
            .set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)))
            .and_then(|_| file.write_all(text.as_bytes()))
            .and_then(|()| file.sync_data());
        if let Err(e) = written {
            tracing::debug!("presence: the slot could not be kept: {e}");
        }
    }
}

impl Drop for Slot {
    /// Frees the slot now. Closing the file alone does not: a `flock` belongs
    /// to the open file description, which a child forked by any thread of
    /// this process shares until it execs, so the slot would stay taken for
    /// as long as such a child lived. Unlocking releases it for every
    /// descriptor that shares it.
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            unlock(file);
        }
    }
}

impl Generations for Slot {
    fn instance(&self) -> &str {
        &self.instance
    }

    fn current(&self) -> u64 {
        self.generation
    }

    fn next(&mut self) -> u64 {
        // At the bound (never in practice) a fresh instance starts over.
        if self.generation >= MAX_GENERATION {
            self.instance = new_instance(self.client);
            self.generation = 0;
        }
        self.generation += 1;
        self.keep();
        self.generation
    }
}

/// A random instance id: the client's name and 128 random bits, in hex.
fn new_instance(client: PresenceClient) -> String {
    use rand::Rng as _;
    format!(
        "{}-{:032x}",
        client.as_str(),
        rand::thread_rng().gen::<u128>()
    )
}

/// Takes the file's lock without waiting; `false` when another process holds
/// it. The lock goes with the file, whichever way the process ends.
#[cfg(unix)]
fn lock(file: &File) -> bool {
    use std::os::fd::AsRawFd as _;
    // SAFETY: flock on a descriptor this process owns; no memory is touched.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Releases the file's lock, for every descriptor of its open description.
#[cfg(unix)]
fn unlock(file: &File) {
    use std::os::fd::AsRawFd as _;
    // SAFETY: flock on a descriptor this process owns; no memory is touched.
    unsafe {
        libc::flock(file.as_raw_fd(), libc::LOCK_UN);
    }
}

/// Without `flock`, no slot is shared: each client is an instance of its own.
#[cfg(not(unix))]
fn lock(_: &File) -> bool {
    false
}

#[cfg(not(unix))]
fn unlock(_: &File) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_client_in_a_freed_slot_renews_its_instance_with_a_larger_generation() {
        let dir = tempfile::tempdir().unwrap();
        let first = Slot::claim(Some(dir.path()), PresenceClient::Cli);
        let (instance, generation) = (first.instance.clone(), first.generation);
        assert!(is_instance_id(&instance), "{instance}");
        // A second client running at once takes another slot.
        let second = Slot::claim(Some(dir.path()), PresenceClient::Cli);
        assert_ne!(second.instance, instance);
        // A child forked by another thread shares the slot file's open
        // description until it execs; the slot is freed all the same.
        let _forked = first.file.as_ref().map(|f| f.try_clone().unwrap());
        drop(first);
        let mut again = Slot::claim(Some(dir.path()), PresenceClient::Cli);
        assert_eq!(again.instance, instance);
        assert!(again.generation > generation);
        let before = again.generation;
        assert_eq!(again.next(), before + 1, "a new connection is larger still");
        drop(again);
        let kept = Slot::claim(Some(dir.path()), PresenceClient::Cli);
        assert_eq!(kept.generation, before + 2, "kept across processes");
    }

    #[test]
    fn without_a_directory_a_client_is_an_instance_of_its_own() {
        let slot = Slot::claim(None, PresenceClient::Ide);
        assert!(slot.instance.starts_with("ide-") && is_instance_id(&slot.instance));
        assert_eq!(slot.generation, 1);
    }
}
