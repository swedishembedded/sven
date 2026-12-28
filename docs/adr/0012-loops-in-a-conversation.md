<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements verifiable, declarative agent workflows for its
clients. If your team needs expertise in letting a person and an agent work
through a long procedure together, with a check at each step, then you can
procure our services by sending an email to info@swedishembedded.com.
-->

# ADR 0012: A loop can drive the conversation: `context`, Blocked and `rerun`

## Status

Accepted. Amends [ADR 0006](0006-v2-is-the-only-harness-language.md) and
[ADR 0009](0009-loop-language-extensions.md). The formal model of the
protocol is `formal/tla/LoopDriver.tla`; the policy's parameter is proved in
`formal/lean/Sven/Goal.lean`. Each construct is described in
[Harnesses](../reference/harnesses.md) from the commit that implements it.

## Context

ADR 0005 and ADR 0006 made every task of a workflow run on an agent of its own,
in a conversation of its own, and ADR 0009 added goals, gates and command
tasks on the same machine. That serves a job that runs without a person. It
does not serve a person who works with an agent in one conversation and wants
the agent to follow a plan:

- The conversation's agent is a bystander. The steps run beside it, so it
  does not see their work, and what the person says in the conversation does
  not reach them.
- A run that cannot go on ends as failed. At file 17 of 40 the person loses
  their place and must start a second run.
- A step that completed cannot be run again. The only repair is a new run.

A second engine for this (a list of goals beside the harness) would need its
own plan format, for-each, command steps, checks, checkpoints and edits, each
of which exists in this engine. ADR 0004 and ADR 0006 removed such a second
place on purpose.

## Decision

Three additions to the language and the engine. None is a second engine.

1. **`context`.** An `agent` block and a task take `context: conversation`
   or `context: own`.
   - `own` is today's behaviour and the default of a document that does not
     say. No existing document changes meaning, and its plan digest does not
     change.
   - A message task with `context: conversation` takes its turns on the agent
     of the thread that the run was started on, as the next turns of that
     thread. In a `for_each`, the items share that thread.
   - A command task has no context. It runs through the gate tool under the
     session's permissions and confinement.
   - With no session (`sven harness run`), `conversation` means the one
     conversation that the run makes and that all such steps share, which is
     what `conversation: <name>` does today.
   - The engine takes the turns of a `conversation` step from a **turn
     executor** that the host provides: it gives a prompt to the session,
     waits for the end of the turn and returns the last answer and how the
     turn stopped. The walk of the harness machine does not change.
2. **Blocked.** A run whose driver thread is a conversation rests when it
   cannot go on, and a person decides. These make the step and the run
   Blocked, and do not end the run as failed: spent repairs, a stop of the
   goal policy, a field without a value after its reminders, a person's
   "block" at a person gate, a task whose outside effect is uncertain, and a
   turn that failed for a reason outside the step. Blocked has no time limit.
   A person alone leaves it: try again (a new attempt), mark done, or skip,
   which are the three decisions of `resolve` that exist. The context of the
   driver thread decides the rule, so there is no "attended" flag: a run that
   no conversation's agent drives keeps today's rule and fails.
   - The goal policy gets one parameter, `blocked_after`: how many turns in
     sequence with the same blocker stop the goal. The session's goal keeps
     3. A message step of a loop in a conversation has 1, so one explicit
     `blocked` report blocks the step at once. The policy's other stops
     (three turns with no action, the turn budget) do not change.
3. **`rerun`.** A person can ask for a completed, skipped or blocked step to
   run again. It is a new attempt, and every earlier attempt stays in the
   record. Later completed steps that read the step's output or a variable it
   writes are marked **stale** from the plan view's bindings, and the machine
   does not run them by itself. A step with an outside effect
   (`effect: external`) does not run again without a confirmation that names
   the effect. After a run has ended, a rerun starts a run that continues the
   ended one, with the continuation that exists.

Two rules go with them, because the conversation's agent now acts on the
loop's prompts:

- A prompt that the loop writes into the thread is a journal message with the
  role `host` and an `origin` that names the run, the step, the attempt and
  the kind of prompt. It carries no authority of a person. The turn that it
  starts has the turn origin `Loop`, which is refused the person-only tools
  as a notice's turn is, and refused the loop calls that start, resume,
  cancel or unblock a loop and that change a protected step. The refusal is
  made by the machine when the model proposes the call, not by a tool or a
  prompt.
- A thread has at most one driver at a time: a loop, or the session's goal.

## The model layer's two facts

A served model has two more facts beside "calls tools": **strict tool
schemas** (yes, no, not reported) and **structured output** (`schema`, `json`,
`none`, not reported). Not reported is kept apart from no in the data; a tool
is sent without `strict` for both. They come, in this order, from the
person's configuration (`strict_tools`, `structured_output`), from the server's
model list, and from the driver's own documents (the driver registry). The
list is read as follows: a `supported_parameters` or `capabilities` entry
`strict_tools` is yes for strict tool schemas (no server is known to report it
today; this is the name that a service which knows it states); `structured_outputs`
is `schema`; `response_format` alone is `json`; a `supported_parameters` list
that names neither is `none`. The model layer applies the facts in one place
before a request is sent, and no driver names a service to do it.

## How the engine takes a conversation's turns

The harness run has a kernel session of its own, and the conversation has
another: the run cannot take a turn "on the agent of the thread" by calling a
model itself. The seam is the turn executor of SCX-7, built as follows.

- A `conversation` step emits `CallLlm` on the thread `conversation`
  (`CONVERSATION_THREAD`). The request carries a `loop_turn`: the task, the
  item, the attempt, which prompt of the attempt and of which kind (`step`,
  `confirm`, `repair`, `fill`, `resume`, `continue`). The run's turn executor
  does not ask a model for it: it hands the request to the
  `ConversationTurns` its host gave the run (`sven-executors`), and posts
  what comes back as the internal signal `harness.loop.turn`. The machine's
  walk is the same as for any model turn.
- The host writes the prompt into the conversation as a notice from the loop
  (`Notice::loop_prompt`, turn origin `Loop`). A prompt that asks a
  constrained answer carries its schema (`Notice::answer_schema`), and the
  reactive agent asks that turn under it; the served model's facts decide the
  level (`ModelFacts::apply_parts`, in the turn executor). A schema the strict
  subset cannot express is asked at the level `json` (FIL-5).
- What the model said it did comes from the calls of one tool in the
  conversation's session: `loop` with the actions `report` and `fill`
  (`LoopDesk`, in `sven-harness-runtime`). The desk validates a call with the
  checks the machine applies again when it reads the turn's end, and answers
  the model in the same call; the machine decides from the accepted calls, not
  from the text. The two actions exercise `ReadFile`, the capability that
  starts nothing, so a state that may not start children still lets a step be
  reported on. The tool's full surface is the loop tool's own work package.
- A person's message goes before the loop's next prompt (STR-2) by one rule,
  `loop_calls::prompt_is_due`, which the SDK agent (`PersonFirst`) and the
  host (its held notices are told after the person's queued messages) follow.
- Two states are added to the machine: `Blocked` and `Paused`. A person's
  decision leaves `Blocked` through the `resolve` signal that exists. Pause
  lets a conversation turn in flight end (the run asks the machine to rest at
  its next boundary instead of cutting the turn), and resume sends a `resume`
  prompt; a command in flight is cut and runs again from its start.
- The verdict and the fill follow section 32 of the specification: a valid
  `report` call settles a step; a working turn without one is followed by
  exactly one verdict turn, asked again at most two times, then the step is
  Blocked with "the model gave no valid verdict"; a required field still empty
  earns one fill turn.

## Consequences

- The workflow schema gains `context`, and the plan view the stale mark and
  the Blocked state. A document without `context` compiles to the same plan.
- A step with `context: own` can write its turns to a thread of its own in
  the conversation's journal, as a sub-agent does, so a record holds each turn
  once.
- The goal policy's Lean proof and the model of the protocol around it are
  stated for every value of the parameter from 1.
- The interaction model gives every surface one description of a loop, so no
  surface derives a step's state itself.
- Removed or changed behaviour is not in this record. This record only adds.
