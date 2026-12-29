// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering the plan an agent
// follows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a conversation's loop takes over the wire beyond start, pause and
//! edit (SL-SPEC-014 PRO-2): the values given to the plan's inputs before a
//! start, a person's `fill`, and `rerun` and `retry` of a step.

use std::collections::BTreeMap;

use async_trait::async_trait;
use sven_control::loops::LoopState;
use sven_interaction::{Model, Source};
use sven_journal::{AttemptOutcome, Body, Entry, Journal};

use super::super::loop_run::Status;
use sven_vocab::loop_plan::LoopFact;

use super::Revising;
use crate::host::loop_port::held_of;
use sven_bootstrap::loop_tool::Held;

/// The loop host's part of the wire: inputs, `fill` and `rerun`.
#[async_trait]
pub(in crate::host) trait Wiring: Revising {
    /// The inputs of a start: the values given to the plan before it, under
    /// the ones the start names.
    async fn start_inputs(&mut self, named: serde_json::Value) -> serde_json::Value {
        let mut inputs = self.prefilled().await;
        if let Some(named) = named.as_object() {
            inputs.extend(named.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        serde_json::Value::Object(inputs.into_iter().collect())
    }

    /// The values of the plan's inputs set before a start, in the order the
    /// journal filed them (a later one replaces an earlier one).
    async fn prefilled(&mut self) -> BTreeMap<String, serde_json::Value> {
        if self.loops_mut().prefills.is_none() {
            let filed = match self.journal().await {
                Some(journal) => tokio::task::spawn_blocking(move || {
                    let mut filed = BTreeMap::new();
                    for entry in journal.entries().unwrap_or_default() {
                        if let Body::LoopFilled {
                            field,
                            value: sven_journal::Content::Inline { text },
                            run: None,
                            ..
                        } = entry.body
                        {
                            if let Ok(value) = serde_json::from_str(&text) {
                                filed.insert(field, value);
                            }
                        }
                    }
                    filed
                })
                .await
                .unwrap_or_default(),
                None => BTreeMap::new(),
            };
            self.loops_mut().prefills = Some(filed);
        }
        self.loops_mut().prefills.clone().unwrap_or_default()
    }

    /// A person's value for a field of the plan before its start (FLD-3,
    /// FLD-7), checked against the field's declaration and filed with its
    /// source.
    async fn fill_field(
        &mut self,
        field: String,
        value: serde_json::Value,
        source: sven_vocab::loop_plan::ValueSource,
        journal: &Journal,
    ) -> Result<(), String> {
        if self.loops_mut().active() {
            return Err(
                "a run drives this loop: its variables are filled by the model in its turns; \
                 change the plan, or pause and edit it"
                    .into(),
            );
        }
        let held = self
            .loops()
            .revision()
            .ok_or("this conversation holds no loop")?;
        let plan = held.bundle.compile().map_err(|e| e.to_string())?.plan;
        let fill = sven_harness_runtime::fill_for_plan(
            &plan,
            &serde_json::json!({"name": field, "value": value}),
        )?;
        let mut cache = self.prefilled().await;
        cache.insert(fill.name.clone(), fill.value.clone());
        self.loops_mut().set_prefills(cache);
        let fact = LoopFact::Filled {
            field: fill.name.clone(),
            value: fill.value.to_string(),
            source,
            found_at: None,
        };
        let body = Body::LoopFilled {
            field: fill.name,
            value: sven_journal::Content::text(fill.value.to_string()),
            source,
            found_at: None,
            run: None,
            step: None,
        };
        let journal = journal.clone();
        match tokio::task::spawn_blocking(move || journal.record(body)).await {
            Ok(Ok(_)) => {
                self.tell(fact);
                Ok(())
            }
            _ => Err("the value was not journaled".into()),
        }
    }

    /// Runs a step again as a new attempt (RER-1 to RER-3, RER-6): the run
    /// that rests (Blocked, Paused or ended) is continued by a run that
    /// carries every step it completed except the step, and, with
    /// `with_stale`, the steps that read what it makes. The earlier attempts
    /// stay in the record.
    async fn rerun(
        &mut self,
        step: &str,
        item: Option<String>,
        with_stale: bool,
        confirm: bool,
    ) -> Result<(), String> {
        if self
            .current_goal()
            .is_some_and(|goal| goal.status.is_active())
        {
            return Err("a goal drives this conversation; pause or clear it first".into());
        }
        if item.is_some() {
            return Err(
                "running one item of a for-each again is not carried out by this host yet; \
                 run the for-each step again"
                    .into(),
            );
        }
        let run = self
            .loops()
            .run
            .as_ref()
            .ok_or("this loop has no run to continue")?;
        let plan = run.harness().plan();
        if !plan.task_digests.contains_key(step) {
            return Err(format!("the loop has no step `{step}`"));
        }
        if plan.no_retry.contains(step) && !confirm {
            return Err(format!(
                "step `{step}` has an effect outside the conversation (`effect: external`); \
                 run it again only with the person's confirmation: send the command again with confirm"
            ));
        }
        let redo = sven_harness_runtime::Redo {
            tasks: std::iter::once(step.to_string()).collect(),
            with_stale,
        };
        match run.status() {
            Status::Running if run.blocked() => {
                run.supersede();
                self.loops_mut().pending_redo = Some(redo);
                Ok(())
            }
            Status::Running => Err(
                "a step is running: pause the loop, or wait until it rests Blocked or ends".into(),
            ),
            Status::Paused | Status::Ended => {
                let (from, previous, left) = (
                    run.id().to_string(),
                    (run.harness().clone(), run.earlier_runs().to_vec()),
                    run.last_checkpoint(),
                );
                let Some(left_state) = left.as_ref() else {
                    return Err("the run kept no state to continue from".into());
                };
                // The continuation is built (and discarded) before the paused
                // run is cancelled: when it cannot be built, the run stays as
                // it was and the person is told why.
                let revision = self
                    .loops()
                    .revision()
                    .ok_or("this conversation holds no loop")?;
                if self.loops().keeper.is_none() {
                    return Err("this conversation keeps no loop run to continue".into());
                }
                self.harness_of(&revision)
                    .and_then(|harness| {
                        harness
                            .continuation_redoing(&previous.0, left_state, &previous.1, &redo)
                            .map(drop)
                            .map_err(Into::into)
                    })
                    .map_err(|e| format!("the step cannot be run again: {e:#}"))?;
                if run.status() == Status::Paused {
                    run.cancel().await;
                }
                self.loops_mut().pending_redo = Some(redo);
                self.continue_run(from, previous, left).await;
                Ok(())
            }
        }
    }
    /// The library this conversation's loops are kept in and listed from:
    /// the project's `.agents/loops` or the person's own directory (SAV-4).
    fn loop_library(&self) -> Result<sven_bootstrap::loop_tool::DirectoryLibrary, String> {
        let dir = self.conversation_dir().map_err(|e| format!("{e:#}"))?;
        Ok(sven_bootstrap::loop_tool::DirectoryLibrary::new(
            Some(dir),
            sven_roots::home_dir(),
        ))
    }

    /// A person's save of the held plan (SAV-1, SAV-3, SAV-7): the checks of
    /// the `loop` tool's `save`, answering where it was kept. A plan saved as
    /// a loop is that loop from then on.
    async fn save_plan(
        &mut self,
        request: &sven_bootstrap::loop_tool::SaveRequest,
    ) -> Result<String, String> {
        let held = self
            .held_plan()
            .await
            .ok_or("this conversation holds no plan to save")?;
        // A template is checked against the values the conversation holds; if
        // they cannot be read the check cannot run, and nothing is saved.
        let fills = if request.template {
            self.snapshot_of(sven_interaction::template_fills)
                .await
                .ok_or("the values the plan holds could not be read, so the template cannot be checked against them; nothing was saved")??
        } else {
            BTreeMap::new()
        };
        let library = self.loop_library()?;
        let saved = sven_bootstrap::loop_tool::save_plan(&library, &held, &fills, request).await?;
        if !saved.template {
            self.mark_saved(&saved.name, sven_vocab::loop_plan::ChangedBy::Person)
                .await?;
        }
        Ok(saved.kept)
    }

    /// "Leave it" (RER-2): the stale mark of `step` goes. The answer is what
    /// the journal records of the accepted command; the pane reads it from
    /// there.
    fn keep_stale(&self, step: &str) -> Result<serde_json::Value, String> {
        let held = self
            .loops()
            .revision()
            .ok_or("this conversation holds no loop")?;
        let plan = held.bundle.compile().map_err(|e| e.to_string())?.plan;
        if !plan.task_digests.contains_key(step) {
            return Err(format!("the loop has no step `{step}`"));
        }
        Ok(serde_json::json!({ "kept_stale": step }))
    }

    /// The saved loops and templates that match `query` (PRO-9).
    async fn list_library(
        &mut self,
        query: &str,
    ) -> Result<Vec<sven_bootstrap::loop_tool::LibraryEntry>, String> {
        use sven_bootstrap::loop_tool::LoopLibrary;
        self.loop_library()?.list(query).await
    }

    async fn held_plan(&mut self) -> Option<Held> {
        let revision = self.loops_mut().revision()?;
        let mut held = held_of(&revision);
        held.run_active = self.loops_mut().active();
        if let (true, Some(journal), Some(run)) =
            (held.run_active, self.journal().await, &self.loops().run)
        {
            let plan = run.harness().plan().clone();
            let id = run.id().to_string();
            let started = tokio::task::spawn_blocking(move || {
                let entries = journal.entries().unwrap_or_default();
                let carried = super::revise::edit::carried_into(&entries, &id);
                super::revise::edit::started_tasks(&plan, &entries, &id, &carried)
                    .into_keys()
                    .collect()
            })
            .await
            .unwrap_or_default();
            held.started = started;
        }
        Some(held)
    }

    /// `read` of the conversation's record as the interaction model folds it;
    /// `None` when the record cannot be read (never an empty record in its
    /// place).
    async fn snapshot_of<T: Send + 'static>(
        &mut self,
        read: impl for<'a> FnOnce(&'a sven_interaction::Snapshot) -> T + Send + 'static,
    ) -> Option<T> {
        let journal = self.journal().await?;
        tokio::task::spawn_blocking(move || {
            let entries = journal.entries().ok()?;
            let mut model = Model::main(Source::Record);
            model.apply_entries(&entries);
            Some(read(model.snapshot()))
        })
        .await
        .ok()
        .flatten()
    }

    /// Retries the step attempt `against` names (SL-SPEC-004 section 7.5):
    /// a new attempt with the history kept, as [`Self::rerun`] runs it. Only
    /// the step's latest attempt is retried, and only once it ended or rests
    /// Blocked, while the run has not ended (CMD-5); the reason of a refusal
    /// names what is current.
    async fn retry(&mut self, against: &LoopState) -> Result<(), String> {
        let (Some(step), Some(named)) = (against.step.as_deref(), against.attempt) else {
            return Err("the command does not name the step and attempt it retries".into());
        };
        let run = self
            .loops()
            .run
            .as_ref()
            .ok_or("this loop has no run to retry a step of")?;
        if run.status() == Status::Ended {
            return Err("the run has ended; run the step again with a new run".into());
        }
        let plan = run.harness().plan();
        if !plan.task_digests.contains_key(step) {
            return Err(format!("the loop has no step `{step}`"));
        }
        if plan.no_retry.contains(step) {
            return Err(format!(
                "step `{step}` has an effect outside the conversation (`effect: external`); \
                 it is run again only with the person's confirmation"
            ));
        }
        let of_task = |name: &str| name == step || plan.task_of(name) == Some(step);
        // The step the run rests Blocked at has its attempt open in the
        // journal, and waits for this decision.
        let blocked_here = run.blocked() && run.position().is_some_and(|(at, _)| of_task(&at));
        let (id, item) = (run.id().to_string(), against.item.clone());
        let journal = self
            .journal()
            .await
            .ok_or("this conversation has no journal")?;
        let run = self.loops().run.as_ref().ok_or("the run is gone")?;
        let plan = run.harness().plan();
        let of_task = |name: &str| name == step || plan.task_of(name) == Some(step);
        let latest = latest_attempt(
            &journal.entries().unwrap_or_default(),
            &id,
            of_task,
            item.as_deref(),
        )
        .ok_or_else(|| format!("step `{step}` has no attempt in this run"))?;
        if latest.number != named {
            return Err(format!(
                "attempt {named} of step `{step}` is not the latest: it is attempt {}",
                latest.number
            ));
        }
        if !latest.ended && !blocked_here {
            return Err(format!(
                "attempt {named} of step `{step}` has not ended: wait until it ends or rests Blocked"
            ));
        }
        self.rerun(step, item, false, false).await
    }
}

impl<T: Revising> Wiring for T {}

/// Where the latest attempt of a task's step stands in a run's journal.
#[derive(Debug, PartialEq, Eq)]
struct Attempt {
    number: u64,
    ended: bool,
}

/// The latest attempt of the step executions of the task `of_task` accepts
/// (and of `item`, when it repeats) in `run`: the one the journal started
/// last, and whether an attempt end follows it. A task lowers to several
/// steps; the last one started is where the task stands. An attempt no entry
/// numbers is the first one.
fn latest_attempt(
    entries: &[Entry],
    run: &str,
    of_task: impl Fn(&str) -> bool,
    item: Option<&str>,
) -> Option<Attempt> {
    let mut latest = None;
    for entry in entries {
        match &entry.body {
            Body::StepStarted {
                run: r,
                step,
                item: i,
                attempt,
                ..
            } if r == run && of_task(step) && i.as_deref() == item => {
                latest = Some(Attempt {
                    number: attempt.unwrap_or(1),
                    ended: false,
                });
            }
            Body::AttemptEnded {
                run: r,
                step,
                item: i,
                outcome,
                ..
            } if r == run
                && of_task(step)
                && i.as_deref() == item
                && matches!(
                    outcome,
                    AttemptOutcome::Completed | AttemptOutcome::Failed | AttemptOutcome::Skipped
                ) =>
            {
                if let Some(attempt) = latest.as_mut() {
                    attempt.ended = true;
                }
            }
            _ => {}
        }
    }
    latest
}
