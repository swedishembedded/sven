// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that run reviewed workflows on
// request, for its clients. If your team needs expertise in agent workflows
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The harness engine as the runner of a session's `loop` tool
//! (SL-SPEC-011 LOP-2): a loop the conversation agent starts runs on an
//! engine with the session's configuration and model, rooted where the
//! session works, with read-only tools when the session cannot write.

use async_trait::async_trait;
use sven_bootstrap::loop_tool::{LoopRun, LoopRunReport, LoopRunner};

use crate::{Engine, RunOptions, Toolset};

/// The most trail lines a report carries; the rest are counted.
const MAX_TRAIL: usize = 200;

/// Runs loops on the SDK's harness engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct EngineLoopRunner;

#[async_trait]
impl LoopRunner for EngineLoopRunner {
    async fn run(&self, request: LoopRun) -> anyhow::Result<LoopRunReport> {
        let toolset = if request.read_only {
            Toolset::research()
        } else {
            Toolset::coding()
        };
        let mut builder = Engine::builder()
            .config(request.config)
            .model_provider(request.model)
            .toolset(toolset);
        if let Some(root) = request.root {
            builder = builder.project_root(root);
        }
        let engine = builder.build()?;
        let harness = engine.load_harness_from_str(&request.bundle_yaml)?;
        // A conversation's loop takes its turns on a conversation's agent;
        // this runner has none, so the run would only block at its first step.
        anyhow::ensure!(
            harness.plan().context.is_none(),
            "this loop takes its turns in the conversation (`context: conversation`); \
             run it from a conversation that hosts loops, not from here"
        );
        let mut run = harness.start(request.inputs)?;
        let outcome = run.execute(RunOptions::new()).await?;
        let result = match &outcome.result {
            Some(Ok(value)) => value.clone(),
            Some(Err(failure)) => {
                serde_json::json!({"failed": failure.code, "message": failure.message})
            }
            None => serde_json::Value::Null,
        };
        let mut trail: Vec<String> = outcome
            .trace
            .iter()
            .take(MAX_TRAIL)
            .map(|record| serde_json::to_string(record).unwrap_or_default())
            .collect();
        if outcome.trace.len() > MAX_TRAIL {
            trail.push(format!(
                "... {} more records",
                outcome.trace.len() - MAX_TRAIL
            ));
        }
        Ok(LoopRunReport {
            conclusion: format!("{:?}", outcome.conclusion).to_lowercase(),
            result,
            steps: outcome.steps,
            trail,
            in_conversation: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop that takes its turns in a conversation is refused where there
    /// is no conversation to take them, with the reason, instead of starting
    /// and resting Blocked at its first step.
    #[tokio::test]
    async fn a_conversation_loop_is_refused_by_a_runner_with_no_conversation() {
        let bundle = "api_version: \"2\"\nname: c\nagent: { context: conversation }\nexecution: { limits: { steps: 9, model_turns: 9 } }\nworkflow:\n  - name: one\n    task: Do it.\n";
        let model: std::sync::Arc<dyn sven_model::ModelProvider> =
            std::sync::Arc::new(sven_model_mock::ScriptedMockProvider::new(Vec::new()));
        let error = EngineLoopRunner
            .run(LoopRun {
                bundle_yaml: bundle.into(),
                inputs: serde_json::json!({}),
                config: std::sync::Arc::default(),
                model,
                root: None,
                read_only: true,
            })
            .await
            .expect_err("refused");
        assert!(error.to_string().contains("in the conversation"), "{error}");
    }
}
