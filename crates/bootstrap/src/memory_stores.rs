// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for hosting many agent sessions in
// one small process for its clients. If your team needs expertise in keeping
// per-session resources flat then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The semantic memory stores the sessions of one host share.
//!
//! A host that keeps many sessions (an editor's agent server, a remote
//! control host) opened the memory database once per session: a connection,
//! its page cache and two descriptors each, for a database whose store is
//! built to be shared (clones share one connection, which serializes
//! writers; who may see what is decided per call). The host owns one
//! [`MemoryStores`] and hands it to every session it opens; the first session
//! that needs a home's store opens it, the others reuse it.

#[cfg(feature = "memory")]
use std::collections::HashMap;
#[cfg(feature = "memory")]
use std::path::{Path, PathBuf};
#[cfg(feature = "memory")]
use std::sync::Arc;

/// One open memory store per home, for every session of a host. Cheap to
/// clone: clones share the stores. A store that could not be opened is not
/// kept, so a later session tries again.
#[derive(Clone, Default)]
pub struct MemoryStores {
    #[cfg(feature = "memory")]
    opened: Arc<tokio::sync::Mutex<HashMap<PathBuf, Arc<dyn sven_memory_api::MemoryStore>>>>,
}

impl std::fmt::Debug for MemoryStores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryStores").finish_non_exhaustive()
    }
}

#[cfg(feature = "memory")]
impl MemoryStores {
    /// The store below `home`, opened on first use; `None` without a home or
    /// when it cannot be opened (see [`open_memory_store`]).
    pub(crate) async fn open(
        &self,
        home: Option<&Path>,
    ) -> Option<Arc<dyn sven_memory_api::MemoryStore>> {
        let home = home?;
        // Held while opening, so two sessions starting at once open it once.
        let mut opened = self.opened.lock().await;
        if let Some(store) = opened.get(home) {
            return Some(Arc::clone(store));
        }
        let store = open_memory_store(home).await?;
        opened.insert(home.to_path_buf(), Arc::clone(&store));
        Some(store)
    }
}

/// The memory store (SQLite) for the `semantic_memory` tool, kept below `home`.
///
/// Without a home the session has no store and the tool is not offered: nothing
/// is looked up and nothing is created.
///
/// The rows of the store that predates the memory contract move into the
/// personal space on the first open; later opens find nothing to move. Opening
/// fails only on a broken on-disk state (permissions, corruption, a newer
/// schema). That is not fatal to the session: the tool is left unregistered
/// and the reason logged, exactly like a missing MCP tool.
#[cfg(feature = "memory")]
async fn open_memory_store(home: &Path) -> Option<Arc<dyn sven_memory_api::MemoryStore>> {
    let opened = async {
        let store = sven_memory_sqlite::SqliteMemory::open_in_home(Some(home))?;
        let moved = store
            .import_legacy(&sven_memory_api::SpaceId::new(sven_memory::PERSONAL_SPACE))
            .await?;
        if moved.imported > 0 || moved.kept > 0 {
            tracing::info!(
                imported = moved.imported,
                kept = moved.kept,
                "moved the previous memory store's rows into the personal space"
            );
        }
        Ok::<_, sven_memory_api::MemoryError>(store)
    }
    .await;
    match opened {
        Ok(store) => Some(Arc::new(store)),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "failed to open semantic memory store; semantic_memory tool will not be registered"
            );
            None
        }
    }
}

#[cfg(all(test, feature = "memory"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sessions_of_one_host_share_a_homes_store_and_not_another_homes() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let stores = MemoryStores::default();
        let first = stores.open(Some(one.path())).await.expect("opened");
        let again = stores.clone().open(Some(one.path())).await.expect("opened");
        assert!(Arc::ptr_eq(&first, &again), "one store for one home");
        let elsewhere = stores.open(Some(other.path())).await.expect("opened");
        assert!(!Arc::ptr_eq(&first, &elsewhere));
        assert!(stores.open(None).await.is_none());
    }

    #[tokio::test]
    async fn a_store_that_could_not_be_opened_is_tried_again() {
        let home = tempfile::tempdir().unwrap();
        // A file where the store's directory goes: it cannot be created.
        std::fs::write(home.path().join(".config"), "not a directory").unwrap();
        let stores = MemoryStores::default();
        assert!(stores.open(Some(home.path())).await.is_none());
        std::fs::remove_file(home.path().join(".config")).unwrap();
        assert!(stores.open(Some(home.path())).await.is_some());
    }
}
