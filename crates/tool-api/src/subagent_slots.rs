// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for running many agent sessions on
// one machine within the limits its operator sets for its clients. If your
// team needs expertise in multi-agent capacity control then you can procure
// our services by sending an email to info@swedishembedded.com.
//! How many sub-agents run at once on one host, across all its sessions:
//! the limit a server sets for a `sven rc` host (`set_limits`,
//! `subagents_max`), enforced here.
//!
//! Every session's `task` tool takes a slot before its sub-agent starts and
//! holds it until the sub-agent ends. With no limit (the default, and what
//! an older server leaves) a slot is given at once. With a limit, a
//! delegation that finds every slot taken waits in line, first come first
//! served across the host's sessions, and starts when one is freed or the
//! limit rises; it never fails for waiting. A limit of 0 refuses every
//! delegation, the waiting ones included, saying so. Lowering the limit
//! stops no running sub-agent: new ones wait until fewer run than it allows.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;

/// What a delegation is told when the server allows no sub-agents.
pub const NO_SUBAGENTS_ALLOWED: &str =
    "the server allows no sub-agents on this computer at the moment; do the work yourself";

/// The host's sub-agent slots.
#[derive(Debug, Default)]
pub struct SubagentSlots {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Debug, Default)]
struct State {
    /// `None`: as many as are asked for.
    limit: Option<u32>,
    active: u32,
    /// Tickets of the delegations waiting, in the order they asked.
    line: VecDeque<u64>,
    next_ticket: u64,
}

/// A running sub-agent's slot, given back when dropped.
#[derive(Debug)]
pub struct SubagentSlot {
    slots: Arc<SubagentSlots>,
    /// It waited for the limit before starting.
    pub waited: bool,
}

impl Drop for SubagentSlot {
    fn drop(&mut self) {
        self.slots.lock().active -= 1;
        self.slots.changed.notify_waiters();
    }
}

/// Takes a waiting delegation out of the line when it stops waiting (its
/// call was cancelled), so the line never holds one nobody waits for.
struct InLine<'a> {
    slots: &'a SubagentSlots,
    ticket: u64,
    waiting: bool,
}

impl Drop for InLine<'_> {
    fn drop(&mut self) {
        if self.waiting {
            self.slots.lock().line.retain(|t| *t != self.ticket);
            self.slots.changed.notify_waiters();
        }
    }
}

impl SubagentSlots {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the limit: `None` for none. Delegations waiting start at once as
    /// far as it allows; at 0 they are refused.
    pub fn set_limit(&self, limit: Option<u32>) {
        self.lock().limit = limit;
        self.changed.notify_waiters();
    }

    #[must_use]
    pub fn limit(&self) -> Option<u32> {
        self.lock().limit
    }

    /// Sub-agents running now.
    #[must_use]
    pub fn active(&self) -> u32 {
        self.lock().active
    }

    /// Delegations waiting for a slot now.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.lock().line.len()
    }

    /// A slot for one more sub-agent: at once when the limit allows and
    /// nobody waits before it, else once it does. `Err` when the limit is 0.
    pub async fn acquire(self: &Arc<Self>) -> Result<SubagentSlot, String> {
        let ticket = {
            let mut state = self.lock();
            state.next_ticket += 1;
            let ticket = state.next_ticket;
            state.line.push_back(ticket);
            ticket
        };
        let mut in_line = InLine {
            slots: self,
            ticket,
            waiting: true,
        };
        let mut waited = false;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.lock();
                if state.limit == Some(0) {
                    state.line.retain(|t| *t != ticket);
                    in_line.waiting = false;
                    return Err(NO_SUBAGENTS_ALLOWED.to_string());
                }
                let first = state.line.front() == Some(&ticket);
                if first && state.limit.is_none_or(|limit| state.active < limit) {
                    state.line.pop_front();
                    state.active += 1;
                    in_line.waiting = false;
                    drop(state);
                    // The next in line may fit too.
                    self.changed.notify_waiters();
                    return Ok(SubagentSlot {
                        slots: Arc::clone(self),
                        waited,
                    });
                }
            }
            waited = true;
            changed.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    /// Polls `future` once: whether it is ready now.
    fn poll<F: Future>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    fn ready<T>(poll: Poll<Result<T, String>>) -> T {
        match poll {
            Poll::Ready(Ok(slot)) => slot,
            Poll::Ready(Err(e)) => panic!("refused: {e}"),
            Poll::Pending => panic!("still waiting"),
        }
    }

    #[test]
    fn without_a_limit_every_delegation_starts_at_once() {
        let slots = Arc::new(SubagentSlots::default());
        let held: Vec<SubagentSlot> = (0..5)
            .map(|_| ready(poll(&mut Box::pin(slots.acquire()))))
            .collect();
        assert_eq!(slots.active(), 5);
        assert!(held.iter().all(|s| !s.waited));
        drop(held);
        assert_eq!(slots.active(), 0);
    }

    #[test]
    fn past_the_limit_delegations_wait_in_line_and_start_in_order() {
        let slots = Arc::new(SubagentSlots::default());
        slots.set_limit(Some(2));
        let first = ready(poll(&mut Box::pin(slots.acquire())));
        let second = ready(poll(&mut Box::pin(slots.acquire())));
        let mut third = Box::pin(slots.acquire());
        let mut fourth = Box::pin(slots.acquire());
        assert!(poll(&mut third).is_pending());
        assert!(poll(&mut fourth).is_pending());
        assert_eq!((slots.active(), slots.waiting()), (2, 2));

        drop(first);
        // The fourth asked later: it never overtakes the third.
        assert!(poll(&mut fourth).is_pending());
        let third = ready(poll(&mut third));
        assert!(third.waited);
        assert!(poll(&mut fourth).is_pending());

        // A raised limit lets the line start.
        slots.set_limit(Some(3));
        let fourth = ready(poll(&mut fourth));
        assert_eq!((slots.active(), slots.waiting()), (3, 0));
        drop((second, third, fourth));
        assert_eq!(slots.active(), 0);
    }

    #[test]
    fn a_cancelled_wait_leaves_the_line_and_none_is_refused_for_waiting() {
        let slots = Arc::new(SubagentSlots::default());
        slots.set_limit(Some(1));
        let running = ready(poll(&mut Box::pin(slots.acquire())));
        let mut cancelled = Box::pin(slots.acquire());
        assert!(poll(&mut cancelled).is_pending());
        let mut later = Box::pin(slots.acquire());
        assert!(poll(&mut later).is_pending());
        drop(cancelled);
        assert_eq!(slots.waiting(), 1);
        drop(running);
        let _later = ready(poll(&mut later));
    }

    #[test]
    fn a_limit_of_zero_refuses_with_a_reason_and_lowering_stops_nothing() {
        let slots = Arc::new(SubagentSlots::default());
        let running = ready(poll(&mut Box::pin(slots.acquire())));
        slots.set_limit(Some(1));
        let mut waiting = Box::pin(slots.acquire());
        assert!(poll(&mut waiting).is_pending());
        slots.set_limit(Some(0));
        assert_eq!(slots.active(), 1, "a running sub-agent goes on");
        match poll(&mut waiting) {
            Poll::Ready(Err(reason)) => assert_eq!(reason, NO_SUBAGENTS_ALLOWED),
            other => panic!("not refused: {:?}", other.map(|r| r.map(|s| s.waited))),
        }
        assert_eq!(slots.waiting(), 0);
        drop(running);
        slots.set_limit(None);
        let _again = ready(poll(&mut Box::pin(slots.acquire())));
    }
}
