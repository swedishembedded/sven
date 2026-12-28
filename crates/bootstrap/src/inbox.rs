// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that learn under their operator's
// control, for its clients. If your team needs expertise in self-improving
// agents with a human in the loop then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The inbox of what an agent proposed to learn (SL-SPEC-011 LRN-5): the
//! instincts of the person's memory, with their state, for a person to read
//! and to reject. An instinct becomes active only on verified evidence that
//! it helped (LRN-2), never by a click. A sven built without memory has no
//! instincts: its inbox is empty and a rejection finds nothing.

use std::path::Path;

/// One proposed instinct.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InboxItem {
    /// The record's id, which `reject` takes.
    pub id: String,
    pub label: String,
    /// The habit, one field a line.
    pub text: String,
}

/// The instincts of the person's memory below `home`; none without a store.
///
/// # Errors
///
/// The store refused the read.
pub async fn instincts(home: &Path) -> anyhow::Result<Vec<InboxItem>> {
    #[cfg(not(feature = "memory"))]
    {
        let _ = home;
        Ok(Vec::new())
    }
    #[cfg(feature = "memory")]
    {
        let Some(store) = crate::memory_stores::MemoryStores::default()
            .open(Some(home))
            .await
        else {
            return Ok(Vec::new());
        };
        let (space, access) = personal();
        let sources = store
            .list_sources(&access, &space, Some(sven_memory_api::INSTINCT_TAG))
            .await?;
        let mut items = Vec::new();
        for source in sources {
            let mut request = sven_memory_api::RetrievalRequest::new(source.label.clone(), 20);
            request.spaces = Some([space.clone()].into());
            let hits = store
                .retrieve(&access, request)
                .await
                .map(|r| r.hits)
                .unwrap_or_default();
            let text = hits
                .into_iter()
                .find(|h| h.unit.source_id == source.source_id)
                .map(|h| h.unit.text)
                .unwrap_or_default();
            items.push(InboxItem {
                id: source.source_id.to_string(),
                label: source.label,
                text,
            });
        }
        Ok(items)
    }
}

/// Removes the instinct `id` from the person's memory: the person rejected
/// it. Whether anything was removed.
///
/// # Errors
///
/// The store refused the change.
pub async fn reject(home: &Path, id: &str) -> anyhow::Result<bool> {
    #[cfg(not(feature = "memory"))]
    {
        let _ = home;
        anyhow::bail!("no instinct {id}: this sven is built without memory")
    }
    #[cfg(feature = "memory")]
    {
        let Some(store) = crate::memory_stores::MemoryStores::default()
            .open(Some(home))
            .await
        else {
            return Ok(false);
        };
        let (space, access) = personal();
        let source = sven_memory_api::SourceId::new(id);
        let tagged = store
            .list_sources(&access, &space, Some(sven_memory_api::INSTINCT_TAG))
            .await?
            .into_iter()
            .any(|s| s.source_id == source);
        anyhow::ensure!(tagged, "no instinct {id} in your memory");
        Ok(store.delete_source(&access, &space, &source).await?)
    }
}

#[cfg(feature = "memory")]
fn personal() -> (sven_memory_api::SpaceId, sven_memory_api::AccessContext) {
    let space = sven_memory_api::SpaceId::new(sven_memory::PERSONAL_SPACE);
    let access = sven_memory_api::AccessContext::new("sven").writing(
        space.clone(),
        &[
            sven_memory_api::Permission::Ingest,
            sven_memory_api::Permission::Delete,
        ],
    );
    (space, access)
}
