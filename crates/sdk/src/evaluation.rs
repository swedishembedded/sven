// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for measuring what a model can do
// as it is trained, for its clients. If your team needs expertise in
// capability evaluation of agent models then you can procure our services by
// sending an email to info@swedishembedded.com.
//! A fixed panel of verified tasks, evaluated against one model.
//!
//! An embedding application that trains a model evaluates each checkpoint on
//! the same tasks and compares the reports. A [`Panel`] is those tasks: each
//! a harness document and its inputs, whose own steps verify the outcome (a
//! `gate` runs a command; the model's claim decides nothing). The panel's
//! [`digest`](Panel::digest) names exactly what was asked, so two reports
//! with the same digest are comparable. [`Engine::evaluate`] runs every task
//! on the engine's model, one after another, and returns one
//! [`TaskEvaluation`] per task in panel order: a task that failed, was
//! stopped by a bound, or could not even start is reported as such, never
//! dropped and never counted as passed. Each evaluation carries the run's
//! trajectory, whose requests name the model that answered them.
//!
//! The panel owns no scheduler, checkpoint store or training loop: which
//! checkpoint an engine talks to is the application's choice, made when it
//! builds the engine.

use std::collections::BTreeSet;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{CallError, Engine, RunOptions};

/// One task of a panel: a harness document and the inputs it runs with.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelTask {
    /// Names the task within its panel; unique there.
    pub id: String,
    /// The harness document (YAML) that does the task and verifies it.
    pub document: String,
    /// The inputs the harness runs with.
    pub inputs: Value,
}

/// A fixed list of tasks, evaluated the same way against every model.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    tasks: Vec<PanelTask>,
    digest: String,
}

impl Panel {
    /// A panel of `tasks`, in the order they are evaluated.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the panel is empty, two tasks share
    /// an id, or a task's document does not compile: a panel is checked
    /// before any model is asked anything.
    pub fn new(tasks: Vec<PanelTask>) -> Result<Self, CallError> {
        if tasks.is_empty() {
            return Err(CallError::Precondition("a panel needs a task".into()));
        }
        let mut ids = BTreeSet::new();
        let mut hasher = Sha256::new();
        for task in &tasks {
            if !ids.insert(task.id.as_str()) {
                return Err(CallError::Precondition(format!(
                    "two panel tasks are named `{}`",
                    task.id
                )));
            }
            let plan = crate::compile_harness(&task.document)
                .map_err(|e| CallError::Precondition(format!("panel task `{}`: {e}", task.id)))?;
            for part in [
                task.id.as_str(),
                plan.digest.as_str(),
                &task.inputs.to_string(),
            ] {
                hasher.update((part.len() as u64).to_le_bytes());
                hasher.update(part.as_bytes());
            }
        }
        Ok(Self {
            tasks,
            digest: format!("sha256:{:x}", hasher.finalize()),
        })
    }

    /// The tasks, in evaluation order.
    #[must_use]
    pub fn tasks(&self) -> &[PanelTask] {
        &self.tasks
    }

    /// Names what the panel asks: each task's id, its plan's digest and its
    /// inputs, in order. Reports with the same digest evaluated the same
    /// tasks.
    #[must_use]
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

/// How one task of a panel came out.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskVerdict {
    /// The harness reached its own `return`: its verification passed.
    Passed(Value),
    /// The harness reached its own `fail`, or was cancelled: `code` and
    /// `message` are what it reported.
    Failed {
        /// The failure code the plan declared.
        code: String,
        /// What the failure means.
        message: String,
    },
    /// A bound (deadline, output budget) stopped the run before a verdict.
    Stopped,
    /// The task could not run: its harness did not load, its inputs were
    /// refused, or the run errored. Counted as not passed.
    Error(String),
}

impl TaskVerdict {
    /// Whether the task passed its own verification.
    #[must_use]
    pub fn passed(&self) -> bool {
        matches!(self, Self::Passed(_))
    }
}

/// One task's evaluation.
#[derive(Debug, Clone)]
pub struct TaskEvaluation {
    /// The task's id.
    pub task: String,
    /// How it came out.
    pub verdict: TaskVerdict,
    /// What the run did, when it ran: every request names the model that
    /// answered it.
    pub trajectory: Option<atif::Trajectory>,
}

/// A panel evaluated against one engine's model.
#[derive(Debug, Clone)]
pub struct PanelReport {
    /// The panel's digest.
    pub panel: String,
    /// One evaluation per task, in panel order.
    pub tasks: Vec<TaskEvaluation>,
}

impl PanelReport {
    /// How many tasks passed their own verification.
    #[must_use]
    pub fn passed(&self) -> usize {
        self.tasks.iter().filter(|t| t.verdict.passed()).count()
    }
}

impl Engine {
    /// Evaluates every task of `panel` on this engine's model, one after
    /// another, each run under `bounds()` (a fresh set per run, so a deadline
    /// is per task). See the [module documentation](self).
    pub async fn evaluate(&self, panel: &Panel, bounds: impl Fn() -> RunOptions) -> PanelReport {
        let mut tasks = Vec::with_capacity(panel.tasks.len());
        for task in &panel.tasks {
            tasks.push(self.evaluate_task(task, bounds()).await);
        }
        PanelReport {
            panel: panel.digest.clone(),
            tasks,
        }
    }

    async fn evaluate_task(&self, task: &PanelTask, bounds: RunOptions) -> TaskEvaluation {
        let error = |detail: String| TaskEvaluation {
            task: task.id.clone(),
            verdict: TaskVerdict::Error(detail),
            trajectory: None,
        };
        let harness = match self.harness_for_document(&task.document) {
            Ok(harness) => harness,
            Err(e) => return error(e.to_string()),
        };
        let mut run = match harness.start(task.inputs.clone()) {
            Ok(run) => run,
            Err(e) => return error(e.to_string()),
        };
        let outcome = run.execute(bounds).await;
        let trajectory = run.trajectory();
        let verdict = match outcome {
            Err(e) => TaskVerdict::Error(e.to_string()),
            Ok(outcome) => match outcome.result {
                Some(Ok(value)) => TaskVerdict::Passed(value),
                Some(Err(failure)) => TaskVerdict::Failed {
                    code: failure.code,
                    message: failure.message,
                },
                None => TaskVerdict::Stopped,
            },
        };
        TaskEvaluation {
            task: task.id.clone(),
            verdict,
            trajectory,
        }
    }
}
