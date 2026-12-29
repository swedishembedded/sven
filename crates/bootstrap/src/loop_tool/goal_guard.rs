// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that never have two drivers for one
// conversation, for its clients. If your team needs expertise in safe
// agent control loops then you can procure our services by sending an email
// to info@swedishembedded.com.

//! One driver for a thread (SL-SPEC-014 DRV-2): while a loop drives the
//! conversation, the model's own `set_goal` and `update_goal` are refused in
//! the call, as a person's `/goal` is, and say what to do.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_vocab::AgentMode;

use super::ConversationLoop;

/// What the model is told when it sets a goal while a loop drives.
pub const REFUSAL: &str =
    "not applied: a loop drives this conversation, and a thread has one driver; \
the person pauses or closes the loop first, then a goal can be set";

/// What the model is told when it updates a goal while a loop drives.
pub const UPDATE_REFUSAL: &str =
    "not applied: a loop drives this conversation, and a thread has one driver; \
the loop's verdict is the `loop` tool's `report`, and a goal can be updated once the person \
pauses or closes the loop";

/// `inner` with a refusal while the conversation's loop drives.
pub(super) struct GoalGuard {
    pub(super) inner: Arc<dyn Tool>,
    pub(super) port: Arc<dyn ConversationLoop>,
    /// What the refused call is answered with.
    pub(super) refusal: &'static str,
}

#[async_trait]
impl Tool for GoalGuard {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn description(&self) -> &str {
        self.inner.description()
    }
    fn summary(&self) -> &str {
        self.inner.summary()
    }
    fn parameters_schema(&self) -> Value {
        self.inner.parameters_schema()
    }
    fn offers_intent(&self) -> bool {
        self.inner.offers_intent()
    }
    fn default_policy(&self) -> ApprovalPolicy {
        self.inner.default_policy()
    }
    fn modes(&self) -> &[AgentMode] {
        self.inner.modes()
    }
    fn kernel_capability(&self) -> ToolCapability {
        self.inner.kernel_capability()
    }
    fn call_capability(&self, args: &Value) -> ToolCapability {
        self.inner.call_capability(args)
    }
    fn needs_session(&self) -> bool {
        self.inner.needs_session()
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        if self.port.drives() {
            return ToolOutput::err(&call.id, self.refusal);
        }
        self.inner.execute(call).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[derive(Debug, Default)]
    struct Driven(AtomicBool);

    #[async_trait]
    impl ConversationLoop for Driven {
        fn drives(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// Spec DRV-2: the model's `set_goal` is refused while a loop drives and
    /// is the tool's own again once it does not.
    #[tokio::test]
    async fn the_models_set_goal_is_refused_while_a_loop_drives() {
        let port = Arc::new(Driven::default());
        let guard = GoalGuard {
            inner: Arc::new(sven_tools_agent::goal::SetGoalTool),
            port: port.clone(),
            refusal: REFUSAL,
        };
        let call = ToolCall {
            id: "c".into(),
            name: "set_goal".into(),
            args: serde_json::json!({"objective": "ship it"}),
        };
        assert!(!guard.execute(&call).await.is_error, "no loop drives");
        port.0.store(true, Ordering::SeqCst);
        let refused = guard.execute(&call).await;
        assert!(
            refused.is_error && refused.content.contains("one driver"),
            "{}",
            refused.content
        );
    }

    /// Spec DRV-2: the model's `update_goal` is refused while a loop drives
    /// and points at the loop's `report`.
    #[tokio::test]
    async fn the_models_update_goal_is_refused_while_a_loop_drives() {
        let port = Arc::new(Driven::default());
        port.0.store(true, Ordering::SeqCst);
        let guard = GoalGuard {
            inner: Arc::new(sven_tools_agent::goal::UpdateGoalTool),
            port,
            refusal: UPDATE_REFUSAL,
        };
        let refused = guard
            .execute(&ToolCall {
                id: "c".into(),
                name: "update_goal".into(),
                args: serde_json::json!({"status": "complete"}),
            })
            .await;
        assert!(
            refused.is_error && refused.content.contains("report"),
            "{}",
            refused.content
        );
    }
}
