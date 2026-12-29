// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in resumable, verifiable agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What happens to a conversation's run when its loop changes or its host
//! restarts (SL-SPEC-002 RUN-3, RUN-4, RUN-5, RUN-8).
//!
//! An edit is refused when it changes a task the run started. Any other edit
//! tells the run, which ends superseded at its next safe boundary; the run
//! of the new revision then starts from a continuation of what it left,
//! checked before it starts. A host that restarts resumes each run it kept
//! from its last checkpoint under the same run id: a run that was paused
//! stays paused, one that waited for a person or a decision waits again,
//! one that was superseded gets its continuation.

use serde_json::Value;
use sven_journal::{Body, DiagnosticKind, Journal, RunConclusion};
use sven_sdk::harness_edit::{apply_edits, revision_digest, EditOp, EditRefusal};
use sven_sdk::harness_plan::HarnessBundle;
use sven_sdk::{Harness, HarnessCheckpoint, TokenPrices};
use sven_vocab::loop_plan::ChangedBy;

use self::edit::{carried_into, refusals, started_tasks};
use super::super::loop_run::keep::Keeper;
use super::super::loop_run::{Forward, LoopRun, RunContext, Status, Superseded};
use super::super::SessionActor;
use super::package::Package;
use super::Revision;
use crate::sessions::{KeptLoop, KeptRun};

pub(in crate::host) mod edit;

/// Who made a revision, and from what (JRN-6, EDT-3).
pub(in crate::host) struct Adopted {
    pub(in crate::host) by: ChangedBy,
    /// A whole plan written from a saved loop or template: its steps are
    /// protected.
    pub(in crate::host) from_source: bool,
    pub(in crate::host) source: Option<String>,
    pub(in crate::host) operations: Vec<String>,
}

/// Marks the steps of `steps` (and of the bodies) that `protected` names.
fn mark_protected(
    steps: &mut [sven_vocab::loop_plan::OutlineStep],
    protected: &std::collections::BTreeSet<String>,
) {
    for step in steps {
        step.protected = protected.contains(&step.name);
        mark_protected(&mut step.body, protected);
    }
}

impl SessionActor {
    /// The harness a run of `revision` executes.
    pub(super) fn harness_of(&self, revision: &Revision) -> anyhow::Result<Harness> {
        let package = Package::lay_out(&revision.bundle, &self.conversation_dir()?)?;
        Ok(self
            .engine(package.as_ref())?
            .load_harness_from_str(&revision.text()?)?)
    }

    /// `inputs` for a fresh run of `harness`: with the package directory and
    /// the package's own places, when the revision carries a package.
    pub(super) fn run_inputs(
        &self,
        revision: &Revision,
        harness: &Harness,
        inputs: Value,
    ) -> anyhow::Result<Value> {
        let workspace = self.conversation_dir()?;
        match Package::of(&revision.bundle, &workspace) {
            Some(package) => package.bind_inputs(harness.plan(), inputs),
            None => Ok(inputs),
        }
    }

    /// Files the accepted revision in the conversation's journal with its
    /// outline, so that a surface draws the plan from the journal alone
    /// (SL-SPEC-014 JRN-6). Nothing is filed when the revision is the one
    /// the host already held.
    pub(super) async fn record_revision(
        &mut self,
        journal: &Journal,
        accepted: &Revision,
        previous: Option<String>,
        operations: Vec<String>,
        by: ChangedBy,
    ) {
        if previous.as_deref() == Some(accepted.digest.as_str()) {
            return;
        }
        self.file_revision(journal, accepted, previous, operations, by)
            .await;
    }

    /// Notes that the held plan was saved as the loop `name` (SAV-1): it is
    /// the plan's source from now on and matches it. The plan is unchanged,
    /// so the revision is filed again with the same digest: the pane keeps
    /// its authors and its run, and reads the new source.
    pub(in crate::host) async fn mark_saved(
        &mut self,
        name: &str,
        by: ChangedBy,
    ) -> Result<(), String> {
        let journal = self
            .journal()
            .await
            .ok_or("the conversation has no journal")?;
        let held = self
            .loops
            .revision()
            .ok_or("this conversation holds no plan")?;
        let saved = Revision {
            source: Some(name.to_string()),
            source_digest: Some(held.digest.clone()),
            ..(*held).clone()
        };
        self.loops.revisions.set(self.id, saved.clone());
        self.file_revision(
            &journal,
            &saved,
            Some(held.digest.clone()),
            vec![format!("save as {name}")],
            by,
        )
        .await;
        Ok(())
    }

    async fn file_revision(
        &mut self,
        journal: &Journal,
        accepted: &Revision,
        previous: Option<String>,
        operations: Vec<String>,
        by: ChangedBy,
    ) {
        let number = match self.loops.revision_count {
            Some(count) => count + 1,
            None => {
                let reading = journal.clone();
                let filed = tokio::task::spawn_blocking(move || {
                    reading
                        .entries()
                        .unwrap_or_default()
                        .iter()
                        .filter(|e| matches!(e.body, Body::LoopRevisionAccepted { .. }))
                        .count() as u64
                })
                .await
                .unwrap_or(0);
                filed + 1
            }
        };
        self.loops.revision_count = Some(number);
        let outline = sven_sdk::loop_outline(&accepted.bundle)
            .map_err(|e| tracing::warn!("session {}: no outline for a revision: {e}", self.id))
            .ok()
            .map(|mut outline| {
                let mut protected = accepted.protected.clone();
                protected.extend(sven_harness_spec::plan_author::check_holders(
                    &accepted.bundle,
                ));
                mark_protected(&mut outline.steps, &protected);
                outline
            });
        let bundle = accepted.text().ok().map(sven_journal::Content::text);
        let body = Body::LoopRevisionAccepted {
            loop_id: self.id.to_string(),
            revision: number,
            digest: accepted.digest.clone(),
            previous_digest: previous,
            by: Some(by),
            operations,
            bundle,
            outline,
            source: accepted.source.clone(),
            source_digest: accepted.source_digest.clone(),
        };
        let journal = journal.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || journal.record(body)).await,
            Ok(Ok(_))
        ) {
            tracing::warn!("session {}: a loop revision was not journaled", self.id);
        }
    }

    /// What a run of this conversation needs around it.
    pub(super) fn run_context(
        &self,
        journal: Journal,
        keeper: &Keeper,
    ) -> anyhow::Result<RunContext> {
        let workspace = self.conversation_dir()?;
        let versions = std::sync::Arc::new(super::super::versions::ServerVersions::new(
            self.context.client.clone(),
            self.id,
            workspace.clone(),
        ));
        Ok(RunContext {
            workspace,
            journal,
            forward: Forward {
                session_id: self.id,
                uploads: self.context.uploads.clone(),
                activity: std::sync::Arc::clone(&self.activity),
                versions,
                superseded: self.loops.superseded.clone(),
                approvals: self.approvals.clone(),
                asks: self.context.asks.clone(),
                journals: std::sync::Arc::clone(&self.context.journals),
                turns: self.loops.turn_source(),
            },
            keeper: keeper.clone(),
            token_prices: self.token_prices(),
        })
    }

    /// The price the host's configuration declares for the conversation's
    /// model; a call whose provider reports no cost is priced at it. None
    /// declared: such a call under a cost ceiling stops the run.
    fn token_prices(&self) -> Option<TokenPrices> {
        let model = self.model_config().ok()?;
        declared_prices(&self.context.config, &model.provider, &model.name)
    }

    /// The `edit` action: applies `ops` to the revision the host holds, unless
    /// a run of the loop has started a task the edit changes.
    pub(super) async fn edit(
        &mut self,
        ops: Vec<Value>,
        active: Option<Status>,
        journal: &Journal,
    ) -> Result<(), String> {
        let Some(held) = self.loops.revision() else {
            return Err("this host holds no revision of the loop to edit".into());
        };
        let ops: Vec<EditOp> = ops
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(|e| format!("an edit operation is not one this host knows: {e}"))?;
        let operations: Vec<String> = ops.iter().map(describe_op).collect();
        let edited = apply_edits(&held.bundle, &ops, None).map_err(|refusal| match refusal {
            EditRefusal::Invalid { errors } => errors
                .iter()
                .map(|e| format!("{}: {}", e.path, e.message))
                .collect::<Vec<_>>()
                .join("; "),
            EditRefusal::Stale { current } => format!("the revision is now {current}"),
        })?;
        let bundle = HarnessBundle {
            document: edited.document,
            ..held.bundle.clone()
        };
        let change = Adopted {
            by: ChangedBy::Person,
            from_source: false,
            source: held.source.clone(),
            operations,
        };
        self.adopt(bundle, change, active, journal).await
    }

    /// Makes `bundle` the loop's revision: refused when it changes a task a
    /// run started (RUN-4, RUN-5); a run that has not ended and is running
    /// is told, and continues in it (RUN-3). The accepted revision is filed
    /// in the journal with who made it (JRN-6).
    pub(in crate::host) async fn adopt(
        &mut self,
        bundle: HarnessBundle,
        change: Adopted,
        active: Option<Status>,
        journal: &Journal,
    ) -> Result<(), String> {
        let held = self.loops.revision();
        let compiled = bundle
            .compile()
            .map_err(|e| format!("the revision does not compile: {e}"))?;
        let running = matches!(active, Some(Status::Running | Status::Paused));
        if let (true, Some(run)) = (running, &self.loops.run) {
            let reading = journal.clone();
            let entries =
                tokio::task::spawn_blocking(move || reading.entries().unwrap_or_default())
                    .await
                    .map_err(|e| e.to_string())?;
            let carried = carried_into(&entries, run.id());
            let started = started_tasks(run.harness().plan(), &entries, run.id(), &carried);
            let refused = refusals(run.harness().plan(), &compiled.plan, &started);
            if !refused.is_empty() {
                return Err(refused.join("; "));
            }
        }
        let digest = revision_digest(&bundle);
        if let Some(keeper) = &self.loops.keeper {
            keeper.revised(bundle.clone());
        }
        if let (true, Some(run)) = (active == Some(Status::Running), &self.loops.run) {
            if revision_digest(run.revision()) != digest {
                run.supersede();
            }
        }
        let protected = sven_harness_spec::plan_author::protected_after(
            held.as_ref().map_or("", |h| h.bundle.document.as_str()),
            &held
                .as_ref()
                .map(|h| h.protected.clone())
                .unwrap_or_default(),
            sven_harness_spec::plan_author::RevisionFact {
                document: &bundle.document,
                by_person: change.by == ChangedBy::Person,
                from_source: change.from_source,
            },
        );
        // A plan written from a saved loop matches it; one edited from it no
        // longer does, but still names the revision it came from.
        let source_digest = match (&change.source, change.from_source) {
            (Some(_), true) => Some(digest.clone()),
            (Some(_), false) => held.as_ref().and_then(|h| h.source_digest.clone()),
            (None, _) => None,
        };
        let accepted = Revision {
            bundle,
            digest,
            protected,
            source: change.source,
            source_digest,
        };
        let previous = held.map(|h| h.digest.clone());
        self.loops.revisions.set(self.id, accepted.clone());
        self.record_revision(journal, &accepted, previous, change.operations, change.by)
            .await;
        Ok(())
    }

    /// A run ended superseded: starts the run of the loop's latest revision
    /// from a continuation of it.
    pub(in crate::host) async fn loop_superseded(&mut self, ended: Superseded) {
        let Some(old) = self.loops.run.as_ref().filter(|run| run.id() == ended.run) else {
            return;
        };
        let previous = (old.harness().clone(), old.earlier_runs().to_vec());
        self.continue_run(ended.run, previous, ended.checkpoint)
            .await;
    }

    /// Starts the continuation of run `from`, which left `checkpoint` under
    /// `previous` (its harness and the runs it continued itself).
    pub(super) async fn continue_run(
        &mut self,
        from: String,
        previous: (Harness, Vec<String>),
        checkpoint: Option<HarnessCheckpoint>,
    ) {
        let Some(journal) = self.journal().await else {
            return;
        };
        let (Some(revision), Some(keeper)) = (self.loops.revision(), self.loops.keeper.clone())
        else {
            return;
        };
        let bundle = revision.bundle.clone();
        let redo = self.loops.pending_redo.take().unwrap_or_default();
        let started = (|| -> anyhow::Result<LoopRun> {
            let left = checkpoint
                .ok_or_else(|| anyhow::anyhow!("the superseded run left no checkpoint"))?;
            let harness = self.harness_of(&revision)?;
            let continuation =
                harness.continuation_redoing(&previous.0, &left, &previous.1, &redo)?;
            let (inputs, earlier_runs) = (
                continuation.inputs.clone(),
                continuation.earlier_runs.clone(),
            );
            let run = harness.start_continuation(continuation)?;
            let kept = KeptRun {
                id: run.run_id().to_string(),
                revision: bundle.clone(),
                inputs,
                earlier_runs,
                checkpoint: None,
                paused: false,
                superseded: false,
            };
            let context = self.run_context(journal.clone(), &keeper)?;
            LoopRun::launch(harness, bundle.clone(), run, kept, context)
        })();
        match started {
            Ok(run) => {
                crate::console::say!("[{}] continues run {}", self.short(), short(&from));
                self.loops.run = Some(run);
            }
            Err(e) => {
                let detail = format!("the run that continues {from} did not start: {e:#}");
                tracing::warn!("session {}: {detail}", self.id);
                crate::console::say!("[{}] {detail}", self.short());
                keeper.ended(&from);
                self.loops.run = None;
                let written = tokio::task::spawn_blocking(move || {
                    journal.record(Body::DiagnosticFlag {
                        flag: DiagnosticKind::Error,
                        detail,
                        refs: Vec::new(),
                    })
                })
                .await;
                if !matches!(written, Ok(Ok(_))) {
                    tracing::warn!("a loop continuation's failure was not journaled");
                }
            }
        }
    }

    /// The host restarted: resumes the loop run it kept for this session.
    pub(in crate::host) async fn resume_loop(&mut self) {
        let Some(kept) = self.context.sessions.load_loop(self.id) else {
            return;
        };
        let Some(journal) = self.journal().await else {
            return;
        };
        let journal = journal.on_thread(kept.thread.clone());
        if self.model.is_none() {
            self.model.clone_from(&kept.model);
        }
        let keeper = Keeper::new(
            self.context.sessions.clone(),
            self.id,
            kept.clone(),
            std::sync::Arc::clone(&self.loops.kept_written),
        );
        self.loops
            .revisions
            .set(self.id, Revision::of(kept.revision.clone()));
        self.loops.keeper = Some(keeper.clone());
        let Some(run) = kept.run.clone() else {
            return;
        };
        match self
            .restore_run(&kept, run.clone(), journal.clone(), &keeper)
            .await
        {
            Ok(()) => crate::console::say!("[{}] resumed run {}", self.short(), short(&run.id)),
            Err(e) => {
                let detail = format!("run {} could not be resumed: {e:#}", run.id);
                tracing::warn!("session {}: {detail}", self.id);
                crate::console::say!("[{}] {detail}", self.short());
                keeper.ended(&run.id);
                let written = tokio::task::spawn_blocking(move || {
                    journal.record(Body::DiagnosticFlag {
                        flag: DiagnosticKind::Error,
                        detail,
                        refs: Vec::new(),
                    })
                })
                .await;
                if !matches!(written, Ok(Ok(_))) {
                    tracing::warn!("a loop resume's failure was not journaled");
                }
            }
        }
    }

    async fn restore_run(
        &mut self,
        kept: &KeptLoop,
        run: KeptRun,
        journal: Journal,
        keeper: &Keeper,
    ) -> anyhow::Result<()> {
        let revision = Revision::of(run.revision.clone());
        let harness = self.harness_of(&revision)?;
        if run.superseded {
            // It ended superseded and its continuation never started.
            self.continue_run(
                run.id.clone(),
                (harness, run.earlier_runs.clone()),
                run.checkpoint.clone(),
            )
            .await;
            return Ok(());
        }
        let context = self.run_context(journal.clone(), keeper)?;
        let Some(checkpoint) = run.checkpoint.clone() else {
            // The host went down before the run's first step: nothing of it
            // is to be resumed; its inputs start a run of the same revision.
            let fresh = harness.start(run.inputs.clone())?;
            let id = run.id.clone();
            let ended = tokio::task::spawn_blocking(move || {
                journal.record(Body::RunEnded {
                    run: id,
                    conclusion: RunConclusion::Stopped,
                    outcome: None,
                    reason: Some("the host restarted before the run's first step".into()),
                    trajectory: None,
                    audit: None,
                })
            })
            .await;
            if !matches!(ended, Ok(Ok(_))) {
                tracing::warn!("a restarted loop run's end was not journaled");
            }
            let kept_run = KeptRun {
                id: fresh.run_id().to_string(),
                checkpoint: None,
                ..run
            };
            self.loops.run = Some(LoopRun::launch(
                harness,
                revision.bundle,
                fresh,
                kept_run,
                context,
            )?);
            return Ok(());
        };
        if run.paused {
            self.loops.run = Some(LoopRun::paused(
                harness,
                revision.bundle,
                &run,
                checkpoint,
                context,
            ));
            return Ok(());
        }
        let resumed = harness.resume(checkpoint)?;
        let launched = LoopRun::launch(harness, revision.bundle, resumed, run, context)?;
        // The loop changed since the run began: it is superseded as soon
        // as it executes again.
        if revision_digest(launched.revision()) != revision_digest(&kept.revision) {
            launched.supersede();
        }
        self.loops.run = Some(launched);
        Ok(())
    }
}

/// The price `config` declares (`cost.prices`, by `provider/model`) for
/// `model` at `provider`.
fn declared_prices(
    config: &sven_bootstrap::Config,
    provider: &str,
    model: &str,
) -> Option<TokenPrices> {
    let price = config.cost.prices.get(&format!("{provider}/{model}"))?;
    Some(TokenPrices {
        input: price.input_per_mtok,
        output: price.output_per_mtok,
        cached_input: price.cache.map(|cache| cache.read_per_mtok),
    })
}

fn short(run: &str) -> &str {
    run.get(..8).unwrap_or(run)
}

/// An edit operation in words, for the journal's record of who changed what.
fn describe_op(op: &EditOp) -> String {
    match op {
        EditOp::Set { path, .. } => format!("set {path}"),
        EditOp::Remove { path } => format!("remove {path}"),
        EditOp::Insert { task, .. } => format!(
            "insert task {}",
            task.get("name").and_then(Value::as_str).unwrap_or("?")
        ),
        EditOp::Move { task, .. } => format!("move task {task}"),
        EditOp::Rename { task, to } => format!("rename task {task} to {to}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declared_price_prices_the_conversations_model_and_no_other() {
        let mut config = sven_bootstrap::Config::default();
        config.cost.prices = serde_json::from_value(serde_json::json!({
            "openai/m": {
                "input_per_mtok": 3.0,
                "output_per_mtok": 15.0,
                "cache": {"read_per_mtok": 0.3, "write_per_mtok": 3.75}
            }
        }))
        .unwrap();
        assert_eq!(
            declared_prices(&config, "openai", "m"),
            Some(TokenPrices {
                input: 3.0,
                output: 15.0,
                cached_input: Some(0.3),
            })
        );
        assert_eq!(declared_prices(&config, "openai", "other"), None);
    }
}
