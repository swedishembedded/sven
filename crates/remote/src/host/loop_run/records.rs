// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping complete, verifiable
// records of agent runs, for its clients. If your team needs expertise in
// auditable agent execution then you can procure our services by sending an
// email to info@swedishembedded.com.
//! A loop run's records, kept with the server: at its end and at a pause the
//! host stores the run's ATIF trajectory and its audit log as payloads of
//! the conversation's journal, and the `run_ended` entry it then writes names
//! each by digest (`trajectory`, `audit`). A payload holds at most
//! [`PAYLOAD_LIMIT`] bytes: a longer record keeps its first bytes (up to the
//! last line break within the limit, when it has one) and the entry states
//! the cut. A record the server did not store is not named; the journal flags
//! why instead, so the gap is said.

use sha2::{Digest, Sha256};
use sven_control::remote::PAYLOAD_LIMIT;
use sven_journal::{Body, RecordCut, RunRecord};
use sven_sdk::RunRecords;
use uuid::Uuid;

use super::super::journals::Journals;

/// What the server kept of a run's records, and what it did not.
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

/// Stores `records` with the server as payloads of `conversation`'s journal.
pub(super) async fn keep(journals: &Journals, conversation: Uuid, records: RunRecords) -> Kept {
    let mut gaps = Vec::new();
    let trajectory = keep_one(
        journals,
        conversation,
        "trajectory",
        records.trajectory,
        &mut gaps,
    )
    .await;
    let audit = keep_one(
        journals,
        conversation,
        "audit log",
        records.audit,
        &mut gaps,
    )
    .await;
    Kept {
        trajectory,
        audit,
        gaps,
    }
}

/// Stores one record, `name`d in the gap it leaves when it is not stored.
async fn keep_one(
    journals: &Journals,
    conversation: Uuid,
    name: &str,
    bytes: Option<Vec<u8>>,
    gaps: &mut Vec<String>,
) -> Option<RunRecord> {
    let (payload, cut) = cut_to(bytes?, PAYLOAD_LIMIT);
    let record = RunRecord {
        digest: format!("{:x}", Sha256::digest(&payload)),
        bytes: payload.len() as u64,
        cut,
    };
    match journals
        .put_payload(conversation, &record.digest, payload)
        .await
    {
        Ok(()) => Some(record),
        Err(e) => {
            gaps.push(format!(
                "the run's {name} was not kept by the server: {e:#}"
            ));
            None
        }
    }
}

/// `bytes` cut to at most `limit`: whole when they fit, else their first
/// bytes up to the last line break within the limit (all `limit` when there
/// is none), with the cut.
fn cut_to(mut bytes: Vec<u8>, limit: usize) -> (Vec<u8>, Option<RecordCut>) {
    if bytes.len() <= limit {
        return (bytes, None);
    }
    let total = bytes.len();
    let keep = bytes[..limit]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(limit, |at| at + 1);
    bytes.truncate(keep);
    let cut = RecordCut {
        total_bytes: total as u64,
        kept_bytes: keep as u64,
    };
    (bytes, Some(cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_that_fits_is_whole_and_a_longer_one_keeps_whole_lines() {
        assert_eq!(cut_to(b"a\nb\n".to_vec(), 4), (b"a\nb\n".to_vec(), None));
        let (kept, cut) = cut_to(b"one\ntwo\nthree\n".to_vec(), 10);
        assert_eq!(kept, b"one\ntwo\n");
        assert_eq!(
            cut,
            Some(RecordCut {
                total_bytes: 14,
                kept_bytes: 8
            })
        );
        let (kept, cut) = cut_to(b"{\"steps\":[1,2,3]}".to_vec(), 5);
        assert_eq!(kept, b"{\"ste", "no line break: the limit");
        assert_eq!(cut.map(|c| c.kept_bytes), Some(5));
    }
}
