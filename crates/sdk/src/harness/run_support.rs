// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a harness run is assembled from, and how it is driven: the tools only
//! the harness's own steps call, the event that answers the operation a
//! suspension interrupted, cancellation, checkpoints, and the trace a run
//! publishes as it goes.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sven_harness_runtime::{harness_event, HarnessRunState, TraceRecord, Waiting};
use sven_hsm::{Context, EffectKind, Event, Snapshot};
use sven_vocab::SessionEvent;
use tokio::sync::broadcast;

use super::run::HarnessFailure;
use super::HarnessCheckpoint;
use crate::RunConclusion;

/// How long a stopped run is given to report what it had before it is
/// left - the same grace a mode session's wind-down gets.
pub(super) const WIND_DOWN: Duration = Duration::from_secs(5);

/// What starts (or continues) the machine. A fresh run is kicked with the
/// child spawner's own kickoff message. A resumed run whose task with an
/// outside effect was interrupted after it acted is told the task is
/// uncertain; otherwise it either continues a parked walk (a message tick)
/// or settles the operation its suspension interrupted (a failed-effect
/// event, which the step's declared retry policy answers).
pub(super) fn kickoff(restored: Option<&HarnessRunState>, uncertain: Option<&str>) -> Event {
    match (restored, uncertain) {
        (Some(_), Some(task)) => Event::Internal(sven_hsm::InternalEvent::Custom {
            name: sven_vocab::UNCERTAIN_SIGNAL.to_string(),
            payload: serde_json::json!({ "task": task }),
        }),
        (Some(state), None) => {
            interrupted_failure(state).unwrap_or_else(|| Event::user_message("start"))
        }
        (None, _) => Event::user_message("start"),
    }
}

/// The event that settles what a suspension interrupted, from what the
/// run was waiting on.
///
/// A resumed run must not re-execute the parked step (the tick rule
/// forbids a second child for the same `delegate`); it must answer the
/// operation that was in flight when the suspension hit, and answer it as
/// a failure, so the step's declared retry policy decides what becomes of
/// it. Which event answers depends on the waiter: the tool arm only
/// accepts the result of the exact call it parked on, so it needs the
/// call id the run recorded; the model, verifier, child and join arms
/// settle on a failed effect.
fn interrupted_failure(state: &HarnessRunState) -> Option<Event> {
    const SUSPENDED: &str = sven_harness_runtime::INTERRUPTED_OPERATION;
    let inflight = state.inflight.as_ref()?;
    match state.awaiting? {
        Waiting::Model => Some(Event::LlmFailed {
            error: SUSPENDED.to_string(),
        }),
        Waiting::Tool => Some(Event::ToolFailed {
            call_id: inflight.call_id?,
            error: SUSPENDED.to_string(),
        }),
        Waiting::Verifier => Some(Event::EffectFailed {
            kind: EffectKind::Verify,
            error: SUSPENDED.to_string(),
        }),
        Waiting::Child => Some(Event::EffectFailed {
            kind: EffectKind::InstantiateSubmachine,
            error: SUSPENDED.to_string(),
        }),
        // Nothing was in flight: the resumed run goes on waiting for the
        // person.
        Waiting::Person => None,
    }
}

/// The run profile a plan's `agent.profile` asks the host for: `compact` is
/// the only one that changes what a session sends.
pub(super) fn declared_profile(
    plan: &sven_harness_spec::HarnessPlan,
) -> sven_bootstrap::RunProfile {
    match plan.profile.as_deref() {
        Some("compact") => sven_bootstrap::RunProfile::Compact,
        _ => sven_bootstrap::RunProfile::Default,
    }
}

/// `config` for a run of `plan`: with the run profile the plan declares, when
/// it declares one that changes what a session sends.
pub(super) fn config_for(
    plan: &sven_harness_spec::HarnessPlan,
    config: Arc<sven_bootstrap::Config>,
) -> Arc<sven_bootstrap::Config> {
    match declared_profile(plan) {
        profile if profile == config.agent.profile || profile.id().is_none() => config,
        profile => {
            let mut declared = (*config).clone();
            declared.agent.profile = profile;
            Arc::new(declared)
        }
    }
}

/// The tools only a harness's own steps call - the gate command runner and
/// the snapshot reader - followed by the host's own tools. They exist for every
/// harness run whatever toolset the engine has, confined to the project root;
/// a host tool of the same name (a test fixture, say) is registered later and
/// so replaces them. Without a project root there is nowhere to run a gate,
/// and a gate then fails closed because the tool is missing; so it does in a
/// session that may run no programs (`programs` false: a hosted
/// conversation, `ToolsConfig::runs_programs`).
pub(super) fn harness_tools(
    (root, programs): (Option<&std::path::Path>, bool),
    path_prefix: &[std::path::PathBuf],
    host: Vec<Arc<dyn sven_tool_api::Tool>>,
    trajectory: sven_tools_exec::TrajectoryHook,
) -> Vec<Arc<dyn sven_tool_api::Tool>> {
    let mut tools: Vec<Arc<dyn sven_tool_api::Tool>> = Vec::new();
    if let Some(root) = root {
        let gate = if programs {
            sven_tools_exec::GateCommandTool::new(root).ok()
        } else {
            None
        };
        if let Some(gate) = gate {
            let gate = gate
                .with_path_prefix(path_prefix.to_vec())
                .with_trajectory_hook(trajectory);
            tools.push(Arc::new(gate));
        }
        if let Ok(snapshot) = sven_tools_fs::ReadJsonSnapshotTool::new(root) {
            tools.push(Arc::new(snapshot));
        }
        if let Ok(digest) = sven_tools_fs::DigestFilesTool::new(root) {
            tools.push(Arc::new(digest));
        }
    }
    // The variable tools are answered by the machine; registering them gives
    // the model their definitions when a step offers them.
    for tool in sven_tools_agent::HarnessVarTool::all() {
        tools.push(Arc::new(tool));
    }
    // So is a task goal's report tool: a step with a goal offers it.
    tools.push(Arc::new(sven_tools_agent::UpdateGoalTool));
    tools.extend(host);
    tools
}

/// Cancels a run: the machine is told the user cancelled, settles into its
/// own terminal cancelled state - propagating the cancellation through the
/// children it started - and reports a cancelled verdict. Nothing is left
/// to resume.
pub(super) async fn settle_cancel(
    handle: &sven_bootstrap::RuntimeHandle,
    abort_slot: &tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    wind_down: std::pin::Pin<&mut tokio::time::Sleep>,
) {
    if let Some(abort) = abort_slot.lock().await.take() {
        let _ = abort.send(());
    }
    let _ = handle.cancel().await;
    wind_down.reset(tokio::time::Instant::now() + WIND_DOWN);
}

/// The checkpoint of a run resting at `snapshot`. The program it ran under
/// is the run state's recorded digest, or `plan_digest` when the run was
/// stopped before its first step recorded one.
pub(super) fn checkpoint_at(
    snapshot: Snapshot,
    plan_digest: &str,
    run_id: &str,
    spent_microusd: u64,
) -> HarnessCheckpoint {
    let state = HarnessRunState::load(&snapshot.context);
    HarnessCheckpoint {
        plan_digest: state.plan_digest.unwrap_or_else(|| plan_digest.to_string()),
        bundle_digest: state.bundle_digest,
        run_id: run_id.to_string(),
        snapshot,
        spent_microusd,
    }
}

/// Publishes the trace records `ctx` gained since the last publish: each
/// as a raw record on the trace stream and as its session event on the
/// event stream, so one run's progress has one form everywhere. `observed`
/// carries when the previous record was seen; a step's duration is the gap
/// between observations - approximately what the step cost, zero when the
/// run is observed in a burst. Says which loops completed an item among
/// the records published.
pub(super) fn publish_trace(
    ctx: &Context,
    emitted: &mut usize,
    trace_tx: &broadcast::Sender<TraceRecord>,
    events: &super::run_journal::RunEvents,
    run_id: &str,
    observed: &mut Option<tokio::time::Instant>,
) -> Vec<String> {
    let state = HarnessRunState::load(ctx);
    let mut completed_loops = Vec::new();
    for record in state.trace.iter().skip(*emitted) {
        if let Some((step, _)) = finished_item(record) {
            completed_loops.push(step.to_string());
        }
        let duration_ms = observed
            .replace(tokio::time::Instant::now())
            .map_or(0, |previous| previous.elapsed().as_millis() as u64);
        let _ = trace_tx.send(record.clone());
        events.send_live(SessionEvent::Harness {
            run_id: run_id.to_string(),
            event: harness_event(record, duration_ms),
        });
    }
    *emitted = state.trace.len();
    completed_loops
}

/// The verdict a finished run reported, read off its terminal state and
/// its outcome fact. `None` when the run has no verdict: a bound stopped
/// it first.
pub(super) fn outcome_of(
    state_label: &str,
    outcome: Option<&Value>,
) -> Option<Result<Value, HarnessFailure>> {
    match state_label {
        "Completed" => Some(Ok(outcome.cloned().unwrap_or(Value::Null))),
        "Failed" => {
            let code = outcome
                .and_then(|o| o.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_string();
            let message = outcome
                .and_then(|o| o.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("the run failed")
                .to_string();
            Some(Err(HarnessFailure { code, message }))
        }
        "Cancelled" => Some(Err(HarnessFailure {
            code: "cancelled".to_string(),
            message: "the user cancelled the run".to_string(),
        })),
        _ => None,
    }
}

/// How a run that no bound stopped ended, from its terminal state: only a
/// completed run is a success.
pub(super) fn conclusion_of(state_label: &str) -> RunConclusion {
    match state_label {
        "Failed" => RunConclusion::AgentError,
        "Cancelled" => RunConclusion::Cancelled,
        "Superseded" => RunConclusion::StoppedWithoutConclusion,
        _ => RunConclusion::Success,
    }
}

/// The loop a record says finished one of its items (completed or failed):
/// the moment a host is handed an item checkpoint.
pub(super) fn finished_item(record: &sven_harness_runtime::TraceRecord) -> Option<(&str, &str)> {
    match record {
        sven_harness_runtime::TraceRecord::ItemCompleted { step, item, .. }
        | sven_harness_runtime::TraceRecord::ItemFailed { step, item, .. } => Some((step, item)),
        _ => None,
    }
}

/// The configured MCP servers a plan's agent steps name tools of
/// (`<server>-<tool>` in a step's `tools`): the run needs them, so its
/// session waits for them and does not start without them.
pub(super) fn named_mcp_servers(
    plan: &sven_harness_spec::HarnessPlan,
    config: &sven_bootstrap::Config,
) -> Vec<String> {
    let named = plan
        .steps
        .values()
        .filter_map(|step| match &step.primitive {
            sven_harness_spec::PlanPrimitive::Agent {
                tools: Some(tools), ..
            } => Some(tools),
            _ => None,
        });
    let tools: Vec<&String> = named.flatten().collect();
    config
        .mcp_servers
        .keys()
        .filter(|server| {
            tools.iter().any(|tool| {
                tool.strip_prefix(server.as_str())
                    .is_some_and(|rest| rest.starts_with('-'))
            })
        })
        .cloned()
        .collect()
}

/// Every tool an agent step of `plan` names is one the session offers
/// (`offered`): a run whose host cannot give it a tool its document names is
/// refused before its first step, naming each, instead of failing a task in
/// the middle. The tools the harness answers itself are always there.
pub(super) fn require_tools(
    plan: &sven_harness_spec::HarnessPlan,
    offered: &[String],
) -> Result<(), crate::CallError> {
    let mut missing: Vec<&str> = plan
        .steps
        .values()
        .filter_map(|step| match &step.primitive {
            sven_harness_spec::PlanPrimitive::Agent {
                tools: Some(tools), ..
            } => Some(tools),
            _ => None,
        })
        .flatten()
        .map(String::as_str)
        .filter(|tool| {
            !offered.iter().any(|o| o == tool)
                && !sven_harness_spec::RESERVED_TOOLS.contains(tool)
                && !sven_harness_spec::vars::VAR_TOOLS.contains(tool)
        })
        .collect();
    missing.sort_unstable();
    missing.dedup();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(crate::CallError::Precondition(format!(
            "the document names tools this host does not offer: {}",
            missing.join(", ")
        )))
    }
}

/// `result` held to the schemas of the plan's declared outputs: a returned
/// output that does not satisfy its schema fails the run with
/// `invalid_output`, so a caller never receives a value of the wrong shape.
pub(super) fn check_outputs(
    plan: &sven_harness_spec::HarnessPlan,
    result: Result<Value, HarnessFailure>,
) -> Result<Value, HarnessFailure> {
    let (Ok(Value::Object(returned)), Some(declared)) = (&result, &plan.outputs) else {
        return result;
    };
    let problems: Vec<String> = declared
        .iter()
        .filter(|(_, output)| output.schema.is_some())
        .filter_map(|(name, output)| {
            let value = returned.get(name)?;
            output
                .check(value)
                .err()
                .map(|why| format!("output `{name}` {why}"))
        })
        .collect();
    if problems.is_empty() {
        result
    } else {
        Err(HarnessFailure {
            code: "invalid_output".into(),
            message: problems.join("; "),
        })
    }
}

/// The text of the project instructions file `file`, empty without one: what
/// `{{ run.project_instructions }}` reads. A symbolic link is refused: the
/// workspace may be written by someone the host does not trust, and the
/// host's own files must not become the agent's instructions.
pub(super) fn project_instructions(
    file: Option<&std::path::Path>,
) -> Result<String, crate::CallError> {
    match file {
        None => Ok(String::new()),
        Some(file) if file.is_symlink() => Err(crate::CallError::Precondition(format!(
            "the project instructions {} are a symbolic link",
            file.display()
        ))),
        Some(file) => std::fs::read_to_string(file).map_err(|e| {
            crate::CallError::Precondition(format!(
                "the project instructions {} cannot be read: {e}",
                file.display()
            ))
        }),
    }
}

/// How many captures may be served with nothing processed in between
/// before a resting run is judged stuck.
const STALLED_CAPTURES: u32 = 128;

/// How a run is resting, between the captures its driver is served.
///
/// A capture is only served when the machine has nothing left to do; many in
/// a row over the very same processed count mean it can no longer make
/// progress - most plausibly it ignored the event that was meant to settle
/// it - and the run reports that rather than re-arming forever. A run that
/// waits for a person rests on purpose: no capture is asked for, and nothing
/// is counted, until something is dispatched to it again.
#[derive(Default)]
pub(super) struct Rest {
    idle_captures: u32,
    last_processed: u64,
    person: bool,
}

impl Rest {
    /// Whether the run waits for a person (no capture is asked for).
    pub(super) fn awaits_person(&self) -> bool {
        self.person
    }

    /// A capture was served at `snapshot` with `processed` events handled;
    /// `latest` is what the tap shows after the newest dispatch: `true` when
    /// the run is stuck.
    ///
    /// The run rests for a person only while the newest dispatch still waits
    /// for one. A capture is served before the driver reads it, so the event
    /// that answers the person (and the rest of the run) can be dispatched in
    /// between, and its tap notice handled first: resting on the capture
    /// alone would ask for no capture again, and the driver would wait for
    /// ever on a run that has ended.
    pub(super) fn stalled(
        &mut self,
        snapshot: &Snapshot,
        latest: Option<&Snapshot>,
        processed: u64,
    ) -> bool {
        let awaits_person =
            |s: &Snapshot| HarnessRunState::load(&s.context).awaiting == Some(Waiting::Person);
        self.person = awaits_person(snapshot) && latest.is_none_or(awaits_person);
        if self.person || processed != self.last_processed {
            self.idle_captures = 0;
        } else {
            self.idle_captures += 1;
        }
        self.last_processed = processed;
        self.idle_captures > STALLED_CAPTURES
    }

    /// The machine handled an event: `true` when a capture must be asked for
    /// again because none is pending while the run waited for a person.
    pub(super) fn dispatched(&mut self) -> bool {
        std::mem::take(&mut self.person)
    }
}

#[cfg(test)]
mod tests {
    use super::{harness_tools, named_mcp_servers, Rest};
    use sven_harness_runtime::{HarnessRunState, Waiting};
    use sven_hsm::{Context, Snapshot};

    fn snapshot(state: &str, awaiting: Option<Waiting>) -> Snapshot {
        let mut context = Context::default();
        HarnessRunState {
            awaiting,
            ..HarnessRunState::default()
        }
        .store(&mut context);
        Snapshot {
            state: state.into(),
            context,
        }
    }

    /// A plan's commands and command checks run through the gate tool; a
    /// session that may run no programs (a hosted conversation) gets none,
    /// so they fail closed.
    #[test]
    fn a_run_that_may_run_no_programs_has_no_gate_runner() {
        let root = tempfile::tempdir().unwrap();
        let names = |programs: bool| {
            harness_tools(
                (Some(root.path()), programs),
                &[],
                Vec::new(),
                std::sync::Arc::new(|_: &std::path::Path| Ok(())),
            )
            .iter()
            .map(|tool| tool.name().to_string())
            .collect::<Vec<_>>()
        };
        assert!(names(true)
            .iter()
            .any(|n| n == sven_harness_spec::GATE_TOOL));
        assert!(!names(false)
            .iter()
            .any(|n| n == sven_harness_spec::GATE_TOOL));
    }

    #[test]
    fn a_run_rests_for_a_person_only_while_its_newest_dispatch_still_waits_for_one() {
        let waiting = snapshot("WaitingForPerson", Some(Waiting::Person));
        let mut rest = Rest::default();
        rest.stalled(&waiting, Some(&waiting), 7);
        assert!(rest.awaits_person());

        // The person's answer was dispatched after the capture was served,
        // and its tap notice was read first: the capture is out of date.
        let answered = snapshot("Done", None);
        let mut rest = Rest::default();
        rest.stalled(&waiting, Some(&answered), 9);
        assert!(
            !rest.awaits_person(),
            "a stale capture must not rest the run"
        );
    }

    #[test]
    fn a_harness_needs_the_servers_whose_tools_its_steps_name_and_no_other() {
        let plan = sven_harness_spec::compile_str(
            r#"
api_version: "2"
name: toolkit
agent:
  profile: coding
  tools: [read_file, rea-open_binary, rea-analyze_function, rea2-x]
execution:
  limits: { model_turns: 4 }
workflow:
  - name: look
    task: "Look."
"#,
        )
        .unwrap();
        let mut config = sven_bootstrap::Config::default();
        for name in ["rea", "re", "atlassian"] {
            config.mcp_servers.insert(name.into(), Default::default());
        }
        assert_eq!(named_mcp_servers(&plan, &config), ["rea"]);
        let open = sven_harness_spec::compile_str(
            "api_version: \"2\"\nname: open\nagent: { profile: coding }\nexecution: { limits: { model_turns: 4 } }\nworkflow:\n  - name: look\n    task: Look.\n",
        )
        .unwrap();
        assert!(named_mcp_servers(&open, &config).is_empty());
    }
}
