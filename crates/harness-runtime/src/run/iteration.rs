// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The progress of an `iterate` step, as the run state records it.
//!
//! A `for_each` freezes its collection into [`WorkItem`]s the first time the
//! step runs; their statuses, the next item to start and a digest call in
//! flight make up the step's [`IterationState`]. The machine drives the loop;
//! keeping its progress in the run state is what lets a resumed run continue
//! at the item it was on.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Where an item is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    /// Not started.
    Pending,
    /// Its body is running (or was, when the run was suspended).
    Active,
    /// Its body finished with every check passed.
    Completed,
    /// A check of its body failed for good in a loop with
    /// `on_item_failure`: the item was rolled back and the loop went on.
    Failed,
}

/// One frozen item of a `for_each`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkItem {
    /// The item's identity, from the collection's `id` field.
    pub id: String,
    /// The item as it was when the collection was frozen.
    pub value: Value,
    /// SHA-256 of the item's canonical JSON.
    pub input_digest: String,
    /// Where the item is.
    pub status: ItemStatus,
    /// How many times its body has been started.
    pub attempts: u32,
    /// For a completed item, the digest of the plan whose checks it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_under: Option<String>,
    /// For a completed item of a loop with `covers`, the digest of the files
    /// it covered when it completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_digest: Option<String>,
    /// For a failed item, why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// An `iterate` step's progress, in the run state under the step's id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IterationState {
    /// The frozen items of a `for_each`; empty for an `until`.
    #[serde(default)]
    pub items: Vec<WorkItem>,
    /// Index of the next item to start.
    #[serde(default)]
    pub next: usize,
    /// Index of the item whose body is running.
    #[serde(default)]
    pub active: Option<usize>,
    /// For an `until`, how many times the body has been entered.
    #[serde(default)]
    pub entries: u64,
    /// SHA-256 of the collection as it was read, for a file source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<String>,
    /// The digest call in flight, when the loop is waiting for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digesting: Option<DigestOp>,
}

impl IterationState {
    /// How many items are completed.
    #[must_use]
    pub fn completed_items(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ItemStatus::Completed)
            .count()
    }

    /// How many items failed.
    #[must_use]
    pub fn failed_items(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ItemStatus::Failed)
            .count()
    }

    /// `total`, `completed`, `failed`, `pending` (neither completed nor
    /// failed) and `unfinished` (not completed).
    pub(crate) fn summary(&self) -> Value {
        let total = self.items.len();
        let (completed, failed) = (self.completed_items(), self.failed_items());
        json!({
            "total": total,
            "completed": completed,
            "failed": failed,
            "pending": total - completed - failed,
            "unfinished": total - completed,
        })
    }
}

/// What a reconciliation did to a loop's items.
pub(crate) struct Reconciled {
    pub(crate) kept: u64,
    pub(crate) invalidated: u64,
    pub(crate) added: u64,
    pub(crate) removed: u64,
}

impl IterationState {
    /// Merges `fresh` (the collection read again) into the items by id, in
    /// the fresh order. An item whose content is unchanged keeps its status;
    /// a completed item whose content changed is pending again (a result is
    /// only evidence about the content it was produced for); new ids start
    /// pending and ids the collection no longer holds are dropped.
    pub(crate) fn reconcile(
        &mut self,
        fresh: Vec<WorkItem>,
        source_digest: Option<String>,
    ) -> Reconciled {
        let mut old: std::collections::BTreeMap<String, WorkItem> = std::mem::take(&mut self.items)
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut record = Reconciled {
            kept: 0,
            invalidated: 0,
            added: 0,
            removed: 0,
        };
        for item in fresh {
            match old.remove(&item.id) {
                Some(previous) if previous.input_digest == item.input_digest => {
                    record.kept += 1;
                    self.items.push(previous);
                }
                Some(previous) => {
                    if previous.status == ItemStatus::Completed {
                        record.invalidated += 1;
                    } else {
                        record.kept += 1;
                    }
                    self.items.push(WorkItem {
                        attempts: previous.attempts,
                        ..item
                    });
                }
                None => {
                    record.added += 1;
                    self.items.push(item);
                }
            }
        }
        record.removed = old.len() as u64;
        self.next = 0;
        self.source_digest = source_digest;
        record
    }
}

/// SHA-256 of a value's canonical JSON (object keys are sorted).
fn digest_of(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

/// The text an item is named by: a string or a number.
fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Freezes `collection` into items.
pub(crate) fn freeze(
    collection: &Value,
    id_field: Option<&str>,
    max_items: u64,
) -> Result<Vec<WorkItem>, (&'static str, String)> {
    let Value::Array(elements) = collection else {
        return Err((
            "iterate_source_not_array",
            "the collection a for_each reads is not an array".to_string(),
        ));
    };
    if elements.len() as u64 > max_items {
        return Err((
            "iterate_too_many_items",
            format!(
                "the collection has {} items, more than max_items ({max_items})",
                elements.len()
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut items = Vec::with_capacity(elements.len());
    for (index, element) in elements.iter().enumerate() {
        let named = match id_field {
            Some(field) => element.get(field).and_then(id_text),
            None => id_text(element),
        };
        let Some(id) = named else {
            return Err((
                "iterate_missing_id",
                format!(
                    "item {index} has no usable id ({})",
                    id_field.map_or_else(
                        || "items must be strings or numbers".to_string(),
                        |f| format!("field `{f}` must be a non-empty string or a number")
                    )
                ),
            ));
        };
        if !seen.insert(id.clone()) {
            return Err((
                "iterate_duplicate_id",
                format!("item {index} repeats the id `{id}`"),
            ));
        }
        items.push(WorkItem {
            id,
            value: element.clone(),
            input_digest: digest_of(element),
            status: ItemStatus::Pending,
            attempts: 0,
            verified_under: None,
            covered_digest: None,
            failure: None,
        });
    }
    Ok(items)
}

/// Why the loop is digesting files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestPurpose {
    /// The item whose body just ended is being recorded.
    Complete,
    /// The completed items are being checked against what they recorded.
    Revalidate,
}

/// A digest call in flight, kept in the loop's state so that it can be asked
/// again after an interruption and shown to whoever must approve it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DigestOp {
    /// Why the digests are wanted.
    pub purpose: DigestPurpose,
    /// The items asked about, by position.
    pub items: Vec<usize>,
    /// The tool's arguments.
    pub args: Value,
}
