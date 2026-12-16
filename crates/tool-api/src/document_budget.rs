// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for running many agent sessions on
// one machine within the limits its operator sets for its clients. If your
// team needs expertise in multi-agent capacity control then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The document processing budget of one host, across all its sessions: the
//! limit a server sets for a `sven rc` host (`set_limits`, `documents_max`
//! and `document_memory_mb`), enforced here.
//!
//! Every `document_convert` call takes a place before it reads the document
//! and holds it until the conversion ends. With no budget (the default, and
//! what an older server leaves) a place is given at once. With one, a
//! conversion that finds every place taken is refused at once, saying so
//! ([`DOCUMENT_BUDGET_REFUSED`]): a conversion can run for hours, so waiting
//! for one would hold the agent's turn for as long. `0` refuses every
//! conversion. Lowering the budget stops no running conversion.
//!
//! The memory of a document worker is the smaller of the host's own limit
//! and the server's: the server only ever lowers it, and a worker keeps the
//! limit it started with.

use std::sync::{Arc, Mutex, PoisonError};

pub use sven_vocab::DOCUMENT_BUDGET_REFUSED;

/// The host's document processing budget.
#[derive(Debug, Default)]
pub struct DocumentBudget {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// `None`: as many conversions as are asked for.
    documents_max: Option<u32>,
    /// `None`: the host's own worker limit.
    worker_memory_mb: Option<u64>,
    active: u32,
}

/// A running conversion's place, given back when dropped.
#[derive(Debug)]
pub struct DocumentPlace {
    budget: Arc<DocumentBudget>,
}

impl Drop for DocumentPlace {
    fn drop(&mut self) {
        self.budget.lock().active -= 1;
    }
}

impl DocumentBudget {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the budget the server sent: `None` for no limit on either.
    pub fn set(&self, documents_max: Option<u32>, worker_memory_mb: Option<u64>) {
        let mut state = self.lock();
        state.documents_max = documents_max;
        state.worker_memory_mb = worker_memory_mb;
    }

    /// The most conversions at once, if the server set it.
    #[must_use]
    pub fn documents_max(&self) -> Option<u32> {
        self.lock().documents_max
    }

    /// The memory of one worker the server set, in MiB, if it did.
    #[must_use]
    pub fn worker_memory_mb(&self) -> Option<u64> {
        self.lock().worker_memory_mb
    }

    /// Conversions running now.
    #[must_use]
    pub fn active(&self) -> u32 {
        self.lock().active
    }

    /// The memory a worker started now may use: `own` (the host's limit),
    /// lowered to the server's when that is smaller, never raised.
    #[must_use]
    pub fn worker_memory_within(&self, own_mb: u64) -> u64 {
        self.worker_memory_mb()
            .map_or(own_mb, |server| server.min(own_mb))
    }

    /// A place for one more conversion, or the refusal the agent reads,
    /// which starts with [`DOCUMENT_BUDGET_REFUSED`].
    ///
    /// # Errors
    ///
    /// Every place the budget allows is taken (none at 0).
    pub fn begin(self: &Arc<Self>) -> Result<DocumentPlace, String> {
        let mut state = self.lock();
        if let Some(max) = state.documents_max {
            if state.active >= max {
                let why = if max == 0 {
                    "the server allows no document conversions on this computer at the moment"
                        .to_string()
                } else {
                    format!(
                        "the server allows {max} document conversion(s) at once on this \
                         computer and that many are running"
                    )
                };
                return Err(format!(
                    "{DOCUMENT_BUDGET_REFUSED}{why}. Nothing was read. Try again when one has \
                     finished, or tell the user the document could not be converted now."
                ));
            }
        }
        state.active += 1;
        Ok(DocumentPlace {
            budget: Arc::clone(self),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_budget_every_conversion_starts_and_workers_keep_the_hosts_limit() {
        let budget = Arc::new(DocumentBudget::default());
        let held: Vec<DocumentPlace> = (0..5).map(|_| budget.begin().unwrap()).collect();
        assert_eq!(budget.active(), 5);
        assert_eq!(budget.worker_memory_within(1024), 1024);
        drop(held);
        assert_eq!(budget.active(), 0);
    }

    #[test]
    fn past_the_budget_a_conversion_is_refused_and_a_finished_one_frees_its_place() {
        let budget = Arc::new(DocumentBudget::default());
        budget.set(Some(2), Some(512));
        let first = budget.begin().unwrap();
        let _second = budget.begin().unwrap();
        let refused = budget.begin().unwrap_err();
        assert!(refused.starts_with(DOCUMENT_BUDGET_REFUSED), "{refused}");
        assert!(refused.contains("2 document conversion(s)"), "{refused}");
        drop(first);
        let _third = budget.begin().unwrap();
        // Lowering the budget stops nothing that runs; new ones wait for it.
        budget.set(Some(1), Some(512));
        assert_eq!(budget.active(), 2);
        assert!(budget.begin().is_err());
        // Lifted: as before.
        budget.set(None, None);
        assert!(budget.begin().is_ok());
    }

    #[test]
    fn zero_refuses_every_conversion() {
        let budget = Arc::new(DocumentBudget::default());
        budget.set(Some(0), None);
        let refused = budget.begin().unwrap_err();
        assert!(refused.starts_with(DOCUMENT_BUDGET_REFUSED));
        assert!(refused.contains("no document conversions"), "{refused}");
        assert_eq!(budget.active(), 0);
    }

    #[test]
    fn the_server_only_ever_lowers_a_workers_memory() {
        let budget = DocumentBudget::default();
        budget.set(None, Some(512));
        assert_eq!(budget.worker_memory_within(1024), 512);
        budget.set(None, Some(4096));
        assert_eq!(budget.worker_memory_within(1024), 1024);
    }
}
