// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent follow a
// plan inside the conversation a person works in, for its clients. If your
// team needs expertise in agent session architecture then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The seam between a harness run and the conversation it was started in
//! (SL-SPEC-014 SCX-7): the **turn executor** of a `conversation` step.
//!
//! The run's own kernel session has no thread of the conversation and no
//! agent that carries its history. The host that owns the conversation does:
//! it gives the loop's prompt to its own session, waits for the end of the
//! turn, and says what the model did in it. The harness machine never learns
//! more than [`TurnEnd`] says.

use async_trait::async_trait;
use sven_vocab::loop_calls::TurnEnd;
use sven_vocab::TurnRequest;

/// Takes the turns of a harness run's `conversation` steps.
#[async_trait]
pub trait ConversationTurns: Send + Sync {
    /// Gives the prompt `request` carries to the conversation's agent, waits
    /// for the turn to end and says how it ended. `request.schema`, when it
    /// names one, constrains the turn's answer (the verdict and fill turns).
    ///
    /// # Errors
    ///
    /// Why the turn could not be taken or failed outside the step: the run
    /// rests Blocked with it (BLK-1).
    async fn take_turn(&self, request: &TurnRequest) -> Result<TurnEnd, String>;
}

/// Who is waiting for the conversation: the person's messages, which go before
/// the loop's next prompt (STR-2).
///
/// A surface that takes a person's message holds a [`Self::waits`] guard from
/// the moment the message is queued until its answer has ended; the loop's
/// turn executor calls [`Self::until_quiet`] before it gives the agent a
/// prompt.
#[derive(Debug, Default)]
pub struct PersonFirst {
    waiting: std::sync::atomic::AtomicUsize,
    wrote: std::sync::atomic::AtomicBool,
    quiet: tokio::sync::Notify,
}

/// A message of the person waits (or is being answered) while this lives.
pub struct PersonWaits<'a>(&'a PersonFirst);

impl PersonFirst {
    /// A person's message is queued for the conversation.
    pub fn waits(&self) -> PersonWaits<'_> {
        self.waiting
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.wrote.store(true, std::sync::atomic::Ordering::SeqCst);
        PersonWaits(self)
    }

    /// Returns once no person's message waits (the rule of
    /// [`sven_vocab::loop_calls::prompt_is_due`]).
    pub async fn until_quiet(&self) {
        loop {
            let quiet = self.quiet.notified();
            tokio::pin!(quiet);
            quiet.as_mut().enable();
            let waits = self.waiting.load(std::sync::atomic::Ordering::SeqCst) > 0;
            if sven_vocab::loop_calls::prompt_is_due(waits) {
                return;
            }
            quiet.await;
        }
    }

    /// Whether the person wrote since the last time this was asked; asking
    /// forgets it (STR-3).
    pub fn take_wrote(&self) -> bool {
        self.wrote.swap(false, std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for PersonWaits<'_> {
    fn drop(&mut self) {
        if self
            .0
            .waiting
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst)
            == 1
        {
            self.0.quiet.notify_waiters();
        }
    }
}
