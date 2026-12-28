// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that start reviewed workflows a
// person can watch and steer, for its clients. If your team needs expertise
// in agent workflows then you can procure our services by sending an email
// to info@swedishembedded.com.

//! The `loop` tool's runner on a connected host (SL-SPEC-011 LOP-2): a loop
//! the conversation agent starts becomes the conversation's loop, started as
//! a `loop.start` command of its own session (`loops.rs`). So it is journaled,
//! the person sees its steps in every client and steers it there, and a
//! restarted host resumes it, as a loop the person started. The tool does
//! not wait: the run's end arrives as the loop's end.

use async_trait::async_trait;
use sven_bootstrap::loop_tool::{LoopRun, LoopRunReport, LoopRunner};
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use tokio::sync::mpsc;
use uuid::Uuid;

/// Hands the session's own loop host the runs its agent starts.
#[derive(Debug, Clone)]
pub(super) struct ConversationLoops {
    pub(super) session_id: Uuid,
    pub(super) starts: mpsc::UnboundedSender<LoopCommand>,
    /// Answers the model's `report` and `fill` calls while a run drives the
    /// conversation.
    pub(super) desk: std::sync::Arc<sven_harness_runtime::LoopDesk>,
}

#[async_trait]
impl LoopRunner for ConversationLoops {
    fn desk(&self) -> Option<std::sync::Arc<sven_harness_runtime::LoopDesk>> {
        Some(std::sync::Arc::clone(&self.desk))
    }

    async fn run(&self, request: LoopRun) -> anyhow::Result<LoopRunReport> {
        // The session's own permissions and confinement govern the run, as
        // any loop of the conversation (LOP-3); `read_only` is its session's.
        let command = LoopCommand {
            session_id: self.session_id,
            request_id: format!("loop-tool-{}", Uuid::new_v4()),
            against: LoopState::default(),
            action: LoopAction::Start {
                revision: request.bundle_yaml,
                digest: None,
                inputs: request.inputs,
                thread: "main".into(),
            },
        };
        self.starts
            .send(command)
            .map_err(|_| anyhow::anyhow!("the conversation has ended"))?;
        Ok(LoopRunReport {
            in_conversation: true,
            ..LoopRunReport::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run the agent starts is a `loop.start` of its own conversation,
    /// with the package and inputs it gave, and the tool does not wait.
    #[tokio::test]
    async fn a_started_loop_becomes_the_conversations_loop() {
        let (starts, mut taken) = mpsc::unbounded_channel();
        let session_id = Uuid::new_v4();
        let runner = ConversationLoops {
            session_id,
            starts,
            desk: std::sync::Arc::default(),
        };
        let report = runner
            .run(LoopRun {
                bundle_yaml: "document: {}".into(),
                inputs: serde_json::json!({"repo": "x"}),
                config: std::sync::Arc::default(),
                model: std::sync::Arc::from(
                    sven_model_drivers::from_config(&sven_model_drivers::ModelConfig {
                        provider: "mock".into(),
                        name: "mock-model".into(),
                        ..sven_model_drivers::ModelConfig::default()
                    })
                    .unwrap(),
                ),
                root: None,
                read_only: true,
            })
            .await
            .unwrap();
        assert!(report.in_conversation);
        let command = taken.try_recv().expect("a loop command was handed over");
        assert_eq!(command.session_id, session_id);
        let LoopAction::Start {
            revision, inputs, ..
        } = command.action
        else {
            panic!("a start");
        };
        assert_eq!(
            (revision.as_str(), inputs),
            ("document: {}", serde_json::json!({"repo": "x"}))
        );
    }
}
