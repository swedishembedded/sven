// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The SDK's harness object: a YAML-defined agent workflow, loaded, run,
//! checkpointed and resumed without writing Rust for it.
//!
//! A harness is a compiled [`HarnessPlan`]: bounded steps, declared inputs
//! and outputs, declared capabilities and limits. [`Engine::load_harness`]
//! parses and compiles it offline - the same bar every child spawn clears -
//! and registers it on the engine's [`HarnessRegistry`], so the `delegate`
//! steps of the workflows it imports resolve it by name. [`Harness::start`] builds a
//! [`HarnessRun`]: one independent kernel session driven by a
//! [`HarnessMachine`] through [`RuntimeBuilder::with_machine`] - an ordinary
//! kernel machine wired by the ordinary builder, with the plan's declared
//! capabilities as its permission policy. Nothing about the run is new
//! machinery: the same executors, the same tool registry, the same child
//! spawner a mode-registered session gets, so many runs go through one
//! engine concurrently.
//!
//! A run reports a typed [`HarnessOutcome`]: the plan's own verdict (a
//! `return` value or a `fail` code, read from the run's outcome fact, never
//! inferred), how the run ended, the structured trace, and the token usage.
//! A run stopped by a bound leaves a [`HarnessCheckpoint`] - the kernel
//! snapshot, pinned to the digest it was taken under - and
//! [`Harness::resume`] continues a checkpoint whose plan (and, for a package
//! run, whose imports) still match. The operation a suspension interrupted
//! did not complete; on resume the step runs again from its beginning.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_harness_runtime::{HarnessMachine, HarnessRegistry};
use sven_harness_spec::{HarnessBundle, HarnessPlan};
use sven_hsm::Snapshot;

use crate::engine::Engine;
use crate::error::CallError;

mod artifact_store;
mod artifacts;
mod budgets;
mod conversation_turns;
mod conversations;
mod handoff;
pub(crate) mod live_trajectory;
mod outcome;
mod outline;
mod package_skills;
mod record;
mod requester;
mod run;
mod run_artifacts;
mod run_journal;
mod run_observation;
mod run_places;
mod run_records;
mod run_repositories;
mod run_support;
mod scratchpad;
mod steering;
mod trajectory;
mod usage_record;

pub use artifact_store::{ArtifactPublisher, PublishedAs};
pub use artifacts::{ArtifactDirectory, ArtifactResolver};
pub use conversation_turns::AgentTurns;
pub use conversations::{read_conversations, NamedConversation};
pub use handoff::{ItemCheckpoint, Publication};
pub use live_trajectory::ConversationUpdate;
pub use outline::loop_outline;
pub use record::{HarnessRecording, HarnessReplay};
pub use run::{HarnessFailure, HarnessOutcome, HarnessRun};
pub use run_records::RunRecords;
pub use steering::HarnessSteering;
pub use sven_session_store::trace_images::TrajectoryImage;
pub use trajectory::{write_trajectory_images, Correction, RefusedMessage};
pub use usage_record::UsageRecord;

/// Compiles a bare harness document offline, exactly as
/// [`Engine::load_harness_from_str`] would, without an engine or a
/// registration: for checking a document a program wrote before anything
/// depends on it.
///
/// # Errors
///
/// [`CallError::Precondition`] naming the parse, validation or compile
/// failure.
pub fn compile_harness(yaml: &str) -> Result<HarnessPlan, CallError> {
    sven_harness_spec::compile_str(yaml).map_err(|e| CallError::Precondition(e.to_string()))
}

/// The revision a harness text stands for, as [`Engine::load_harness_from_str`]
/// reads it: a package (top-level `document`, `imports`) as its bundle, a
/// bare document as a bundle of that document alone. Not compiled: an edit
/// may be what repairs it.
///
/// # Errors
///
/// [`CallError::Precondition`] when the text is not YAML or not a valid
/// bundle.
pub fn parse_revision(text: &str) -> Result<HarnessBundle, CallError> {
    match bundle_or_document(text).map_err(CallError::Precondition)? {
        Either::Bundle(bundle) => Ok(bundle),
        Either::Document(document) => Ok(HarnessBundle {
            document,
            ..HarnessBundle::default()
        }),
    }
}

/// The plan view of a revision: its compiled graph in the author's units
/// (tasks, checks, repairs, loops, imports, publications) with stable ids,
/// execution edges, data bindings, per-task definition digests and where each
/// node is written. It is what a client draws instead of reading YAML; its
/// JSON Schema is [`harness_plan::PLAN_VIEW_SCHEMA`](crate::harness_plan::PLAN_VIEW_SCHEMA).
///
/// # Errors
///
/// [`CallError::Precondition`] naming the parse, validation or compile
/// failure of the revision.
pub fn harness_plan_view(
    bundle: &HarnessBundle,
) -> Result<sven_harness_spec::plan_view::PlanView, CallError> {
    sven_harness_spec::plan_view::plan_view(bundle)
        .map_err(|e| CallError::Precondition(e.to_string()))
}

impl Engine {
    /// Loads a harness from a YAML file and registers it on this engine.
    ///
    /// The file is either a bare workflow document or a package (top-level
    /// `document` and `imports` keys). It is parsed, validated and compiled
    /// offline, and registered under the plan's own name, so this engine's
    /// sessions resolve it.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the file cannot be read, is not
    /// valid YAML, or its parse, validation or compile fails; a name that
    /// is already registered is refused (a registry is a set, not a
    /// scratchpad).
    pub fn load_harness(&self, path: impl AsRef<Path>) -> Result<Harness, CallError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(|e| {
            CallError::Precondition(format!("cannot read {}: {e}", path.as_ref().display()))
        })?;
        self.load_harness_from_str(&text)
    }

    /// Loads a harness from YAML text - a bare document, or a package whose
    /// top level carries `document` (and optionally `imports`).
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the text is not valid YAML, or its
    /// parse, validation or compile fails; a name that is already
    /// registered is refused.
    pub fn load_harness_from_str(&self, yaml: &str) -> Result<Harness, CallError> {
        let refuse = |detail: String| CallError::Precondition(detail);
        let (plan, source, bundle_digest) = match bundle_or_document(yaml).map_err(refuse)? {
            Either::Bundle(bundle) => {
                let compiled = bundle.compile().map_err(|e| refuse(e.to_string()))?;
                let plan = Arc::new(compiled.plan);
                // The imported workflows are what its `use` tasks delegate
                // to; they register with the main one or not at all.
                let mut set: Vec<_> = compiled.imports.into_iter().map(Arc::new).collect();
                set.push(Arc::clone(&plan));
                self.harnesses
                    .register_package(set)
                    .map_err(|e| refuse(e.to_string()))?;
                (plan, HarnessSource::Bundle(bundle), Some(compiled.digest))
            }
            Either::Document(text) => {
                let plan = Arc::new(
                    sven_harness_spec::compile_str(&text).map_err(|e| refuse(e.to_string()))?,
                );
                self.harnesses
                    .register_compiled(Arc::clone(&plan))
                    .map_err(|e| refuse(e.to_string()))?;
                (plan, HarnessSource::Document(text), None)
            }
        };
        Ok(Harness {
            engine: self.clone(),
            plan,
            source,
            bundle_digest,
        })
    }

    /// The harness of a bare document: the one this engine already
    /// registered from the same document, else the document loaded now. A
    /// panel evaluated twice on one engine asks for its documents twice.
    ///
    /// # Errors
    ///
    /// As [`Self::load_harness_from_str`]; a different plan registered under
    /// the document's name is refused.
    pub(crate) fn harness_for_document(&self, yaml: &str) -> Result<Harness, CallError> {
        if let Ok(Either::Document(text)) = bundle_or_document(yaml) {
            let plan = compile_harness(&text)?;
            if let Some(known) = self.harnesses.resolve(&plan.name) {
                if known.digest == plan.digest {
                    return Ok(Harness {
                        engine: self.clone(),
                        plan: known,
                        source: HarnessSource::Document(text),
                        bundle_digest: None,
                    });
                }
            }
        }
        self.load_harness_from_str(yaml)
    }

    /// The registry every session this engine builds resolves harness
    /// children against.
    #[must_use]
    pub fn harness_registry(&self) -> Arc<HarnessRegistry> {
        Arc::clone(&self.harnesses)
    }
}

/// What a [`Harness`] was loaded from: the source a resume re-compiles and
/// pins against.
#[derive(Clone)]
enum HarnessSource {
    /// A document plus the workflows it imports. A changed import is a
    /// changed program.
    Bundle(HarnessBundle),
    /// A bare document; it imports nothing.
    Document(String),
}

/// Distinguishes a bundle from a bare harness document: a bundle's top
/// level carries a `document` key.
fn bundle_or_document(yaml: &str) -> Result<Either, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(yaml).map_err(|e| format!("not valid YAML: {e}"))?;
    match &value {
        serde_yaml::Value::Mapping(mapping) if mapping.contains_key("document") => {
            let bundle = serde_yaml::from_value::<HarnessBundle>(value)
                .map_err(|e| format!("not a valid bundle: {e}"))?;
            Ok(Either::Bundle(bundle))
        }
        _ => Ok(Either::Document(yaml.to_string())),
    }
}

enum Either {
    Bundle(HarnessBundle),
    Document(String),
}

/// A harness this engine can run: the compiled plan, plus the source a
/// resume re-compiles and pins against.
#[derive(Clone)]
pub struct Harness {
    engine: Engine,
    plan: Arc<HarnessPlan>,
    source: HarnessSource,
    /// The bundle's content digest, when the harness is a package: the
    /// identity a fresh run pins itself to.
    bundle_digest: Option<String>,
}

/// A suspended harness run: the kernel snapshot, pinned to the plan (and,
/// for a bundle run, the bundle) it was taken under.
///
/// Serializes to JSON, so a host can store a checkpoint and resume it in
/// another process.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HarnessCheckpoint {
    pub(crate) snapshot: Snapshot,
    /// The digest of the plan the run ran under.
    pub plan_digest: String,
    /// The digest of the bundle the run pinned, when it ran from one.
    pub bundle_digest: Option<String>,
    /// The id the run published its events under; a resume keeps it, so
    /// the two episodes' events read as one run's.
    pub run_id: String,
    /// What the run had spent on model calls, in millionths of a USD; a
    /// resume goes on from it.
    #[serde(default)]
    pub spent_microusd: u64,
}

impl HarnessCheckpoint {
    /// The state the run rests in: `WaitingForPerson` for a run that waits
    /// at a person gate, a waiting or advancing state for one a bound or a
    /// suspension stopped.
    #[must_use]
    pub fn state(&self) -> &str {
        &self.snapshot.state
    }
}

impl Harness {
    /// The continuation of a superseded run of `previous` for a run of this
    /// harness (SL-SPEC-002 RUN-3): `left` is what the superseded run left
    /// ([`HarnessRun::checkpoint`] after it ended superseded), `earlier_runs`
    /// the runs it itself continued, oldest first. The old state is read only
    /// against the plan it ran; the continuation is a new state, checked
    /// again by [`Self::start_continuation`].
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when `left` was not taken under
    /// `previous`, or this harness's plan view cannot be built.
    pub fn continuation(
        &self,
        previous: &Harness,
        left: &HarnessCheckpoint,
        earlier_runs: &[String],
    ) -> Result<sven_harness_runtime::Continuation, CallError> {
        self.continuation_redoing(
            previous,
            left,
            earlier_runs,
            &sven_harness_runtime::Redo::default(),
        )
    }

    /// [`Self::continuation`] that runs the tasks of `redo` again although
    /// the old run completed them (SL-SPEC-014 RER-1, RER-2).
    ///
    /// # Errors
    ///
    /// As [`Self::continuation`].
    pub fn continuation_redoing(
        &self,
        previous: &Harness,
        left: &HarnessCheckpoint,
        earlier_runs: &[String],
        redo: &sven_harness_runtime::Redo,
    ) -> Result<sven_harness_runtime::Continuation, CallError> {
        if left.plan_digest != previous.plan.digest {
            return Err(CallError::Precondition(format!(
                "the run's state was taken under plan digest {}, not {}",
                left.plan_digest, previous.plan.digest
            )));
        }
        let state = sven_harness_runtime::HarnessRunState::load(&left.snapshot.context);
        if state
            .plan_digest
            .as_deref()
            .is_some_and(|d| d != previous.plan.digest)
        {
            return Err(CallError::Precondition(
                "the run's state names another plan than its checkpoint".to_string(),
            ));
        }
        let view = harness_plan_view(&self.bundle())?;
        let old = sven_harness_runtime::SupersededRun {
            run: &left.run_id,
            earlier_runs,
            plan: &previous.plan,
            state: &state,
            spent_microusd: left.spent_microusd,
        };
        Ok(sven_harness_runtime::Continuation::build_redoing(
            &old,
            &self.plan,
            &view.bindings,
            redo,
        ))
    }

    /// Starts a run of this harness from `continuation`, under a new run id,
    /// once sven has checked it against this plan: built for it, every
    /// carried task the plan's own, no budget overspent. Its inputs are the
    /// superseded run's.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] naming every problem the check found.
    pub fn start_continuation(
        &self,
        continuation: sven_harness_runtime::Continuation,
    ) -> Result<HarnessRun, CallError> {
        continuation
            .check(&self.plan)
            .map_err(|problems| CallError::Precondition(problems.join("; ")))?;
        let spent = continuation.spent_microusd;
        let mut run = self.start(continuation.inputs.clone())?;
        run.continuation = Some(continuation);
        run.spent.store(spent, std::sync::atomic::Ordering::SeqCst);
        Ok(run)
    }

    /// The revision this harness was loaded from, as a bundle.
    fn bundle(&self) -> HarnessBundle {
        match &self.source {
            HarnessSource::Bundle(bundle) => bundle.clone(),
            HarnessSource::Document(document) => HarnessBundle {
                document: document.clone(),
                ..HarnessBundle::default()
            },
        }
    }

    /// The plan's own name: what a `delegate` step resolves.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.plan.name
    }

    /// The plan's digest: the identity a checkpoint pins.
    #[must_use]
    pub fn digest(&self) -> &str {
        &self.plan.digest
    }

    /// The compiled plan: entry, inputs, outputs, capabilities, limits,
    /// steps.
    #[must_use]
    pub fn plan(&self) -> &HarnessPlan {
        &self.plan
    }

    /// Whether `inputs` satisfies the plan's declared inputs: every
    /// required name present, and every value given of the declared type and
    /// satisfying its schema.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] naming every violated field.
    pub fn validate_inputs(&self, inputs: &Value) -> Result<(), CallError> {
        let Some(declared) = &self.plan.inputs else {
            return Ok(());
        };
        let Value::Object(object) = inputs else {
            return Err(CallError::Precondition(
                "harness inputs must be a JSON object".to_string(),
            ));
        };
        let mut problems = Vec::new();
        for (name, input) in declared {
            match object.get(name) {
                // A run driven from a conversation asks for what is missing
                // instead of refusing to start (SL-SPEC-014 FLD-5).
                None if input.required && self.plan.context.is_none() => {
                    problems.push(format!("missing input `{name}`"));
                }
                None => {}
                Some(value) => {
                    if let Err(why) = input.check(value) {
                        problems.push(format!("`{name}` {why}"));
                    }
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(CallError::Precondition(problems.join("; ")))
        }
    }

    /// `inputs` with every optional input it does not give set to its
    /// default (`null` without one), so templates and the checkpoint read
    /// the values the run ran with.
    fn with_defaults(&self, mut inputs: Value) -> Value {
        if let (Some(declared), Value::Object(object)) = (&self.plan.inputs, &mut inputs) {
            for (name, input) in declared {
                if !object.contains_key(name) {
                    if let Some(value) = input.absent_value() {
                        object.insert(name.clone(), value);
                    }
                }
            }
        }
        inputs
    }

    /// Starts a run of this harness with `inputs`.
    ///
    /// The inputs are validated against the plan before anything starts -
    /// nothing is sent anywhere until they check out.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the inputs do not satisfy the
    /// plan.
    pub fn start(&self, inputs: Value) -> Result<HarnessRun, CallError> {
        self.validate_inputs(&inputs)?;
        let inputs = self.with_defaults(inputs);
        let bundle = match &self.source {
            HarnessSource::Bundle(bundle) => Some(Arc::new(bundle.clone())),
            HarnessSource::Document(_) => None,
        };
        Ok(HarnessRun::starting(
            self.engine.clone(),
            Arc::clone(&self.plan),
            inputs,
            bundle,
            self.bundle_digest.clone(),
        ))
    }

    /// Resumes a checkpointed run of this harness.
    ///
    /// The checkpoint is rebuilt under this harness's own program: a plan -
    /// or, for a package run, an import set - whose digest no longer matches
    /// the checkpoint's is refused offline, before anything runs.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the checkpoint belongs to another
    /// harness or to a changed program.
    pub fn resume(&self, checkpoint: HarnessCheckpoint) -> Result<HarnessRun, CallError> {
        if checkpoint.plan_digest != self.plan.digest {
            return Err(CallError::Precondition(format!(
                "the checkpoint was taken under plan digest {}, this harness is {}",
                checkpoint.plan_digest, self.plan.digest
            )));
        }
        // A task with an outside effect the checkpoint interrupted after it
        // acted is not run again: the run waits for a person (RUN-6).
        let uncertain = sven_harness_runtime::HarnessRunState::load(&checkpoint.snapshot.context)
            .interrupted_external_task(&self.plan);
        let (machine, _) = match &self.source {
            HarnessSource::Document(text) => {
                HarnessMachine::restore(text.clone(), checkpoint.snapshot.clone())
            }
            HarnessSource::Bundle(bundle) => {
                HarnessMachine::restore_bundle(bundle, checkpoint.snapshot.clone())
            }
        }
        .map_err(|e| CallError::Precondition(format!("cannot resume: {e}")))?;
        let policy = HarnessMachine::permission_policy_for(machine.run());
        let mut run = HarnessRun::resumed(
            self.engine.clone(),
            Arc::clone(&self.plan),
            Box::new(sven_hsm::Hsm::new(machine)),
            policy,
            checkpoint.snapshot,
            checkpoint.run_id,
        );
        run.uncertain = uncertain;
        run.spent.store(
            checkpoint.spent_microusd,
            std::sync::atomic::Ordering::SeqCst,
        );
        Ok(run)
    }
}
