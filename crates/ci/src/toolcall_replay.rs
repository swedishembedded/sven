// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

//! Tool-call replay: re-execute recorded tool calls with fresh results.
//!
//! This is used by `--rerun-toolcalls` to replay all tool calls recorded in
//! a loaded ATIF trajectory (`--load-trace`/`--trace`), updating each
//! matching observation result in-place before seeding the agent. The
//! model's text and reasoning content are preserved so the re-run reflects
//! the original reasoning with updated tool outputs.
//!
//! A call can be pinned (`--pinned-results`): it is not run, and the result
//! supplied for it takes the place of its recorded one, rendered as an
//! executed result is and marked `extra.sven.pinned` in the trajectory.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use atif::{MessageBody, TraceStep};
use serde::Deserialize;
use sven_tool_registry::{ToolCall, ToolRegistry};

use crate::output::write_progress;

/// The largest `--pinned-results` file accepted, in bytes.
pub const MAX_PINNED_RESULTS_BYTES: u64 = 1024 * 1024;

/// One supplied result: what the model reads as the result of `call_id`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedResult {
    /// The `tool_call_id` of a call the loaded history made.
    pub call_id: String,
    /// The tool's output text.
    pub content: String,
    /// Whether the call failed; a failure reaches the model as an executed
    /// failure does.
    #[serde(default)]
    pub is_error: bool,
}

/// The supplied results of a continuation, by call id.
#[derive(Debug, Default)]
pub struct PinnedResults(HashMap<String, PinnedResult>);

impl PinnedResults {
    /// Parses a `--pinned-results` document (a JSON array of
    /// [`PinnedResult`]) and checks it against the loaded history: every pin
    /// names a call one of `steps` made and holds a recorded result for, and
    /// no call is pinned twice. A document over
    /// [`MAX_PINNED_RESULTS_BYTES`] is refused.
    pub fn parse(document: &[u8], steps: &[TraceStep]) -> Result<Self, String> {
        if document.len() as u64 > MAX_PINNED_RESULTS_BYTES {
            return Err(format!("is larger than {MAX_PINNED_RESULTS_BYTES} bytes"));
        }
        let pins: Vec<PinnedResult> =
            serde_json::from_slice(document).map_err(|e| format!("is malformed: {e}"))?;
        let mut by_call = HashMap::with_capacity(pins.len());
        for pin in pins {
            if !has_recorded_result(steps, &pin.call_id) {
                return Err(format!(
                    "pins call `{}`, which the loaded history did not make or holds no result for",
                    pin.call_id
                ));
            }
            if by_call.contains_key(&pin.call_id) {
                return Err(format!("pins call `{}` twice", pin.call_id));
            }
            by_call.insert(pin.call_id.clone(), pin);
        }
        Ok(Self(by_call))
    }

    fn get(&self, call_id: &str) -> Option<&PinnedResult> {
        self.0.get(call_id)
    }
}

/// Whether one of `steps` made `call_id` and records a result for it.
fn has_recorded_result(steps: &[TraceStep], call_id: &str) -> bool {
    steps.iter().any(|step| {
        let made = step
            .tool_calls
            .iter()
            .flatten()
            .any(|call| call.tool_call_id == call_id);
        made && step.observation.as_ref().is_some_and(|observation| {
            observation
                .results
                .iter()
                .any(|r| r.source_call_id.as_deref() == Some(call_id))
        })
    })
}

/// `--rerun-toolcalls`: replays the calls of the loaded `steps` through
/// `tools`, except those the `pinned` file supplies a result for, and reports
/// what it did on stderr. The pins are read and checked before any call
/// runs, so a refused pin (the error, a usage error of the run's) leaves
/// nothing half replayed.
pub async fn rerun(
    steps: &mut [TraceStep],
    tools: &Arc<ToolRegistry>,
    pinned: Option<&Path>,
) -> Result<(), String> {
    let pins = match pinned {
        Some(path) => read_pinned_results(path, steps)?,
        None => PinnedResults::default(),
    };
    let summary = replay_tool_calls(steps, tools, &pins).await;
    write_progress(&format!(
        "[sven:info] Replayed {} tool call(s) with fresh results",
        summary.replayed
    ));
    if summary.pinned > 0 {
        write_progress(&format!(
            "[sven:info] Pinned {} tool call(s) to supplied results",
            summary.pinned
        ));
    }
    Ok(())
}

/// Reads at most one byte over the limit, so an oversized file is refused
/// without being read whole.
fn read_pinned_results(path: &Path, steps: &[TraceStep]) -> Result<PinnedResults, String> {
    use std::io::Read;
    let refused = |why: String| format!("--pinned-results {}: {why}", path.display());
    let mut document = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_PINNED_RESULTS_BYTES + 1)
                .read_to_end(&mut document)
        })
        .map_err(|e| refused(format!("cannot be read: {e}")))?;
    PinnedResults::parse(&document, steps).map_err(refused)
}

/// What [`replay_tool_calls`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplaySummary {
    /// Calls run again whose recorded result was replaced by the fresh one.
    pub replayed: usize,
    /// Calls not run whose recorded result was replaced by a pinned one.
    pub pinned: usize,
}

/// Re-execute every tool call recorded across `steps` with fresh results,
/// except the calls `pins` supplies a result for.
///
/// For each `TraceStep` that carries `tool_calls`, runs each invocation
/// through `tools` and replaces the matching `observation.results` entry's
/// `content` (matched by `source_call_id == tool_call_id`) with the fresh
/// output. A tool call with no matching observation entry is still executed
/// (for its side effects) but does not count toward the returned total,
/// since there is nowhere to record its result. A pinned call is not run: its
/// entry takes the pinned result and the `extra.sven.pinned` mark, which an
/// executed entry never keeps.
pub async fn replay_tool_calls(
    steps: &mut [TraceStep],
    tools: &Arc<ToolRegistry>,
    pins: &PinnedResults,
) -> ReplaySummary {
    let mut summary = ReplaySummary::default();

    for step in steps.iter_mut() {
        let Some(tool_calls) = step.tool_calls.clone() else {
            continue;
        };

        for call in &tool_calls {
            let pin = pins.get(&call.tool_call_id);
            let (text, is_error) = match pin {
                Some(pin) => (pin.content.clone(), pin.is_error),
                None => {
                    let output = tools
                        .execute(&ToolCall {
                            id: call.tool_call_id.clone(),
                            name: call.function_name.clone(),
                            args: call.arguments.clone(),
                        })
                        .await;
                    (output.content, output.is_error)
                }
            };

            let Some(observation) = step.observation.as_mut() else {
                continue;
            };
            let Some(entry) = observation
                .results
                .iter_mut()
                .find(|r| r.source_call_id.as_deref() == Some(call.tool_call_id.as_str()))
            else {
                continue;
            };
            let shown = sven_vocab::tool_result_history_text(text.clone(), is_error);
            entry.content = Some(MessageBody::text(shown.clone()));
            entry.apply_call_result(&atif::CallResult {
                call_id: call.tool_call_id.clone(),
                is_error,
                shown: Some(shown),
                raw: Some(text),
            });
            entry.set_pinned(pin.is_some());
            if pin.is_some() {
                summary.pinned += 1;
            } else {
                summary.replayed += 1;
            }
        }
    }

    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use atif::{ObservationEntry, StepObservation, StepOrigin, ToolInvocation};
    use std::sync::Arc;
    use sven_tool_registry::{ApprovalPolicy, Tool, ToolOutput, ToolRegistry};

    struct EchoTool;

    #[async_trait::async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "echoes message"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &ToolCall) -> ToolOutput {
            let msg = call
                .args
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("(none)");
            ToolOutput::ok(&call.id, format!("echo: {msg}"))
        }
    }

    /// Build a single agent step with one tool call and a stale observation
    /// result awaiting replay.
    fn step_with_call(
        id: &str,
        name: &str,
        args: serde_json::Value,
        stale_result: &str,
    ) -> TraceStep {
        let mut step = TraceStep::new(1, StepOrigin::Agent, "");
        step.tool_calls = Some(vec![ToolInvocation::new(id, name).with_arguments(args)]);
        step.observation = Some(StepObservation::single(ObservationEntry::for_call(
            id,
            stale_result,
        )));
        step
    }

    fn observation_text(step: &TraceStep, call_id: &str) -> String {
        step.observation
            .as_ref()
            .expect("observation present")
            .results
            .iter()
            .find(|r| r.source_call_id.as_deref() == Some(call_id))
            .and_then(|r| r.content.as_ref())
            .and_then(|c| c.as_text())
            .unwrap_or("")
            .to_string()
    }

    #[tokio::test]
    async fn replays_tool_calls_and_updates_results() {
        let mut reg = ToolRegistry::new();
        reg.register(EchoTool);
        let reg = Arc::new(reg);

        let mut steps = vec![step_with_call(
            "call-1",
            "echo",
            serde_json::json!({"message":"hello"}),
            "old result",
        )];

        let count = replay_tool_calls(&mut steps, &reg, &PinnedResults::default())
            .await
            .replayed;
        assert_eq!(count, 1);

        let text = observation_text(&steps[0], "call-1");
        assert!(
            text.contains("echo: hello"),
            "Expected fresh result, got: {text}"
        );
    }

    #[tokio::test]
    async fn handles_unknown_tool_gracefully() {
        let reg = Arc::new(ToolRegistry::new()); // empty registry

        let mut steps = vec![step_with_call(
            "call-x",
            "nonexistent",
            serde_json::json!({}),
            "stale",
        )];

        let count = replay_tool_calls(&mut steps, &reg, &PinnedResults::default())
            .await
            .replayed;
        // Tool execution produces an error result; the observation entry is
        // still updated.
        assert_eq!(count, 1);
        let text = observation_text(&steps[0], "call-x");
        assert_ne!(
            text, "stale",
            "stale result should have been replaced by error output"
        );
    }

    #[tokio::test]
    async fn multiple_tool_calls_all_replayed() {
        let mut reg = ToolRegistry::new();
        reg.register(EchoTool);
        let reg = Arc::new(reg);

        let mut step = TraceStep::new(1, StepOrigin::Agent, "");
        step.tool_calls = Some(vec![
            ToolInvocation::new("c1", "echo").with_arguments(serde_json::json!({"message":"one"})),
            ToolInvocation::new("c2", "echo").with_arguments(serde_json::json!({"message":"two"})),
        ]);
        step.observation = Some(StepObservation {
            results: vec![
                ObservationEntry::for_call("c1", "stale-1"),
                ObservationEntry::for_call("c2", "stale-2"),
            ],
        });
        let mut steps = vec![step];

        let count = replay_tool_calls(&mut steps, &reg, &PinnedResults::default())
            .await
            .replayed;
        assert_eq!(count, 2, "both tool calls should be replayed");

        let text1 = observation_text(&steps[0], "c1");
        assert!(
            text1.contains("echo: one"),
            "first result should be refreshed: {text1}"
        );
        let text2 = observation_text(&steps[0], "c2");
        assert!(
            text2.contains("echo: two"),
            "second result should be refreshed: {text2}"
        );
    }

    #[tokio::test]
    async fn non_tool_steps_preserved_unchanged() {
        let reg = Arc::new(ToolRegistry::new());
        let user_text = "please do something";
        let assistant_text = "I will use echo";

        let mut steps = vec![
            TraceStep::new(1, StepOrigin::User, user_text),
            TraceStep::new(2, StepOrigin::Agent, assistant_text),
        ];

        let count = replay_tool_calls(&mut steps, &reg, &PinnedResults::default())
            .await
            .replayed;
        assert_eq!(count, 0);
        // Steps should be completely unchanged.
        assert_eq!(steps[0].message.as_text(), Some(user_text));
        assert_eq!(steps[1].message.as_text(), Some(assistant_text));
    }

    #[tokio::test]
    async fn tool_call_without_matching_observation_does_not_count() {
        let mut reg = ToolRegistry::new();
        reg.register(EchoTool);
        let reg = Arc::new(reg);

        // Tool call with no observation recorded at all.
        let mut step = TraceStep::new(1, StepOrigin::Agent, "");
        step.tool_calls = Some(vec![ToolInvocation::new("c-orphan", "echo")
            .with_arguments(serde_json::json!({"message":"hi"}))]);
        let mut steps = vec![step];

        let count = replay_tool_calls(&mut steps, &reg, &PinnedResults::default())
            .await
            .replayed;
        // No observation entry to update → not counted.
        assert_eq!(count, 0);
    }
}
