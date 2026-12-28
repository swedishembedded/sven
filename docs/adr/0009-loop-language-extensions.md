<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements verifiable, declarative agent workflows for its
clients. If your team needs expertise in growing an agent workflow language
without growing a second engine then you can procure our services by sending
an email to info@swedishembedded.com.
-->

# ADR 0009: Loops extend the workflow language, not the engine

## Status

Accepted. Amends [ADR 0006](0006-v2-is-the-only-harness-language.md). Amended by
[ADR 0012](0012-loops-in-a-conversation.md). Each
construct is described in [Harnesses](../reference/harnesses.md), and task
goals also in [Goals](../guides/goals.md), from the commit that implements it.

## Context

A loop is a defined piece of work that is run many times (a harness document
with revisions and runs). Work that people now run as loops needs four things
the workflow language could not say:

1. An agent step that keeps working until an objective is met, as an
   interactive session does with `/goal`, with a person able to change the
   objective, clear it or decide that it is met.
2. A check that only a person can decide: a review of a plan before anything
   is changed, an approval of a release.
3. Work done by a trusted command rather than by a model: a build, a
   deployment script, a conversion, whose exit status says whether it
   worked.
4. Inputs and outputs that are published files, named by an identity that
   outlives the workspace they were made in.

Each could have been built beside the language: a goal runner around the
harness, an approval service that pauses runs, a script step type with its
own executor, a file service the host calls before and after a run. Each of
those would be a second place where a run's semantics live, which ADR 0004 and
ADR 0006 removed on purpose.

## Decision

The four are workflow constructs, lowered by the one compiler onto the one
machine, under the one permission plane.

1. **A task goal** (`goal:` on a task). The task's agent step carries the goal
   in its plan step. When its loop ends, the machine asks the goal policy
   that interactive goals already use (`sven_machines::machines::goal`:
   `after_turn`, `after_check`); the policy says check, continue or stop. A
   check is a named command gate, run by the gate tool like every gate. A
   goal the agent gives up on (blocked, out of turns, a check without a
   verdict) ends the task's attempt as failed through a lowered `fail` step,
   so `on_failure` and item failure apply as they do for a failed check. A
   person's change, clear or "met" is an input event of the run (the
   steering channel), recorded in the trace and the journal as the person's
   decision. A loop itself has no goal: a document with a top-level `goal` is
   refused.
2. **A person gate** (`gates: <name>: {person: {...}}`). A check like any
   other, lowered to a `person` step. The run rests in a state of its own
   (waiting for a person) with nothing in flight; the answer (accept, reject
   with findings, block) is an input event. Its typed result is read as
   `gates.<name>.*`, a rejection earns the task's repair turns as a failed
   check does, and a run checkpointed while it waits resumes waiting.
3. **A command task** (`command:` on a task). The task's work is a gate step
   whose result is the task's output instead of a verdict on someone else's
   work. It runs in the same tool, confined to the workspace, without a
   model. A failure is a failed check of the task, so repair and
   `on_failure` apply.
4. **An artifact value** (`type: artifact`). A value type, like `file`, whose
   value is `{id, digest}`. A host resolves an input to a local file through
   a resolver it is given and checks the digest before the run starts; an
   output written as a workspace path is returned with its digest. How a
   server resolves and stores artifacts is the resolver's business, not the
   language's.

Each construct is a `StepSpec` variant or a field of an existing one, checked
by the validator, described by the document schema, drawn by the plan view
and covered by the plan digest. No construct widens what a run may do: a
command task and a goal check need `ExecuteShell` like a command gate, the
goal's report tool is answered by the machine and never becomes an effect,
and a person's answer can only decide the gate it names.

The `tool` step and `parallel` stay removed (ADR 0006). A command task is not
a `tool` step: it runs a command the document names, through the gate tool,
never a tool the model could also call, and never arbitrary code inside the
engine. Concurrency is not added here; concurrent `for_each` comes later and
must fit the run and journal model unchanged.

## Consequences

- Plans gain two primitives (`person`, and the goal of an `agent` step) and
  a run state (`WaitingForPerson`). Plan digests of documents that use none
  of the constructs are unchanged.
- The goal policy gains one transition, a person marking the goal met
  (`mark_met`), which completes it unverified. The formal models of the
  policy (`formal/tla/Goal.tla`, `formal/lean/Sven/Goal.lean`) carry it.
- A host that runs loops shows a person's gate and passes the answer back;
  one that does not leaves the run waiting, which a checkpoint keeps.
- Artifact resolution through a server is a resolver implementation, added
  without a change to the language or the plan.

## Amendment 1 (2026-12-24): outside effects

SL-SPEC-002 RUN-6 asks that an interrupted operation with an effect outside
the machine is never repeated until a person decides. The language says which
work has such an effect, on the task: `effect: external`. It is a field of the
task like `retry: never`, which already meant "has effects outside the run"
and stays accepted as its earlier spelling; both put the task in the plan's
`no_retry`, so they compile to the same plan digest. The effect is declared
per task rather than per tool call: a command task's command and an agent
task's tool calls are the task's work, and the task is the unit a person can
see, redo or skip.

What changes is what a resume does with such a task interrupted after it
acted. Before, `Harness::resume` refused the checkpoint and left the host to
find out what happened. Now the resumed run marks the task uncertain and
waits for a person in the person-gate state (nothing in flight, so it
checkpoints and resumes waiting), and a decision - `done`, `redo` or `skip` -
is an input event of the run (`harness.resolve`), recorded with who made it.
A continuation of a superseded run carries an uncertain task as uncertain.
No construct widens what a run may do: a decision can only settle the
uncertain task the run waits on.

