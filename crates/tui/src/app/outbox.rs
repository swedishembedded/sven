// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that never wait on a
// slow agent or editor, for its clients. If your team needs expertise in
// responsive terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Messages that leave the drawing task for another task (SL-SPEC-012 RSP-2,
//! RSP-3, RSP-9): a handler never waits for room in a channel. It hands the
//! message to [`Outbox::send`], which sends it at once when the channel has
//! room and otherwise keeps it, in order, until the run loop sees room
//! ([`Outbox::ready`]) and flushes it. What is kept is bounded by what the
//! handlers produce between two turns of the loop; nothing is dropped
//! unless the receiver is gone.

use std::collections::VecDeque;

use tokio::sync::mpsc::{self, error::TrySendError};

/// The receiver of an [`Outbox`] is gone: nobody will act on the message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Closed;

/// Messages to the tasks that carry out the terminal's effects, each with
/// the channel it goes to, sent in the order given.
pub(crate) struct Outbox<T> {
    waiting: VecDeque<(mpsc::Sender<T>, T)>,
}

impl<T> Default for Outbox<T> {
    fn default() -> Self {
        Self {
            waiting: VecDeque::new(),
        }
    }
}

impl<T> Outbox<T> {
    /// Sends `item` to `tx` without waiting: now when the channel has room
    /// and nothing is waiting before it, otherwise after what waits. `Err`
    /// when the receiver is gone.
    pub(crate) fn send(&mut self, tx: &mpsc::Sender<T>, item: T) -> Result<(), Closed> {
        self.flush();
        if !self.waiting.is_empty() {
            if tx.is_closed() {
                return Err(Closed);
            }
            self.waiting.push_back((tx.clone(), item));
            return Ok(());
        }
        match tx.try_send(item) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(item)) => {
                self.waiting.push_back((tx.clone(), item));
                Ok(())
            }
            Err(TrySendError::Closed(_)) => Err(Closed),
        }
    }

    /// [`Self::send`] for a message that makes the waiting ones that
    /// `superseded(waiting, item)` names useless: they are dropped, so what
    /// waits stays bounded when the receiver is slow (RSP-9).
    pub(crate) fn send_replacing(
        &mut self,
        tx: &mpsc::Sender<T>,
        item: T,
        superseded: impl Fn(&T, &T) -> bool,
    ) -> Result<(), Closed> {
        self.flush();
        self.waiting
            .retain(|(_, waiting)| !superseded(waiting, &item));
        self.send(tx, item)
    }

    /// Sends what waits, in order, as far as the channel has room. A message
    /// whose receiver is gone is dropped: nobody will act on it.
    pub(crate) fn flush(&mut self) {
        while let Some((tx, item)) = self.waiting.pop_front() {
            match tx.try_send(item) {
                Ok(()) | Err(TrySendError::Closed(_)) => {}
                Err(TrySendError::Full(item)) => {
                    self.waiting.push_front((tx, item));
                    break;
                }
            }
        }
    }

    /// What waits for room.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// A future for the run loop's `select!` that is ready when the channel
    /// of the oldest message that waits has room (or is closed); never
    /// ready when nothing waits. It owns what it needs, so it does not
    /// borrow the application.
    pub(crate) fn ready(&self) -> impl std::future::Future<Output = ()> + Send + 'static
    where
        T: Send + 'static,
    {
        let tx = self.waiting.front().map(|(tx, _)| tx.clone());
        async move {
            match tx {
                Some(tx) => {
                    let _ = tx.reserve().await;
                }
                None => std::future::pending().await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RSP-2, RSP-9: a full channel does not make a send wait; what could
    /// not be sent keeps its order and goes out when there is room.
    #[test]
    fn a_full_channel_keeps_the_messages_in_order() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut outbox = Outbox::default();
        for n in 1..=3 {
            assert_eq!(outbox.send(&tx, n), Ok(()));
        }
        assert_eq!(outbox.waiting(), 2);
        assert_eq!(rx.try_recv(), Ok(1));
        outbox.flush();
        assert_eq!(rx.try_recv(), Ok(2));
        assert_eq!(outbox.send(&tx, 4), Ok(()), "behind what waits");
        assert_eq!(rx.try_recv(), Ok(3), "send flushed first");
        outbox.flush();
        assert_eq!(rx.try_recv(), Ok(4));
        assert_eq!(outbox.waiting(), 0);
    }

    /// What a newer message makes useless is not kept while it waits.
    #[test]
    fn a_waiting_message_is_replaced_by_the_newer_of_its_kind() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut outbox = Outbox::default();
        outbox.send(&tx, 10).unwrap();
        for n in [21, 31, 22, 32] {
            outbox
                .send_replacing(&tx, n, |old, new| old / 10 == new / 10)
                .unwrap();
        }
        assert_eq!(outbox.waiting(), 2, "one of each kind waits");
        assert_eq!(rx.try_recv(), Ok(10));
        outbox.flush();
        assert_eq!(rx.try_recv(), Ok(22));
        outbox.flush();
        assert_eq!(rx.try_recv(), Ok(32));
    }

    /// A message to a receiver that is gone is an error.
    #[test]
    fn a_closed_receiver_is_reported() {
        let (tx, rx) = mpsc::channel(1);
        let mut outbox = Outbox::default();
        drop(rx);
        assert_eq!(outbox.send(&tx, 1), Err(Closed));
    }

    /// The run loop is woken when room appears, and only when something waits.
    #[tokio::test]
    async fn ready_resolves_when_room_appears_for_what_waits() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut outbox = Outbox::default();
        outbox.send(&tx, 1).unwrap();
        outbox.send(&tx, 2).unwrap();
        let ready = outbox.ready();
        assert_eq!(rx.recv().await, Some(1));
        ready.await;
        outbox.flush();
        assert_eq!(rx.recv().await, Some(2));
    }
}
