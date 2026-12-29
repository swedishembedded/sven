// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw, however busy the machine is, for its clients. If your team
// needs expertise in event-sourced agent records then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The results a conversation has and its journal does not yet.
//!
//! A tool's result is in the conversation the moment the tool ends. Its
//! journal entry comes later: the event that carries it passes the session's
//! stream, and every append ends in an `fsync`. The model goes on in the
//! meantime, and can ask for the result by its id before it is on disk. A
//! reader that looked only at the file would say that the result was never
//! recorded.
//!
//! So whoever puts a result into the conversation says that it is due
//! ([`DueResults::expect`]) before anyone is told of it, the journal says
//! when it is written, and a reader waits for what was due when it asked.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::watch;

/// The calls whose result is on its way to a journal. Every clone is of the
/// same conversation.
#[derive(Debug, Clone)]
pub struct DueResults(Arc<watch::Sender<HashMap<String, usize>>>);

impl Default for DueResults {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(HashMap::new())))
    }
}

impl DueResults {
    /// The call `call_id` has its result, which the journal is about to be
    /// told of.
    pub fn expect(&self, call_id: &str) {
        self.0
            .send_modify(|due| *due.entry(call_id.to_string()).or_default() += 1);
    }

    /// A result of the call `call_id` is written, or could not be.
    pub(crate) fn settle(&self, call_id: &str) {
        self.0.send_if_modified(|due| {
            let Some(count) = due.get_mut(call_id) else {
                return false;
            };
            *count -= 1;
            if *count == 0 {
                due.remove(call_id);
            }
            true
        });
    }

    /// Waits until every result that is due now is written. It does not end
    /// when one never arrives (an event stream that lagged lost it): bound
    /// it, and [`Self::give_up`] on what did not come.
    pub async fn settled(&self) {
        let mut due = self.0.subscribe();
        let now: Vec<String> = due.borrow_and_update().keys().cloned().collect();
        // The sender is held by `self`: this ends only by the condition.
        let _ = due
            .wait_for(|due| now.iter().all(|call| !due.contains_key(call)))
            .await;
    }

    /// Forgets every result that is due, so that nobody waits for it again,
    /// and answers the calls it was due for.
    pub fn give_up(&self) -> Vec<String> {
        self.0.send_replace(HashMap::new()).into_keys().collect()
    }
}
