// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the whole output of
// agent commands without holding it in memory, for its clients. If your team
// needs expertise in running commands for LLM agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The whole output of one command on its way to the conversation's journal
//! (`sven_journal::CommandOutputs`), beside the output buffer the model reads.
//!
//! What is on its way is bounded ([`IN_FLIGHT_BYTES`]): a command that writes
//! faster than the disk takes it waits for the disk, as it would when writing
//! to a file.

use std::sync::Arc;

use sven_journal::{CommandOutputs, KeptOutput, OutputWriter};
use sven_vocab::{OutputCut, ResultRecord, ToolOutput};
use tokio::sync::Semaphore;

/// The most output of one command in memory between its pipe and the disk.
const IN_FLIGHT_BYTES: usize = 4 * 1024 * 1024;

pub(super) struct WholeOutput {
    writer: OutputWriter,
    in_flight: Arc<Semaphore>,
}

impl WholeOutput {
    /// The output of the call `call_id`; `None` where the conversation keeps
    /// no journal.
    pub(super) fn open(outputs: Option<&CommandOutputs>, call_id: &str) -> Option<Self> {
        Some(Self {
            writer: outputs?.open(call_id, "shell")?,
            in_flight: Arc::new(Semaphore::new(IN_FLIGHT_BYTES)),
        })
    }

    /// Takes `bytes`, leaving it empty, once there is room for them. Nothing
    /// is taken when the call is dropped while it waits.
    pub(super) async fn write(&self, bytes: &mut Vec<u8>) {
        let weight = u32::try_from(bytes.len().min(IN_FLIGHT_BYTES)).unwrap_or(u32::MAX);
        let room = Arc::clone(&self.in_flight).acquire_many_owned(weight).await;
        self.writer.write(std::mem::take(bytes), room);
    }

    /// Takes the last `bytes` of a call that is being dropped.
    pub(super) fn write_last(&self, bytes: Vec<u8>) {
        self.writer.write(bytes, ());
    }

    /// The command returned its result.
    pub(super) fn finish(self) -> Arc<KeptOutput> {
        self.writer.finish()
    }
}

/// `output`, of which the tool left part out (`cut`), with the whole of it
/// for the journal when that is kept.
pub(super) fn cut_with_whole(
    mut output: ToolOutput,
    cut: OutputCut,
    whole: Option<Arc<KeptOutput>>,
) -> ToolOutput {
    output = output.with_cut(cut);
    if let Some(whole) = whole {
        whole.attach(
            output
                .record
                .get_or_insert_with(Box::<ResultRecord>::default),
        );
    }
    output
}
