// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping complete, verifiable
// records of agent runs, for its clients. If your team needs expertise in
// auditable agent execution then you can procure our services by sending an
// email to info@swedishembedded.com.
//! A loop run's records: at its end and at a pause the host keeps the run's
//! ATIF trajectory and its audit log whole beside the conversation's journal,
//! and the `run_ended` entry it then writes names each by digest
//! (`trajectory`, `audit`). They are sent to the server before the entry, so
//! a host that is stopped right after a run has handed them over; a record
//! the server cannot take now is sent later, as every content an entry names
//! ([`super::super::journals`]). A record that could not be written is not
//! named; the journal flags why instead, so the gap is said.

use sven_journal::{Body, Journal, RunRecord};
use sven_sdk::RunRecords;
use uuid::Uuid;

use super::super::journals::Journals;

/// What was kept of a run's records, and what was not.
#[derive(Debug, Default)]
pub(super) struct Kept {
    trajectory: Option<RunRecord>,
    audit: Option<RunRecord>,
    /// Why a record is not named, one line each.
    pub(super) gaps: Vec<String>,
}

impl Kept {
    /// Names the kept records in `end`, a `run_ended`.
    pub(super) fn name_in(&self, end: &mut Body) {
        if let Body::RunEnded {
            trajectory, audit, ..
        } = end
        {
            trajectory.clone_from(&self.trajectory);
            audit.clone_from(&self.audit);
        }
    }
}

/// Keeps `records` beside `journal`, the journal of `conversation`, and
/// sends them to the server.
pub(super) async fn keep(
    journals: Option<&Journals>,
    journal: &Journal,
    conversation: Uuid,
    records: RunRecords,
) -> Kept {
    let mut kept = Kept::default();
    let Kept {
        trajectory,
        audit,
        gaps,
    } = &mut kept;
    for (name, bytes, place) in [
        ("trajectory", records.trajectory, trajectory),
        ("audit log", records.audit, audit),
    ] {
        let Some(bytes) = bytes else { continue };
        match keep_one(journal, bytes).await {
            Ok(record) => {
                if let Some(Err(e)) = match journals {
                    Some(journals) => Some(journals.send_kept(conversation, &record.digest).await),
                    None => None,
                } {
                    tracing::info!(
                        "conversation {conversation}: a run's {name} is sent later: {e:#}"
                    );
                }
                *place = Some(record);
            }
            Err(e) => gaps.push(format!("the run's {name} was not kept: {e:#}")),
        }
    }
    kept
}

/// Keeps one record, whole, beside `journal`.
async fn keep_one(journal: &Journal, bytes: Vec<u8>) -> anyhow::Result<RunRecord> {
    let journal = journal.clone();
    let record = tokio::task::spawn_blocking(move || -> std::io::Result<RunRecord> {
        Ok(RunRecord {
            digest: journal.keep(&bytes)?,
            bytes: bytes.len() as u64,
            cut: None,
        })
    })
    .await??;
    Ok(record)
}
