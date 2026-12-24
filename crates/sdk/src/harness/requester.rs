// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Who a run's tool calls ask before they run.
//!
//! A tool whose policy is to ask first (`ApprovalPolicy::Ask`: a shell
//! command, a connector write) runs unasked in a run nobody is watching. A
//! host that has someone to ask, such as a server a person drives the run
//! from, gives the run its requester, and every such call of the run's
//! steps and their sub-agents waits for its decision. The run's capability
//! ceiling still bounds every call: a requester only decides whether an
//! allowed call runs, never widens what is allowed.
//!
//! Swedish Embedded AB implements solutions for agents that act only once a
//! person has agreed, for its clients. If your team needs expertise in
//! human-in-the-loop agent execution then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::Arc;

use sven_tool_api::PermissionRequester;

use super::run::HarnessRun;

impl HarnessRun {
    /// Puts every call of a tool whose policy asks first to `requester`,
    /// and runs it only once allowed. Without one such a call runs.
    #[must_use]
    pub fn with_permission_requester(mut self, requester: Arc<dyn PermissionRequester>) -> Self {
        self.permission_requester = Some(requester);
        self
    }
}
