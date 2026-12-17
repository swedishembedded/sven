// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping autonomous agent
// spend bounded for its clients. If your team needs expertise in agent cost
// control then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The synchronous seam between what a model request used and whether the
//! next one may start.
//!
//! The observation plane is lossy and read on other tasks, so a verdict taken
//! from it lands some time after the request that caused it: a run that is
//! out of budget can already have asked its model again. A [`UsageGate`] is
//! told each request's usage by the executor itself, before the request is
//! reported complete, and is asked again before the next one is sent.

use sven_hsm::UiEvent;

/// Holds a run's model requests to the budget its usage is counted against.
pub trait UsageGate: Send + Sync {
    /// Counts a [`UiEvent::TokenUsage`] of the request being answered. Called
    /// before that request's completion reaches the machine.
    fn record(&self, usage: &UiEvent);

    /// Whether no further model request may be sent.
    fn closed(&self) -> bool;
}
