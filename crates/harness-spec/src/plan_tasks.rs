// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The authored tasks of a compiled plan as units of the walk: where the walk
//! enters a task, where it leaves it, and which tasks run inside a loop.
//!
//! A task lowers to many steps (its `when`, work, checks, repairs,
//! publication); the source map names each step's task. A task is entered
//! at the one step of it that a step of another task (or the plan's entry)
//! leads to, and left at the one step outside it that its steps lead to.
//! Failure steps end the run and lead nowhere, so a task normally has one
//! way in and one way out; a task whose graph has more is answered with
//! `None` and is never skipped or carried, only run. A loop task is left at
//! its loop's `then`, and its body tasks belong to the loop.
//!
//! The runtime uses this to skip a task a continuation carries, to stop a run
//! between tasks, and to settle a task a person resolved.
//!
//! Swedish Embedded AB implements solutions for continuing long agent work
//! after its definition changed for its clients. If your team needs expertise
//! in resumable, verifiable agent workflows then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::BTreeSet;

use crate::plan::{HarnessPlan, PlanPrimitive};

impl HarnessPlan {
    /// The task `step` belongs to, if any.
    #[must_use]
    pub fn task_of(&self, step: &str) -> Option<&str> {
        self.source_map.get(step)?.task.as_deref()
    }

    /// The steps of `task`.
    fn steps_of<'a>(&'a self, task: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.steps
            .keys()
            .map(String::as_str)
            .filter(move |step| self.task_of(step) == Some(task))
    }

    /// The step the walk enters `task` at: the one step of it that the plan's
    /// entry is or that a step of another task leads to.
    #[must_use]
    pub fn task_entry(&self, task: &str) -> Option<&str> {
        let ours: BTreeSet<&str> = self.steps_of(task).collect();
        let mut entries: BTreeSet<&str> = BTreeSet::new();
        if ours.contains(self.entry.as_str()) {
            entries.insert(self.entry.as_str());
        }
        for (id, step) in &self.steps {
            if ours.contains(id.as_str()) {
                continue;
            }
            for edge in step.primitive.edges() {
                if ours.contains(edge.to) {
                    entries.insert(edge.to);
                }
            }
        }
        single(entries)
    }

    /// The step the walk goes on at once `task` is done: for a loop task its
    /// loop's `then`, else the one step outside the task its steps lead to.
    #[must_use]
    pub fn task_exit(&self, task: &str) -> Option<&str> {
        let ours: BTreeSet<&str> = self.steps_of(task).collect();
        for id in &ours {
            if let Some(PlanPrimitive::Iterate { then, .. }) =
                self.steps.get(*id).map(|s| &s.primitive)
            {
                return Some(then.as_str());
            }
        }
        let exits: BTreeSet<&str> = ours
            .iter()
            .filter_map(|id| self.steps.get(*id))
            .flat_map(|step| step.primitive.edges())
            .map(|edge| edge.to)
            .filter(|to| !ours.contains(to))
            .collect();
        single(exits)
    }

    /// The tasks that run inside a loop or are one: each `iterate` step's
    /// task and every task its body reaches before the walk comes back to it.
    #[must_use]
    pub fn loop_tasks(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        for (id, step) in &self.steps {
            let PlanPrimitive::Iterate { body, .. } = &step.primitive else {
                continue;
            };
            out.extend(self.task_of(id));
            let mut seen: BTreeSet<&str> = BTreeSet::from([id.as_str()]);
            let mut todo = vec![body.as_str()];
            while let Some(at) = todo.pop() {
                if !seen.insert(at) {
                    continue;
                }
                out.extend(self.task_of(at));
                if let Some(next) = self.steps.get(at) {
                    todo.extend(next.primitive.edges().into_iter().map(|e| e.to));
                }
            }
        }
        out
    }

    /// Whether the walk standing at `step` is between tasks: the step is not
    /// a task's, or it is where a task outside any loop is entered.
    #[must_use]
    pub fn between_tasks(&self, step: &str) -> bool {
        match self.task_of(step) {
            None => true,
            Some(task) => !self.loop_tasks().contains(task) && self.task_entry(task) == Some(step),
        }
    }
}

fn single(set: BTreeSet<&str>) -> Option<&str> {
    let mut items = set.into_iter();
    match (items.next(), items.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}
