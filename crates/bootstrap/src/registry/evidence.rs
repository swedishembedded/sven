// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping agent context small
// without losing evidence for its clients. If your team needs expertise in
// agent context management then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Where a session's tools give earlier evidence back from: its own chunk
//! store, the delegating session's, and its conversation's journal.

use std::sync::Arc;

use sven_chunks::EXPAND_TOOL_NAME;
use sven_tool_api::PathScope;
use sven_tool_registry::ToolRegistry;
use sven_tools_ctx::{ChunkExpander, JournalRecall, ReferenceTool};

use super::IntegrationProviders;
use crate::Config;

impl IntegrationProviders {
    /// The expansion the session's tools offer: of its own chunks when
    /// addressable context is on, and of the delegating session's snapshot
    /// when it was briefed with one.
    pub(super) fn expander(&self) -> Option<ChunkExpander> {
        let own = self
            .chunks
            .as_ref()
            .map(|c| ChunkExpander::new(c.store().clone(), c.probe()));
        match (own, &self.shared_evidence) {
            (Some(own), Some(shared)) => Some(own.with_snapshot(shared.store.clone())),
            (None, Some(shared)) => Some(ChunkExpander::new(
                shared.store.clone(),
                Arc::clone(&shared.probe),
            )),
            (own, None) => own,
        }
    }
}

/// A profile without the full `context` tool still has to answer the
/// references a shortened result carries and the ids a compaction's recall
/// index lists: it gets a `context` tool of the actions that give evidence
/// back. A recalled file read is compared with the file now through `scope`.
pub(super) fn register_reference_tool(
    reg: &mut ToolRegistry,
    integrations: &IntegrationProviders,
    scope: &PathScope,
) {
    if reg.get(EXPAND_TOOL_NAME).is_some() {
        return;
    }
    let recall = integrations
        .journal
        .clone()
        .map(|journal| JournalRecall::new(journal.reader).with_scope(scope.clone()));
    if let Some(tool) = ReferenceTool::new(integrations.expander(), recall) {
        reg.register(tool);
    }
}

/// The delegating session's store, when this session was started with one.
/// A store that cannot be opened is logged: the child then works from the
/// brief's own text, and an expansion of a shared id says the chunk is unknown.
pub(super) fn shared_evidence(config: &Config) -> Option<crate::evidence_share::SharedEvidence> {
    let dir = config.context.evidence_store.as_deref()?;
    match crate::evidence_share::SharedEvidence::open(dir) {
        Ok(shared) => Some(shared),
        Err(e) => {
            tracing::warn!(error = %e, "the delegating session's chunk store could not be opened");
            None
        }
    }
}
