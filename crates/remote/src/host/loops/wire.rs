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
//! start, a person's `fill`, and `rerun` of a step.

use std::collections::BTreeMap;

use sven_journal::{Body, Journal};

use super::super::loop_run::Status;
use super::super::SessionActor;

impl SessionActor {
    /// The inputs of a start: the values given to the plan before it, under
    /// the ones the start names.
    pub(super) async fn start_inputs(&mut self, named: serde_json::Value) -> serde_json::Value {
        let mut inputs = self.prefilled().await;
        if let Some(named) = named.as_object() {
            inputs.extend(named.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        serde_json::Value::Object(inputs.into_iter().collect())
    }

    /// The values of the plan's inputs set before a start, in the order the
    /// journal filed them (a later one replaces an earlier one).
    pub(in crate::host) async fn prefilled(&mut self) -> BTreeMap<String, serde_json::Value> {
        if self.loops.prefills.is_none() {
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
            self.loops.prefills = Some(filed);
        }
        self.loops.prefills.clone().unwrap_or_default()
    }
}

impl SessionActor {
    /// A person's value for a field of the plan before its start (FLD-3,
    /// FLD-7), checked against the field's declaration and filed with its
    /// source.
    pub(super) async fn fill_field(
        &mut self,
        field: String,
        value: serde_json::Value,
        source: sven_vocab::loop_plan::ValueSource,
        journal: &Journal,
    ) -> Result<(), String> {
        if self.loops.active() {
            return Err(
                "a run drives this loop: its variables are filled by the model in its turns; \
                 change the plan, or pause and edit it"
                    .into(),
            );
        }
        let held = self
            .loops
            .revision()
            .ok_or("this conversation holds no loop")?;
        let plan = held.bundle.compile().map_err(|e| e.to_string())?.plan;
        let fill = sven_harness_runtime::fill_for_plan(
            &plan,
            &serde_json::json!({"name": field, "value": value}),
        )?;
        let mut cache = self.prefilled().await;
        cache.insert(fill.name.clone(), fill.value.clone());
        self.loops.set_prefills(cache);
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
            Ok(Ok(_)) => Ok(()),
            _ => Err("the value was not journaled".into()),
        }
    }

    /// Runs a step again as a new attempt (RER-1 to RER-3, RER-6): the run
    /// that rests (Blocked, Paused or ended) is continued by a run that
    /// carries every step it completed except the step, and, with
    /// `with_stale`, the steps that read what it makes. The earlier attempts
    /// stay in the record.
    pub(super) async fn rerun(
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
            .loops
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
                self.loops.pending_redo = Some(redo);
                run.supersede();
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
                if left.is_none() {
                    return Err("the run kept no state to continue from".into());
                }
                if run.status() == Status::Paused {
                    run.cancel().await;
                }
                self.loops.pending_redo = Some(redo);
                self.continue_run(from, previous, left).await;
                Ok(())
            }
        }
    }
}

impl SessionActor {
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
    pub(super) async fn save_plan(
        &mut self,
        request: &sven_bootstrap::loop_tool::SaveRequest,
    ) -> Result<String, String> {
        let held = self
            .held_plan()
            .await
            .ok_or("this conversation holds no plan to save")?;
        let fills = if request.template {
            self.snapshot_of(sven_interaction::fill_values)
                .await
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let library = self.loop_library()?;
        let saved =
            sven_bootstrap::loop_tool::save_plan(&library, &held, &fills, request).await?;
        if !saved.template {
            self.mark_saved(&saved.name, sven_vocab::loop_plan::ChangedBy::Person)
                .await?;
        }
        Ok(saved.kept)
    }

    /// "Leave it" (RER-2): the stale mark of `step` goes. The answer is what
    /// the journal records of the accepted command; the pane reads it from
    /// there.
    pub(super) fn keep_stale(&self, step: &str) -> Result<serde_json::Value, String> {
        let held = self
            .loops
            .revision()
            .ok_or("this conversation holds no loop")?;
        let plan = held.bundle.compile().map_err(|e| e.to_string())?.plan;
        if !plan.task_digests.contains_key(step) {
            return Err(format!("the loop has no step `{step}`"));
        }
        Ok(serde_json::json!({ "kept_stale": step }))
    }

    /// The saved loops and templates that match `query` (PRO-9).
    pub(super) async fn list_library(
        &self,
        query: &str,
    ) -> Result<Vec<sven_bootstrap::loop_tool::LibraryEntry>, String> {
        use sven_bootstrap::loop_tool::LoopLibrary;
        self.loop_library()?.list(query).await
    }
}
