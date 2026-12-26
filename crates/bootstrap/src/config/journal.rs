// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that never fill
// the disk they are kept on, for its clients. If your team needs expertise in
// durable records of long-running agents then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The `journal` section: how the record of a conversation treats the disk it
//! is on. See `docs/internals/journal.md`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sven_journal::CommandOutputs;
use sven_tool_api::events::ToolEvent;
use tokio::sync::mpsc;

/// `journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct JournalConfig {
    /// The room, in MiB, that the whole outputs of commands leave free on the
    /// disk the conversations are kept on. No output has a limit of its own:
    /// one stops being kept when less than this is available, and its entry
    /// says how much of it there is. The command goes on. `0` leaves none.
    pub min_free_disk_mb: u64,
}

impl Default for JournalConfig {
    fn default() -> Self {
        Self {
            min_free_disk_mb: sven_journal::DEFAULT_MIN_FREE_BYTES / MIB,
        }
    }
}

const MIB: u64 = 1024 * 1024;

impl JournalConfig {
    /// `outputs` as this section says, telling the person through the
    /// session's `events` when the disk runs low.
    pub(crate) fn outputs(
        self,
        outputs: CommandOutputs,
        events: &mpsc::Sender<ToolEvent>,
    ) -> CommandOutputs {
        // Weak: a session's tools end with its events' last sender.
        let events = events.downgrade();
        outputs
            .leaving_free(self.min_free_disk_mb.saturating_mul(MIB))
            .telling(move |text| {
                let told = events
                    .upgrade()
                    .is_some_and(|e| e.try_send(ToolEvent::Notice(text.clone())).is_ok());
                if !told {
                    tracing::warn!("{text}");
                }
            })
    }
}
