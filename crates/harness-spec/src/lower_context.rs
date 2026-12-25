// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What lowering knows while it works: the document, the declared inputs, the
//! tasks with structured output and the command gates, and how to turn a
//! gate or a check of the document into one the check lowering can emit.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::BTreeSet;

use crate::error::HarnessError;
use crate::gate_command::GateCommand;
use crate::gate_steps::split_metric;
use crate::lower_checks::{CommandRun, Kind, Resolved};
use crate::rewrite::{rewrite_text, Scope};
use crate::steps::DEFAULT_GATE_TIMEOUT_SECS;
use crate::workflow::{Check, CommandGate, GateDef, TaskSpec, WorkflowSpec};

pub(super) struct Context<'a> {
    pub(super) w: &'a WorkflowSpec,
    pub(super) inputs: Option<BTreeSet<String>>,
    /// Tasks with a `schema`, whose output fields templates can read.
    pub(super) structured: Vec<String>,
    /// Command and person gates, whose latest result templates can read.
    pub(super) command_gates: Vec<String>,
    /// The authors of corrections, whose messages the accept gates read.
    pub(super) authors: Vec<String>,
    /// The tasks that run an imported workflow, with the outputs it returns.
    pub(super) imported: std::collections::BTreeMap<String, Vec<String>>,
    /// The names of the tasks that run, in order (a loop's `do:` body stands
    /// for the loop).
    pub(super) order: Vec<String>,
    /// The declared variables.
    pub(super) var_names: Vec<String>,
}

/// What a task's templates may read besides inputs and earlier outputs.
#[derive(Clone, Copy, Default)]
pub(super) struct LoopVars {
    /// `item`, `item_id` and `item_index`: inside a `for_each`.
    pub(super) item: bool,
    /// `iteration`: inside an `until`.
    pub(super) iteration: bool,
}

impl LoopVars {
    pub(super) fn of(task: &TaskSpec) -> Self {
        Self {
            item: task.for_each.is_some(),
            iteration: task.until.is_some(),
        }
    }
}

impl Context<'_> {
    /// The loop variables in scope for `task`: its own loop's, or those of
    /// the loop whose `do:` body holds it.
    pub(super) fn vars(&self, task: &TaskSpec) -> LoopVars {
        LoopVars::of(self.w.loop_of(task))
    }

    /// The tasks that have run before task `name` starts.
    pub(super) fn before(&self, name: &str) -> &[String] {
        let index = self.order.iter().position(|n| n == name).unwrap_or(0);
        &self.order[..index]
    }

    /// The tasks that have run once task `name` is done (itself included).
    pub(super) fn through(&self, name: &str) -> &[String] {
        let index = self
            .order
            .iter()
            .position(|n| n == name)
            .map_or(0, |i| i + 1);
        &self.order[..index]
    }

    pub(super) fn scope<'s>(
        &'s self,
        place: String,
        tasks: &'s [String],
        vars: LoopVars,
    ) -> Scope<'s> {
        Scope::new(place, self.inputs.as_ref(), tasks)
            .in_loop(vars.item, vars.iteration)
            .with_structured(&self.structured)
            .with_gates(&self.command_gates)
            .with_imported(&self.imported)
            .with_vars(&self.var_names)
    }

    pub(super) fn command_run(
        &self,
        name: &str,
        gate: &CommandGate,
        vars: LoopVars,
        tasks: &[String],
    ) -> Result<CommandRun, HarnessError> {
        // Arguments read what has run by now, as standard input does: a check
        // can be told why the agent stopped (`--stopped {{ tasks.work.stop }}`).
        let scope = self.scope(format!("gate `{name}`"), tasks, vars);
        Ok(CommandRun {
            steps: gate
                .commands()
                .into_iter()
                .map(|step| {
                    Ok(GateCommand {
                        name: step.name,
                        argv: step
                            .argv
                            .iter()
                            .map(|arg| rewrite_text(arg, &scope))
                            .collect::<Result<_, HarnessError>>()?,
                    })
                })
                .collect::<Result<_, HarnessError>>()?,
            env: gate
                .env
                .iter()
                .map(|(var, value)| {
                    let place = format!("gate `{name}`: env {var}");
                    Ok((
                        var.clone(),
                        rewrite_text(value, &self.scope(place, tasks, vars))?,
                    ))
                })
                .collect::<Result<_, HarnessError>>()?,
            timeout: gate.timeout.unwrap_or(DEFAULT_GATE_TIMEOUT_SECS),
            cwd: gate.cwd.clone(),
            cwd_input: gate.cwd_input.clone(),
            output_bytes: gate.output_bytes,
            stdin: gate
                .stdin
                .as_deref()
                .map(|text| {
                    rewrite_text(
                        text,
                        &self.scope(format!("gate `{name}`: stdin"), tasks, vars),
                    )
                })
                .transpose()?,
            capture: gate.capture.clone(),
            store_as: format!("gate_{name}"),
        })
    }

    pub(super) fn gate(
        &self,
        name: &str,
        vars: LoopVars,
        tasks: &[String],
    ) -> Result<Resolved, HarnessError> {
        let kind = match self.w.gates.get(name) {
            Some(GateDef::Command(c)) => Kind::Command(self.command_run(name, c, vars, tasks)?),
            Some(GateDef::Person(p)) => {
                let scope = self.scope(format!("gate `{name}`"), tasks, vars);
                Kind::Person {
                    instructions: rewrite_text(&p.person.instructions, &scope)?,
                    evidence: p
                        .person
                        .evidence
                        .iter()
                        .map(|e| rewrite_text(e, &scope))
                        .collect::<Result<_, _>>()?,
                    role: p.person.role.clone(),
                    subject: p
                        .person
                        .subject
                        .as_ref()
                        .map(|subject| -> Result<_, HarnessError> {
                            use crate::person_gate::SubjectSpec;
                            let of = rewrite_text(subject.parts().1, &scope)?;
                            Ok(match subject {
                                SubjectSpec::Changes(_) => SubjectSpec::Changes(of),
                                SubjectSpec::Artifact(_) => SubjectSpec::Artifact(of),
                                SubjectSpec::Item(_) => SubjectSpec::Item(of),
                            })
                        })
                        .transpose()?,
                    store_as: format!("gate_{name}"),
                }
            }
            Some(GateDef::Artifact(a)) => Kind::File {
                path: a.artifact.clone(),
                min_bytes: a.min_bytes,
                sha256: a.sha256.clone(),
            },
            None => {
                return Err(HarnessError::Invalid(format!(
                    "internal: gate `{name}` vanished"
                )))
            }
        };
        Ok(Resolved {
            label: name.to_string(),
            required: true,
            kind,
        })
    }

    pub(super) fn metric(
        &self,
        reference: &str,
        threshold: crate::workflow::Threshold,
        vars: LoopVars,
        tasks: &[String],
    ) -> Result<Resolved, HarnessError> {
        let (gate, metric) = split_metric(reference)
            .ok_or_else(|| HarnessError::Invalid(format!("internal: bad metric `{reference}`")))?;
        let Some(GateDef::Command(command)) = self.w.gates.get(gate) else {
            return Err(HarnessError::Invalid(format!(
                "internal: metric `{reference}` has no command gate"
            )));
        };
        let decl = command.metrics.get(metric).ok_or_else(|| {
            HarnessError::Invalid(format!("internal: metric `{reference}` is undeclared"))
        })?;
        // A metric is only trusted from a run of its command that happened
        // for this check: a number left by an earlier run is not evidence.
        Ok(Resolved {
            label: reference.to_string(),
            required: true,
            kind: Kind::Metric {
                run: Some(self.command_run(gate, command, vars, tasks)?),
                file: decl.file.clone(),
                pointer: decl.pointer.clone(),
                threshold,
            },
        })
    }

    pub(super) fn task_checks(
        &self,
        task: &TaskSpec,
        tasks: &[String],
    ) -> Result<Vec<Resolved>, HarnessError> {
        let vars = self.vars(task);
        let scope = self.scope(format!("task `{}`: files", task.name), &self.order, vars);
        let file = |path: &str| rewrite_text(path, &scope);
        let mut checks: Vec<Resolved> = Vec::new();
        for path in &task.outputs {
            checks.push(Resolved {
                label: plain(path),
                required: true,
                kind: Kind::File {
                    path: file(path)?,
                    min_bytes: None,
                    sha256: None,
                },
            });
        }
        for check in &task.verify {
            checks.push(match check {
                Check::Gate(name) => self.gate(name, vars, tasks)?,
                Check::Soft(name) => Resolved {
                    required: false,
                    ..self.gate(name, vars, tasks)?
                },
                Check::Artifact(a) => Resolved {
                    label: plain(&a.artifact),
                    required: true,
                    kind: Kind::File {
                        path: file(&a.artifact)?,
                        min_bytes: a.min_bytes,
                        sha256: a.sha256.clone(),
                    },
                },
                Check::Metric(m) => self.metric(&m.metric, m.threshold, vars, tasks)?,
            });
        }
        Ok(checks)
    }
}

/// A path as it is named in messages: a template's holes become `(...)`, so
/// that the name can be written into a message template without being read as
/// holes again.
pub(super) fn plain(path: &str) -> String {
    path.replace("{{", "(").replace("}}", ")")
}
