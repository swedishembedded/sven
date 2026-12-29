<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Programmable harnesses

A harness is an agent workflow in YAML that compiles through the HSM kernel.
This page is the reference: the language, the runtime states, the
authorization model, checkpoints, recordings, trajectories and the SDK API.
For the commands see [Harnesses](../guides/harnesses.md).

| Crate | Tier | Role |
|-------|------|------|
| `sven-harness-spec` | foundation | the workflow document, typed AST, lowering to the step specification, validator, compiler to a content-hashed `HarnessPlan`, JSON Schema |
| `sven-harness-runtime` | machines | `HarnessMachine`: the plan interpreted as a kernel `Machine` |
| `sven-sdk` | sdk | `Engine::load_harness`, `Harness`, `HarnessRun`, recording and replay |

## The language

A harness document describes *what a job is* instead of *which steps run*:
tasks, the trusted gates that decide whether each one succeeded, how failures
are repaired, and what counts as success. It is decoded by a strict parser (an
unknown key is an error at every level, named in the message; the JSON Schema
forbids them too), checked in the author's terms, and lowered into a step
specification; that specification goes through a validator and a compiler to a
content-hashed plan, and the machine runs the plan. Every tool that reads a
plan, a checkpoint, a recording or a trace therefore works on any document.
The version is read from the raw document before anything is deserialized:
`api_version` is required and `"2"` is the only value. `"1"` (the earlier
step-map language) is refused with an error that says so; a document is
never retried as another version. The machine-readable form is `sven harness
schema` (`crates/harness-spec/schema/harness-document.schema.json`,
`DOCUMENT_SCHEMA`).

| Key | |
|-----|---|
| `api_version` | required, `"2"` |
| `name`, `description` | `name` is lowercase letters, digits, `-`, `_`; no `__`; at most 48 characters |
| `inputs` | typed per-run inputs (`name: type` or `{type, description, required, default, schema}`, type `string`, `number`, `boolean`, `json`, `file` or `artifact`); templates read `{{ inputs.<name> }}` and an undeclared one is an error. Every input is required unless it has a `default` (the value it takes when a run leaves it out, checked against its type at compile time) or says `required: false` (it is then `null`); `required: true` with a `default` is refused. A `json` input may name a JSON Schema (`schema`) its value must satisfy; a run whose inputs miss a required one, have the wrong type or fail a schema is refused before anything starts. A `file` input is a workspace-relative path (no `..`, not absolute) to a file that must exist in the run's workspace before the run starts; templates read the path |
| `outputs` | `name: {type, value, description, schema}`; the value is a template over inputs and task outputs; a `json` output's `schema` is checked when the run returns, and a returned value that does not satisfy it fails the run with `invalid_output`; without `outputs` the run returns `{"status": "completed"}` |
| `agent` | `profile` (`none`, `coding` or `compact`; `compact` is the host's [compact run profile](../guides/run-profiles.md)), `instructions` (prepended to every task prompt), `system` (the model's system message for the agent's conversation, a template over inputs; or a list of `{when, text}` variants, see below), `tools` (an allowlist for every task, also enforced on proposed calls), and `sampling`, `thinking`, `turn` defaults for every task |
| `execution` | `limits` (`model_turns` is required; `steps`, `tool_calls`, `delegate_depth` and `cost_usd` optional), `workspace: repository`, `resume: true`, `scratchpad` (the run's private directory, below) |
| `capabilities` | the exact grant; omitted, it is derived and shown in the plan |
| `gates` | named checks, below |
| `workflow` | the tasks, in order |
| `success` | `gates: [...]`, `metrics: {<gate>.<metric>: {gte: N}}` and `work_items: {all_completed: true}`, evaluated after the last task |

**Tasks.** `name` (the task's identity: generated step ids derive from it, so
they survive reordering and reformatting), `task` (the prompt, a template),
`conversation`, `do`, `tools`, `when` (a condition; the task is skipped when it does not hold),
`follow_ups` (further user turns in the same conversation, each with an optional
`when`), `outputs` (files the task must leave; each is checked to exist),
`verify` (checks that must pass, in order), `repair: {attempts, prompt, allowance}`,
`model_only`, `system`, `schema`, `sampling`, `thinking`, `turn`, and at most one
of the loops below.

**Context.** `context: own | conversation` on `agent` (for every task) and on
a task says where a message step's turns are taken. `own`, the default, is the
separate agent of the paragraph below. `conversation` takes the turns on the
agent of the thread the run was started on, as the next turns of that thread:
the prompt, the model's messages and its tool calls are entries of that thread,
and the items of a `for_each` share it. A command step has no context. A plan
with a `conversation` step is driven from a conversation: what cannot go on
(spent repairs, a field with no value, a turn that fails for a reason outside
the step) rests the run as Blocked and a person decides, where an `own` run
fails. A message step with no checks and no goal is decided by the model's
verdict against its `done` text (what is true when it is done; the prompt when
there is none). In a `conversation` task a field is filled with the loop's
`fill` call, so `vars` needs no `tools` list and no variable tools are offered;
a required field that is still empty earns one fill turn, not two reminders.
A document without `context` compiles to the plan, and the digest, it always
had.

**Roles and conversations.** Every task runs in a conversation of its own,
which `agent.system` (or the task's `system`) opens as a real system message;
its follow-ups, repair turns and corrections continue it. Inside a `for_each`
each item gets a new one (`<task>#<item_index>`), inside an `until` each pass
(`<task>#<iteration>`), so no agent reads another task's or another item's
history: what a task needs from an earlier one reaches it through templates
(`{{ tasks.audit.output }}`). `conversation: <name>` (a template) puts a task
in a named conversation instead; tasks that name the same one share it. `agent.system` may instead be a list of `{when, text}` entries: the
first whose `when` (a condition over inputs) holds is chosen when the run starts
and is both what the model is sent and the trajectory's system step, so one
document serves runs with different standing instructions. The last entry has no
`when` (it is the default; an entry without `when` before the end is rejected as
leaving the rest unreachable). A `model_only: true` task is a single model turn without tools, for a
planner or a supervisor, in a conversation of its own that `system` (a template
over inputs and earlier outputs) opens; its repair turns are model-only turns in
that conversation and its answer is `tasks.<name>.output`. With a `schema` (a
JSON Schema object) the answer must be JSON satisfying the schema's shape and
later templates read its fields, `{{ tasks.plan.output.goal }}`. An answer that
was cut off at the output limit or does not parse is not the end of the run: it
earns repair turns in the same conversation (`repair.attempts`, else 2; origin
`repair`), each naming the truncation or the parse error. When they are spent
the run fails with `output_truncated` or `invalid_answer`, or, inside a
`for_each` with `on_item_failure`, only the item does and the loop goes on.
A custom `repair.prompt` applies to failed checks only. Values substituted into a template
are data: braces or template syntax inside an input or an output are carried
verbatim and never expanded again.

**Decoding settings.** `sampling: {temperature, top_p, top_k, seed}`,
`thinking: {enabled, budget}` and `turn: {max_output_tokens,
first_response_timeout, deadline}` (seconds; `deadline` cuts a turn that is still
running after that long, whole, with an error naming the bound) on the `agent` set defaults and on a task
replace them field by field; repair turns decode like their task. Each is a
literal within its range or a single `{{ inputs.<name> }}` (a `seed` from an
input makes a rerun with the same inputs reproducible; no seed is ever
defaulted). The settings travel with each model request (`thinking.enabled` as
`chat_template_kwargs.enable_thinking` to servers that read it, never to the
`openai` driver), and the trajectory records, for every request, what it was sent
with under `extra.sven.decoding` of its step. A setting that does not resolve
fails the run with `invalid_setting`. A sampling control the model's provider
does not declare it honours (a `seed` or `top_k` to a generic OpenAI-compatible
server) fails the turn naming it, unless the model's configuration sets
`sampling_best_effort` (see the SDK reference); `extra.sven.sampling_honoured`
says which took effect.
**Model roles.** `agent.model` and a task's `model` name a *role*, never an
endpoint or key. The host maps roles to providers
(`EngineBuilder::model_role(role, provider)`; on the command line
`--model-role ROLE=provider/name`); a role it does not provide fails the
turn with an error naming it, and there is no fallback to the default model.
`HarnessPlan::model_roles()` lists the roles a plan names, so a host can refuse
an unmapped one before the run starts.

**Gate data.** A command gate may take `stdin` (a template, at most 32 MiB; it
reaches the program verbatim). After a check runs, templates read
`gates.<name>.passed`, `.exit_code`, `.stdout`, `.stderr`, `.kind` and `.detail`.
A check written `{gate: <name>, required: false}` is *soft*: it runs and its
result is readable, but it neither earns a repair nor fails the task. With
`on_failure: return` a failed check or exhausted loop ends the run by returning
its outputs with `status: failed` and `failure`, instead of failing it.

**Published files.** `publish: [<path>, ...]` on a task hands its host the
files the task left once its checks passed: workspace-relative path
templates, at most 64. It lowers to one `publish` step between the task and
what follows (`<task>__publish`, role `publish` in the source map), which
digests the files with the harness's digest tool and records
`Published {step, task, files: [{path, digest}]}` in the trace; a file that is
not there fails the run with `publish_failed`. A publishing task derives
`ReadFile`. It is refused on a loop, a task inside one and a `use` task, which
finish more than once or not by themselves. A task skipped by its `when` does nothing: its
`skipped` step goes past the publish step, so nothing is digested or
published and a missing file is no failure. A loop whose earlier task finds
nothing changed can therefore skip the later tasks and complete publishing
nothing. A host gets each publication with
a checkpoint of the run right after it (`HarnessRun::on_publish`, below).
A host with a store of versions gives the run an `ArtifactPublisher`
(`with_artifact_publisher`): each published file is stored as a version of its
path, naming the run, step and attempt, before the run goes on, and a file the
store does not take fails the run with `publish_failed`. The store records the
publication in the journal, so the run writes no `artifact_published` itself.

**Artifact values.** `type: artifact` declares an input, output or variable
whose value is an artifact version, `{id, digest}`: an identity the store
that keeps it gave it and `sha256:<64 hex digits>` of its bytes. Before a run
starts, the host resolves every artifact input to a local file: through the
`ArtifactResolver` it was given (the SDK's `ArtifactDirectory` keeps versions
as files named by their id; `sven rc` resolves a version by its id from its
server, downloads it into the conversation's `.artifacts/` and refuses bytes
that do not hash to the digest the server names),
or, without one, the workspace file the input's own `path` names. The bytes
are read and checked against the digest, and a missing file or a digest that
does not match refuses the run before anything runs. Templates read
`inputs.<name>.id`, `.digest` and `.path` (the resolved file). An artifact
output may be written as a workspace path (`report: {type: artifact, value:
out/report.pdf}`); when the run returns, the host replaces it with the
artifact of that file, `{id, digest, path}` (locally the id is its digest),
and a file that is not there fails the run with `invalid_output`.

**Tasks with an outside effect.** `effect: external` marks a task whose work
has an effect outside the machine: a push, a deployment, a message, a
connector write (`retry: never` is the earlier spelling and means the same).
When a run is resumed from a checkpoint taken after such a task acted (a step
of it completed, a tool call of it is in flight, or its agent loop proposed or
ran tools), whether the effect happened is not known: the task is
**uncertain**. The resumed run does not run it again; it records `uncertain`
(`HarnessEvent::Uncertain`) and waits at the task's entry for a person, with
nothing in flight, so a checkpoint taken while it waits resumes waiting
(`HarnessCheckpoint::state()` is `WaitingForPerson`). The person decides
through the run's steering (`HarnessSteering::resolve(task, decision, by)`):
`done` (it happened) and `skip` (it did not, and is not wanted) go on after
the task, `redo` runs it again as a new attempt whose steps the step budget
does not count twice; the decision is recorded (`uncertain_resolved`, with
who decided). A checkpoint resting before the task acted resumes as usual. The
plan lists these tasks in `no_retry`, and the journal's step state of an
uncertain step is `uncertain`.

**Attached files.** `attach: [<path>, ...]` on an agent task sends files with
its prompt, as parts of the task's first message: paths relative to the
workspace (templates over inputs and the loop variables), a directory standing
for the images and audio directly in it, in name order. They are loaded as the
`attach_file` tool loads them, so a vision model sees a drawing without
deciding to open it, and repairs and follow-ups continue the conversation
that already holds them. A path outside the workspace, a missing file, a
directory with nothing attachable, or an image for a model without image input
fails the turn; the validator refuses an absolute path, `..`, and `attach` on a
`model_only` or check task. A build without the `media` feature refuses every
attachment.

**Turn origins.** Every user turn the workflow adds to a conversation is labelled
in the trajectory (`extra.sven.origin`): `task`, `follow_up`, `repair` or
`correction`.

**Stop statuses and budgets.** `execution.limits.tool_calls` may be a single
`{{ inputs.<name> }}`. A task's `allowance` is the tool calls its first turn may
make; follow-ups and repairs draw on the rest (a follow-up's own `allowance`,
and `repair.allowance` for every repair turn, sets it afresh) and a call beyond
it is refused. A bounded first turn with a repair allowance makes a long task
check its work every N calls: the turn ends, the checks run, and the repair
carries their findings. `max_repeated_results: N` ends a
turn when the same call has been answered the same way N times. A turn ends
with a stop status readable as `tasks.<name>.stop` (`concluded`,
`stopped_without_conclusion`, `output_truncated` when the provider cut the final
reply off at its output-token limit, `tool_cap`, `repetition`, `watchdog`) and `tasks.<name>.calls_left`; none of them fails
the run, and `when` conditions can branch on them. A follow-up's `max` (1 to 8)
repeats it while its `when` holds.

**Counts, skipped tasks and output limits.** `repair.attempts` and a
follow-up's `max` are a whole number or a single `{{ inputs.<name> }}` (a number
input) given with `at_most`, the bound the plan is unrolled to: the run uses as
many as the input says, up to `at_most` (`repair: {attempts: "{{ inputs.tries
}}", at_most: 4}`). A task whose `when` did not hold leaves `tasks.<name>.output`
as the empty string (an object of empty strings for a structured or imported
task) and `tasks.<name>.stop` as `skipped`, so later templates read empty text
and not a hole. `thinking.budget` read from an input that is empty at run time
(null or empty text) is unbounded. A gate's `output_bytes` (1024 to 1048576,
default 16384) says how much of the end of each output stream its result keeps.

**Replies that go wrong.** A reply with no text and no tool call is not an
answer: the turn is asked again, twice at most, after a pause that doubles
from 2 s, each retry a `TurnRetried` trace record (`empty_reply`), and when the
replies stay empty the run fails with `empty_reply`. A server failure that may
pass (a dropped connection, a timeout, rate limiting, an overloaded or
unavailable server or gateway (HTTP 408, 429, 502, 503, 504), an
error frame a server sends mid-stream, such as an upstream provider's failure
a router like OpenRouter relays (one typed as a refusal of the request, such
as `invalid_request_error`, is not), a generation that stops making progress
after it began) is
asked again up to four times after 5, 10, 20 and 40 s (`transient`) and then
fails with `model_unavailable`. A prompt that does not fit the model's context fails with
`context_exhausted`, and a reply cut off at the output limit is the stop status
`output_truncated` (a thinking model can use a small `turn.max_output_tokens`
entirely on reasoning; raise it). What a cut-off turn produced is kept: its
partial text, its reasoning (also when the cut fell inside an unclosed `<think>`
block) and a tool call cut mid-argument, whose name and raw arguments the
trajectory step records (`extra.raw_arguments`). A call cut off is never run,
even if its text could be closed into valid JSON: the agent is told, as the
call's error, that it was truncated, and can send a shorter call.
A turn that sven's own thinking watchdog cuts short (the model loops in its
reasoning, or passes `agent.max_thinking_tokens`, `agent.thinking_timeout_secs`
or the turn deadline) is not a cancel: an agent task ends with the stop status
`watchdog` and its checks decide, a `predict` step (which has no answer to
fall back on) fails with `turn_aborted` and the watchdog's reason. Only a
person's or a signal's cancel ends the run as `cancelled`.

**Corrections.** `corrections: {max, count, check, while, author, accept, retries,
refusal, allowance}` on an agent task is a supervisor loop: the command gate
`check` judges the result; while `while` holds (default: the check failed) the
model-only `author` (`name`, `model`, `system`, `task`, decoding keys) writes a
message from `gates.<check>.*`, the command gate `accept` reads it on stdin
and decides whether it may be sent (a refused message is rewritten up to
`retries` times, then the loop ends without sending), the accepted message is
sent as a `correction` turn, and the check runs again. At most `max` (or the
`count` input, if lower) corrections are sent; exhausting them is not a
failure, the task's checks decide that afterwards.

A gate's arguments read the tasks that have run, so a check can be told why the
agent stopped (`command: [check, --stopped, "{{ tasks.work.stop }}"]`), and
`while` can follow the stop status (`while: {eq: tasks.work.stop, value:
concluded}` corrects only a run that really concluded, not one that was cut off
by `output_truncated`, `tool_cap`, `repetition`, `watchdog` or `stopped_without_conclusion`).

Templates read `inputs.<name>` and `tasks.<name>.output` (the text of that
task's last agent turn) for tasks that have run; `facts` and `steps` are
internal and rejected. A repair prompt also reads `failure.gate`,
`failure.attempt`, `failure.kind`, `failure.detail`, `failure.exit_code`,
`failure.stdout` and `failure.stderr`; a default prompt is used when none is given.

**Loops.** `for_each: {source, id, max_items}` runs the task once per item of a
collection: `source` is `{json: {file, pointer}}` (an array in a workspace file)
or `{input: <name>}` (an input declared `json`); `id` names the field that
identifies an item (items that are strings or numbers name themselves; ids must
be unique and non-empty); `max_items` (default 500, at most 10000) bounds the
collection and a larger one fails the run. In the task's templates `item` is the
item (`{{ item.module }}`), `item_id` its id and `item_index` its position from
0; a gate's argv and a file check's path may read them too, in a `for_each`
task. `until: {metric: <gate>.<metric>, gte: N, max_iterations: M}` runs the task,
then measures the metric with a fresh run of the gate's command, and repeats
while it is not met; the task's templates read `{{ iteration }}` (the pass, from
1), and a run that uses all `max_iterations` passes fails with `until_exhausted`.

**Variables.** `variables: {<name>: {type, scope, schema, description}}`
declares typed values shared between tasks (`type` is `string`, `number`,
`boolean` or `json`; `scope` is `run`, the default, or `item`, cleared when
each loop item or pass begins; `schema`, for a `json` variable, is the shape
its value must have: `type`, `properties`, `required`, `items`, `enum`). A
task names what it may see with `vars: {<name>: read | write | required}`;
nothing else is visible to it. An agent task that names any variable is
offered three tools that the machine answers itself (they never reach an
executor, and what they do is checkpointed and replayed with the run):
`harness_vars_list` (each visible variable's name, type, description, schema,
access and whether it is set), `harness_vars_get {name}` and
`harness_vars_set {name, value}`. A set is refused, with the reason, when the
task may only read the variable or the value does not fit its type or schema
(a `json` variable given a string that holds a JSON object or array stores the
parsed value; a value is at most 256 KiB). Such a task needs a `tools` list,
to which the three are added. A `required` variable still unset when the
task's turns end earns a reminder in the task's own conversation (`origin:
variables`), twice at most; still unset, the run fails with
`missing_variable`. Templates anywhere read `{{ vars.<name> }}` and the fields
of a `json` variable (`{{ vars.checks.test }}`), so an exploration task can
publish what later prompts and gates use. A command gate with `capture:
<variable>` stores its standard output in that variable when it passes (parsed
as JSON for a `json` variable, as a number or a boolean for those types,
trimmed text for a string; output that does not fit, or that was cut at
`output_bytes`, fails the gate): a value a trusted command computed, such as a
backlog (`for_each: {source: {variable: files}}` iterates a `json` array
variable, read once when the loop begins) or a base commit. **Trust rule:** a
gate may not read (in its command, script, `env` or `stdin`) a variable that
an agent can set in a task that runs after a task the gate checks - so an
exploration task may publish the commands later checks run, but no later agent
can change them; the validator names the gate, the variable and both tasks.

**Loop bodies and check tasks.** A loop task may carry `do: [tasks...]`
instead of a prompt: for each item (or pass) the tasks of the body run in
order, each with its own prompt, tools, conversation, checks and repairs, and
`item`, `item_id`, `item_index` (or `iteration`) in scope in all of them; a
body task reads the outputs of the body tasks before it in the same item. The
loop task itself then takes only `name`, `description`, `when`, `for_each` or
`until`, and `checkpoint`, and the tasks of its body cannot loop themselves.
An item completes when the last task of its body has passed its checks. A
task with `verify` and no `task` prompt is a *check task*: its checks run with
no model turn and its output is empty (useful for steps such as recording a
base commit or committing).

**Task goals.** `goal:` on an agent task gives its agent a standing goal:
an objective (`goal: every parser test passes`) or `{objective, check,
max_turns}`. `objective` is a template over inputs and earlier outputs;
`check` names a command gate that decides the goal (without one the agent's
own report decides and the goal is marked unverified); `max_turns` (1 to 500,
default 20) bounds the goal turns. The workflow itself has no goal: a
top-level `goal` is refused. The goal travels in the task's `agent` step and
the [goal policy](../guides/goals.md) of interactive goals drives it: the
first turn's prompt is the task followed by the goal's instruction, and when
the agent's loop ends (it answered without calling a tool) the check runs
through the gate tool (a `<task>__goal_check` gate step, `ExecuteShell`) and
the policy decides. A goal not yet met earns another turn in the task's
conversation (origin `goal`) with what the check printed; a passing check
(or, without one, the agent's `update_goal` report of completion) meets it
and the step completes with the agent's last answer. A goal the agent gives
up on (the same blocker reported on three turns in a row, three turns without
any action, its turns used up, or a check that reaches no verdict) ends the
task's attempt as failed with `goal_given_up` and the goal's reason, through
`<task>__goal_given_up` (so `on_failure: return` and `on_item_failure`
apply). The agent reports with `update_goal`, which the machine answers and
which never runs as a tool. Every change is a `Goal {step, change, goal, by}`
trace record (`set`, `turn`, `checked`, `changed`, `cleared`, `met`,
`given_up`) and a `goal` harness event, journaled with the goal entry kinds.
A person controls the goal of the step that runs through the steering
channel (`HarnessSteering::goal(task, &GoalControl, by)`): `Change
{objective}` (the agent is told at its next turn), `Clear` (the step ends as
a plain agent step when its loop does) or `Met` (completed unverified on the
person's word; the run goes on to the next step once the turn in flight
ends). The person's decision is recorded with `by`, and the journal's
`goal_met` entry names them.

**Person gates.** `gates: <name>: {person: {instructions, evidence, role}}` is a
gate whose verdict a person gives: `instructions` (a template over inputs and
earlier outputs) says what to judge, `evidence` (templates) what to look at, and the optional `role` (an
identifier of lowercase letters, digits, `.`, `_` and `-`, starting with a
letter, at most 64 characters) the role whose holders should decide.
It is checked wherever a gate may be (`verify`, `success.gates`), always
required (never `required: false`), has no metrics, and needs no capability.
It lowers to a `person` step: the run records `PersonAsked {step, gate,
instructions, evidence, role}` (a `person_asked` harness event, which a host shows
and routes by its `role`; sven records the role and does not enforce it, see
[ADR 0010](../adr/0010-person-gate-names-a-role.md))
and rests in the state `WaitingForPerson` with nothing in flight, until the
answer arrives through the steering channel (below): `accept`, `reject` with
findings, or `block`. The answer is recorded (`PersonAnswered`, with who
answered) and is the gate's typed result: `gates.<name>.verdict`,
`.findings`, `.by` (`a person` when the host did not say), `.passed` and
`.detail` (the findings). A rejection is a failed check: it earns the task's
repair turns, whose `failure.detail` is the findings, and the next attempt
asks the person again; once the repairs are spent the run fails with
`gate_failed`. A block ends the run with `blocked_by_person` (inside a
`for_each` with `on_item_failure`, the item). A run suspended or checkpointed
while it waits resumes waiting, and `HarnessCheckpoint::state()` says
`WaitingForPerson`; a host that does not answer leaves the run waiting.

**Reviews.** A person gate can name what it reviews with `subject`, one of
`changes` (a revision range or the changed paths), `artifact` (a published
version) or `item` (anything else a person checks, such as a physical
prototype), each a template: `subject: { changes: "{{ tasks.implement.outputs.range }}" }`.
`person_asked` carries it resolved, `{kind, of}`, so a host shows the
person exactly what is judged ([ADR 0011](../adr/0011-one-interaction-model.md)).
An answer names the version it judged (`PersonAnswer::subject`, the `of`);
one for a version other than the one asked changes nothing, so a subject
that changed (a repair made new changes) cancels a decision on the earlier
one. An answer can carry `comments`, each a `text` with an optional `path`
and `lines` (`[first, last]`): they are recorded in `PersonAnswered`, kept
in the gate's result as `gates.<name>.comments`, and added to its findings
one a line (`plan.md:3-4: add a test plan`), so the repair reads each
comment with its place.

**Command tasks.** `command:` on a task makes a trusted command the task's
work instead of a model turn: an argv (`command: [make, all]`), a script
(`command: make all`, run as a gate's `run:` is) or a command gate's object
(`{run, timeout, env, cwd, cwd_input, stdin, output_bytes, capture}`; no
`metrics`, which belong to named gates). It runs through the gate tool like a
command gate, confined to the workspace and needing `ExecuteShell`, and its
typed result is the task's output: later templates read
`tasks.<name>.output.exit_code`, `.stdout`, `.stderr`, `.passed`, `.kind` and
`.detail`. A non-zero exit (or a timeout, or a command that cannot run) fails
the task's attempt as a failed check named `command` does (`gate_failed`):
`repair` turns, in which the agent fixes what the command reported, run it
again, and `on_failure` and `on_item_failure` apply. Its `verify` and
`outputs` run after it. A command task takes none of the keys of a model
turn (`task`, `tools`, `follow_ups`, `model_only`, `system`, `model`,
`schema`, decoding, `allowance`, `corrections`, `conversation`, `attach`); the
plan view draws it as a `command` node.

**Work items.** A `for_each` reads its collection **once**, when the loop
begins, and freezes it in the run state: each item's id, value and SHA-256, its
status (`pending`, `active`, `completed`), how often its body was started, and
the digest of the plan whose checks it passed. What the workspace holds
afterwards cannot add, drop or reorder an item (`backlog_mutation_does_not_
skip_items`), and the file source's digest is recorded. An item is completed
only when its body reaches the end of its checks; a failing item fails the run at
that item, leaving the later ones `pending`. The run state carries the whole
record, so a checkpoint resumes at the item it was on: completed items are not
run again, the collection is not read again, and the item that was in flight
starts its interrupted step again. The loop's summary `{total, completed,
pending}` (and `failed`, `unfinished`) is what `success.work_items` checks; a `for_each` task
that did not run (its `when` was false) has not completed. Codes:
`iterate_source_unreadable`, `iterate_source_malformed`, `iterate_source_not_array`,
`iterate_missing_id`, `iterate_duplicate_id`, `iterate_too_many_items`. The trace
records `IterationStarted`, `ItemStarted` and `ItemCompleted`.
**Failed items.** `for_each: {on_item_failure: {verify: [gates]}}` turns an
item whose check fails for good (repairs spent, or a required variable never
set) into a failed item instead of a failed run: its reason is recorded, the
listed gates run in order (a rollback, say - if one fails, the run fails with
`rollback_failed`), and the loop goes on with the next item. A failed item is
not started again on resume. The loop's summary is `{total, completed,
failed, pending, unfinished}`; `success.work_items.all_completed` needs every
item completed, `all_settled` every item completed or failed. The trace
records `ItemFailed` with the reason.

**Durable progress and a changed backlog.** Every finished item of a
`for_each` (completed, or failed under `on_item_failure`) hands the host's
sink a checkpoint (`HarnessRun::on_item_checkpoint(sink)`; `sven harness run
--checkpoint-out FILE` keeps the latest one in FILE, replaced atomically; a
`sven rc` host keeps it with the loop's run). `checkpoint: each_item` is accepted for
compatibility and changes nothing. A crash loses at most
the item in flight; the checkpoint resumes like one a bound left. The host sees the
machine after a dispatch, so the item that was in flight is settled as
interrupted on resume. `for_each: {reconcile: frozen | refresh}` says what a
*resumed* run does with a backlog file that changed meanwhile. `frozen` (the
default) keeps the list. `refresh` reads the file again at the first item
boundary after the resume and merges by item id, in the file's order: an
unchanged item keeps its status; a completed item whose content digest changed
is pending again (a result is evidence only about the content it was produced
for); new ids are appended pending; ids no longer in the file are dropped. The
trace records `ItemsReconciled {kept, invalidated, added, removed}`. A file the
agent can write decides the list under `refresh`, so use it only when that is
the intent; it needs a file source. `for_each: {covers: [paths]}` (templates over `item`, workspace-relative) names
the files an item covers: when the item completes, a digest of their contents
is recorded (the harness-only `digest_files` tool, capability `ReadFile`), and
at the first item boundary after a resume the digests are taken again: an item
whose files changed, appeared or vanished is pending again (trace
`ItemsInvalidated`). Any difference re-pends; nothing the agent says counts.
A completed item records the plan digest it
was verified under; a changed gate is a changed plan, whose checkpoints are
refused, so invalidation by gate change needs no separate switch.
Item values from a file the agent wrote are data the agent controls: they reach
prompts, gate argv elements and `env` values (never a shell command line: text spliced into a gate `run` script is code, so pass such values through `env`) and file-check paths (which
the verifier confines to the workspace, so a path that escapes is `unknown`, not
passed).

**Gates and checks.** A gate is either a command gate, written `command:
[argv...]` (a program, run without a shell) or `run:` (a script), or `artifact:
<path>`. Beside `command` or `run` a command gate takes `timeout` seconds (default
600, at most 3600, for the whole gate), `cwd` inside the workspace (or
`cwd_input`), `stdin`, `output_bytes`, `env`, and `metrics` (numbers the command
leaves in JSON files, `{file, pointer, type: number}`). Exactly one of `command`
and `run` is written. `run` is one multiline script, or a list of `{name,
script}` steps run in order, the first failure stopping the gate; `shell` is
`bash` (the default; the script runs as `bash -eo pipefail -c`) or `sh` (`sh -e
-c`). `env` is a map of variable names (`[A-Z_][A-Z0-9_]*`) to templates, set for
the command or each script, and works on a `command` gate too. A script is a
template like an argument (inputs, item variables, `run.scratchpad`, task
outputs and earlier gate results are in scope), but text substituted into a script
is code: pass data through `env` and read it as `"$NAME"`. A file check is
`artifact: <path>` (a file that must exist, with optional `min_bytes` and
`sha256`). A `verify` entry is a gate name, an inline `{artifact: ...}`, or
`{metric: <gate>.<metric>, gte: N}` (`eq`, `ne`, `gt`, `gte`, `lt`, `lte`).
A metric check *runs the gate's command first*, every time, and then compares
the number the run left: a figure from an earlier run is not evidence.

**Trust.** A command gate's argv or script is part of the compiled plan; the
agent cannot redefine it. A `command` gate runs without a shell, so no string is
interpolated into a command line; a `run` script is a shell command line by
design, which is why data belongs in `env`. The exit status decides: the gate passes only for status 0 with no
timeout and no start error, whatever the program printed and whatever the agent
claims. A script *inside the workspace* that the command runs is as editable as
the code under test, so such a gate is only as strong as the script; pin it with
an `artifact` check with `sha256`, or keep it outside the workspace.

**Failure is explicit.** A failed check earns a repair turn while attempts
remain (at most 16 per task) and then the checks run again from the first;
when the attempts are spent the run fails with `gate_failed` (a failed success
condition: `success_check_failed`), whose message names the task, the check and
the reason; for a command that failed, the reason ends with the last line the
command wrote to standard error (at most 300 characters), so a gate script says
what to fix by printing it last. Nothing advances past an unsatisfied check.

**Capabilities.** The profile `coding` needs `ReadFile`, `WriteFile`,
`DeleteFile` and `ExecuteShell`; every command gate needs `ExecuteShell`;
file and metric checks need `RunVerifier`. A declared `capabilities` list must
cover them (the error lists what is missing); an omitted one is derived. The
plan carries `profile` so a host knows which tools the agent steps expect.

**Lowering.** Each task becomes: an optional `<task>__when` branch, the agent
step `<task>__work`, `<task>__f<j>` follow-up steps, and for each check and
attempt `<task>__v<i>_<check>_a<k>` (a `gate` step, or a `verify` step followed
by a `_ok` branch; a metric check has a `_run` gate first), a `_repair` agent
step and a `_fail` step. Repair is unrolled (a failed
verification is a verdict, not a failed step), so a plan without loops is
acyclic and its `max_steps` default is its step count. The plan's `source_map` names, for every
generated step, the task, role (`when`, `work`, `follow_up`, `check`, `repair`,
`failure`, `complete`), check and attempt. The digest covers the source map and
the stamp `harness-plan/2`.

### Failure codes

A run that fails ends with a code and a message. The check and loop codes are
`gate_failed`, `success_check_failed`, `until_exhausted`, `rollback_failed`, `invalid_output`,
`missing_variable`, `child_failed` and the `iterate_*` codes above. The bounds
are `step_budget`, `model_turn_budget`, `tool_call_budget` and `delegate_depth`.
The rest report the environment: `invalid_answer` (a schema'd answer that is not
JSON of that shape after its repairs), `output_truncated` (a model-only answer
cut off at the output limit, after its repairs when it has a schema), `side_effect_failed` (a tool call failed or a child could not
run), `invalid_setting`, `empty_reply`, `model_unavailable`, `context_exhausted`,
`trajectory_unavailable`, `scratchpad_unavailable` and `cancelled`.

### Digests

The compiler produces a canonical plan whose digest does not depend on key
order or whitespace and changes when the program's meaning does. A bundle's
digest additionally covers the digest of every import. Runs, checkpoints and
recordings pin these digests, and a mismatch is refused, never reinterpreted.

Every authored task, a loop body's included, is identified by its `name`,
which is unique in the document and stable across reordering and
reformatting. The plan's `task_digests` give, by task name, the digest of the
task's definition (format `harness-task/1`): its own keys as written,
including the tasks of its `do:` body, the `agent` block, each gate and
variable it names, and for a `use` task the plan digest of the workflow it
imports, in canonical JSON. Inserting, moving or changing another task leaves
it as it was, so a later revision tells which tasks are unchanged by
comparing digests. What a task reads from earlier tasks is not part of its
definition; the plan view lists those reads as bindings. The task digests are
derived from the same document as the steps and are left out of the plan
digest, which is what earlier releases computed.

### The plan view

`sven harness compile PATH --format plan-view` and the SDK's
`harness_plan_view(&bundle)` give a compiled revision as the graph a client
draws, so no client reads YAML. It is JSON (`format: sven-plan-view/1`) whose
schema `sven harness schema --plan-view` prints
(`crates/harness-spec/schema/plan-view.schema.json`, held equal to the types
by a test; `make generate/harness/plan-view-schema` rewrites it).

| Field | |
|---|---|
| `name`, `description`, `plan_digest`, `bundle_digest`, `entry` | the revision and the node a run starts in |
| `inputs`, `outputs`, `variables` | the declared fields: `name`, `type`, `required` (inputs), `description` |
| `nodes` | one per unit: `agent`, `model` (`model_only`), `command`, `use`, `for_each`, `until` tasks; under a task its `check` nodes (`<task>/check/<check>`, `required: false` for a recorded-only check; `person` for a person gate), its `repair` (`<task>/repair`) and `publish` (`<task>/publish`); `$start` (the system message chosen before the first task) and `$success` with the workflow's own checks (`$success/check/<gate>`) |
| `nodes[].parent`, `children` | the hierarchy: a loop holds its `do:` tasks, a task its checks, repair and publication |
| `nodes[].digest` | a task's definition digest (above) |
| `nodes[].source` | where it is written: the key `path` the edit operations take (`tasks.implement`, `gates.test`), its JSON Pointer and, for a task written in block style, its line |
| `nodes[].import` | a `use` task's alias, path, imported workflow name and plan digest |
| `nodes[].definition` | the definition as written, as JSON (a task without its `do:` body, a gate, a `repair` block, a `publish` list) |
| `nodes[].steps` | the compiled steps the node stands for; every step belongs to exactly one node |
| `edges` | execution: the plan's step edges between nodes, labelled with the outcome that takes them (`passes`, `fails`, `body`, `done`, ...) |
| `bindings` | data: `{from, to, path}` for each input (`$input/<name>`), variable (`$variable/<name>`) and task output a task or a declared output (`$output/<name>`) reads, and each variable a task may set |

A run is drawn on the plan view of its revision by the crate
`sven-plan-model`: `project_run(&view, &entries, run)` folds the run's
[journal](../internals/journal.md) entries onto the nodes, through the steps
each node stands for. `step_started` makes a node `running` (with its attempt
and loop item), `attempt_ended` makes it `passed`, `failed` or `retrying` and
counts the loop items done, `gate_verdict` gives a check node its verdict, and
`run_ended` gives the run its conclusion and stops what was still running. A
node whose own steps have not started is `running` while a node it holds is,
and a node the run has not reached is `pending`. Without a run named, the
last run the entries start is shown; other runs' entries are skipped.
`diff_revisions(&before, &after)` lists the tasks added, removed, changed and
unchanged between two revisions, by their definition digests.

### Editing a workflow

A document is changed by an ordered list of operations on key paths, applied
and validated as a whole: `sven harness edit PATH --ops JSON` (or
`--ops-file FILE`), the `harness_edit` tool, and the SDK's
`harness_edit::apply_edits(&bundle, &ops, base)`, which is a pure function of
the revision and the operations (the caller keeps the document). `sven
harness get PATH [KEY]`, the `harness_read` tool and `harness_edit::read_part`
read the document or one part. Given a conversation's journal, `harness_read`
also shows where each task of a run stands (`sven_journal::run_steps` and
`task_states` are the projection: a step is `running`, `waiting_for_person`,
`uncertain`, `completed` or `failed` as the journal last left it, and a task
is `completed` or `failed` only once the run went past it, its checks
included; until then it is `running`, or as its unsettled step).

A path is dotted names. `tasks.<name>` is the task of that name wherever it
is written, a loop's `do:` body included, so tasks are addressed by their
stable id and never by position; every other path starts at a top-level key
(`gates.test.timeout`, `outputs.verdict`). A number indexes a list.

| Operation | |
|---|---|
| `{"op": "set", "path", "value"}` | set the value at the path; missing maps on the way are made, and a list index one past the end appends |
| `{"op": "remove", "path"}` | remove the key or list item; `tasks.<name>` removes the task |
| `{"op": "insert", "task": {...}, "before" \| "after" \| "into"}` | a new task (with its `name`) before or after a task, at the end of a loop's `do:` (`into`), or at the end of `workflow` |
| `{"op": "move", "task", "before" \| "after" \| "into"}` | move a task, placed as for `insert` |
| `{"op": "rename", "task", "to"}` | rename a task; every `tasks.<old>` reference in the document (template holes and condition paths) follows |

What a surface sends for the steps of a plan (the loop pane's remove, move
and add): a step is removed by its path, `{"op": "remove", "path":
"tasks.<name>"}` (the `source.path` the plan view gives it); it is moved and
inserted by its plain name, `{"op": "move", "task": "<name>", "before" |
"after": "<sibling>"}`, where the sibling is a step of the same list (a
for-each's body included); and a step is added to the end of a for-each's
body with `{"op": "insert", "task": {...}, "into": "<for-each name>"}` or
beside a step of that body with `after` or `before`. Moving a step into or out
of a body is `into` or a sibling in the other list; the compiler then judges
whether its template holes (`item.*`) are still in scope. A plan that has not
started a task can edit it; an edit that changes a task a run started is
refused.

A task's `name` changes only by `rename`, and a whole task is replaced by
`remove` and `insert`. Every operation is tried; each one that cannot apply is
reported with its index and path, and when all apply the result is compiled
with the revision's imports. An edit that applies answers the new document,
its plan digest and revision digest, and the tasks added, removed, changed
(by [task digest](#digests)) and renamed with the other top-level keys that
changed. An edit that does not changes nothing and answers every error: the
operations that could not apply, or every problem the compiler found, each
with the task or gate it names as the path (a mistake in one task or section
does not hide one in another; a document that does not parse is not validated
further). A `base` revision digest that is
not the document's is refused with the current one. The revision digest is
the bundle digest when the document compiles, else a digest of its text, so a
document that does not compile can still be repaired by an edit.

The operations keep the order of every map's keys, every value they do not
touch and the comment lines the document opens with; other comments and flow
style are not kept, because the document is written again by the YAML
serializer. A bundle file (top-level `document`) is not edited in place; its
package's documents are. The operations are JSON with a closed set of
fields, so a client sends the same list a model does.

A loop has no shared live document. Several people and agents change it with
the same operations, each against the revision digest it was made on: the first
edit applies, and an edit made on an older revision is refused as stale with
the current digest, so its author applies it again on that revision.

### Imports (`imports:` and `use:`)

A workflow can run another as one of its tasks:

```yaml
imports:
  review: ./lib/review.yaml        # alias: a path relative to this document
workflow:
  - name: reviewed
    use: review                    # instead of `task:`
    with: { subject: "{{ tasks.change.output }}" }
outputs:
  verdict: { type: string, value: "{{ tasks.reviewed.output.verdict }}" }
```

A `use` task takes only `use`, `with`, `when` and `description`. It lowers to one
`delegate` step with `propagate_failure`: the imported workflow runs as a child
and what it returns is `tasks.<name>.output`, whose fields (`.verdict`) are the
outputs it declares; a child that fails fails the caller with `child_failed`.

*Checked when the package compiles:* the alias exists and every import is used;
`with` passes exactly the inputs the child takes, literals and `{{ inputs.x }}`
holes with a type that fits; later templates read only outputs the child
returns (and nothing but `output` of a `use` task); the capabilities the child
holds are held by the caller too (a derived grant adds them and `SpawnChild`; a
declared one that lacks one is an error).

*Package rules.* An import is a file of the package: a relative `.yaml` path,
resolved against the importing document's directory, that stays inside the
package root (no absolute path, no URL, no `..` out of it); `load_package` also
refuses a symlink that leaves the directory. An import cycle is an error that
names the chain; two documents of a package never share a name (`delegate`
resolves by name); a file nothing imports is an error; at most 64 imports, 8 levels deep, 1 MiB each. There are no
remote imports.

*Pinning.* `HarnessBundle` carries the main `document` and its `imports` (path
to document text). The bundle digest covers the compiled-plan digest of every imported file, so a changed
behaviour is a changed pin and a reformatting is not; a checkpoint taken under
one is refused under another. `sven harness validate|inspect|run|test` read a
directory whose `harness.yaml` has `imports` as a package automatically, and
`Engine::load_harness_from_str` registers the main workflow and every import
together or not at all.

*Skills and scripts.* A package also carries every file under its `skills/`
and `bin/` directories (`HarnessBundle::resources`, `sven_harness_spec::resources`):
each by its bytes and whether it is executable, pinned by the bundle digest, so
a changed script or a changed mode is a changed pin. A bundle without them keeps
the digest it had. A directory is read from its `skills/` and `bin/`; a bundle
a server builds may carry any other file of the package too (gates, libraries,
profiles, an `mcp.yaml`). Their paths are plain names; a
symlink is refused, not followed; at most 512 files, 16 MiB each and 64 MiB in
all. A directory with `skills/` or `bin/` beside its `harness.yaml` is read as a
package even without imports. A host writes them out with
`resources::materialize` (scripts with mode 0755, the rest 0644): skills where
its agents find skills, `bin/` as the trusted directory its gates run from
(`cwd_input`, below).

*Shared limits.* A child starts with a ceiling of what its parent had left of
its model-turn and tool-call budgets (its own limits can only be tighter) and,
when it ends, its usage is added to the parent's counters: a tree of runs never
spends more than its root declared. A child answers its parent with an
envelope `{ok, value | code, message, usage}`. Capabilities narrow as before: a child holds what its caller
holds, narrowed by its own declaration.

### Gate inputs: the trajectory and a trusted directory

A command gate can judge what the agent *did*, not only what it left behind.
`{{ run.trajectory_file }}` in a gate's argv or `stdin` is the path of a file
holding the run's ATIF trajectory so far, written by the host just before the
command starts (`trajectory.json` in the run's scratchpad, not the workspace).
The file is removed when the run ends; a host that asked to keep it
(`HarnessRun::keep_trajectory_file`) finds the final trajectory there. A host
that cannot provide it fails the run with `trajectory_unavailable`.

`cwd_input: <input>` runs the command in the absolute directory a `string` run
input names (a pinned checkout, a ledger) instead of the workspace. The host
sets inputs; the agent cannot. The gate tool refuses a directory that is
relative, missing, inside the workspace or holding it (the agent can write
there), and `cwd` and `cwd_input` are exclusive.

After a run `HarnessRun::corrections()` lists the messages the supervisors of
`corrections` blocks sent the agent (each with the tool calls made before it)
and `HarnessRun::refused_messages()` the supervisor messages an accept gate
refused, every one: a refusal sent back for a rewrite carries the text the
supervisor was sent, and the last one, when the block's `retries` are spent
and nothing was sent back, carries the gate's own account (its stdout, else
stderr, else its exit status); `sven harness run --json`
reports both, and `HarnessRun::trajectory()` is available after a failed run
too.

### The scratchpad

Every run owns a private directory. Its path is `{{ run.scratchpad }}` in
prompts, system texts and gate arguments and `stdin`, and a command gate also
finds it in its environment as `SVEN_SCRATCHPAD`. It holds what the run needs
to keep but must not put in the workspace: the run's audit log
(`audit.jsonl`, or the file the host named with `EngineBuilder::audit_log`;
nothing of the run's own is written to `<workspace>/.sven`),
the trajectory file a gate reads, and whatever the workflow's gates leave there.

Where it is, in order of precedence:

1. the host's choice: `--scratchpad DIR` on `sven harness run` and `resume`,
   `HarnessRun::with_scratchpad(dir)` in the SDK;
2. on a resume, the directory the checkpoint recorded (the run state carries
   it, so a resumed run works where the first episode did);
3. `execution.scratchpad`, a template over `inputs` only (the directory exists
   before the first step, so nothing else can be known): an absolute path;
4. `sven-harness-<run id>` under the system temporary directory.

The directory is created with mode 0700 if it is missing. A path that is not
absolute, that contains `..`, that lies inside the workspace (symbolic links
resolved) or that holds the workspace is refused before the run starts: the
agent can write the workspace, so a directory there would let it change what
its own checks read. The directory is kept after the run; the CLI prints
`scratchpad: <dir>` on stderr (a `scratchpad` field with `--json`). A workflow
that reads `run.scratchpad` fails with `scratchpad_unavailable` under a host that
provides none (a delegated child run has none of its own). `run.scratchpad` is
also allowed in a file check's path, but a check resolves paths in the workspace
and refuses one outside it.

### Project instructions

A harness reads no configuration, and its agents' system messages are what the
document writes, so the instructions of the project a run works in reach an
agent only where the document asks for them. `{{ run.project_instructions }}`
in a prompt, a system text or a gate argument is the text of the workspace's
project instructions file (the first of `.sven/context.md`, `AGENTS.md` and
`CLAUDE.md`), read once when the run starts and carried by its checkpoint, so
a resumed run reads the same text; it is empty when the workspace has none.
A run whose file is a symbolic link or cannot be read is refused before its
first step.
To work under a repository's own rules:

```yaml
agent:
  profile: coding
  system: "{{ run.project_instructions }}"
```

### The `gate` step

A primitive of the step specification that only the lowering writes: `gate: {command, timeout, cwd, store_as, then, on_fail}`. It
calls the reserved tool `shell_gate` (`sven_harness_spec::GATE_TOOL`; capability
`ExecuteShell`, so host approval policy applies) with `{steps, timeout_secs, cwd,
env, stdin}`: `steps` is a list of `{name, argv}` (a `command` gate has one step,
named for its program; a script gate's argv is the shell and the script), `env`
holds the gate's variables and, when the run has a scratchpad,
`SVEN_SCRATCHPAD`. The tool, `sven_tools_exec::GateCommandTool`, runs the steps in order, each
in a new session, confined to the workspace, under one deadline for the whole gate,
stops at the first step that does not exit 0, kills the whole process group at the
deadline, and returns JSON `{exit_code, timed_out, error, stdout, stderr,
truncated, duration_ms, failed_step, steps}` (the last 16 KiB of each stream): the
first five fields are those of the step that ended the gate (the last one when all
passed), `failed_step` names it (null when every step passed) and `steps` lists
`{name, exit_code, duration_ms}` for each step that ran. No agent mode lists
the tool and the runtime refuses an agent step's proposed call to it. The machine
stores `{passed, kind, exit_code, timed_out, stdout, stderr, duration_ms,
detail, failed_step, steps, json}` under the step (`gates.<name>.failed_step`,
and `failure.failed_step` in a repair prompt) (`kind` is `passed`, `failed`, `timeout` or `exec_error`),
records a `GateEvaluated` trace record, and continues at `then` on a pass and
`on_fail` otherwise. A host that does not provide the tool fails every gate
closed. A gate interrupted by a suspension is run again on resume and costs
neither a repair attempt nor a step.

### The `iterate` step

A primitive of the step specification that only the lowering writes: `iterate: {for_each | until, body, then, on_exhausted, store_as}`. The
body is ordinary steps whose last edge returns to the `iterate` step, which is
visited once per item or pass. A file source is read through the reserved tool
`read_json_snapshot` (`sven_harness_spec::SNAPSHOT_TOOL`, capability `ReadFile`;
`sven_tools_fs::ReadJsonSnapshotTool`, confined to the workspace, at most 8 MiB)
that answers `{digest, value}`; like `shell_gate` no agent mode lists it and the
runtime refuses an agent step's proposed call to it. A read interrupted by a
suspension is read again. Because an `iterate` plan is cyclic its default
`max_steps` is the bound computed from `max_items` and `max_iterations`; set
`execution.limits.steps` for a tighter one.

A workflow's model turns and verifications that a suspension interrupted start
again on resume.

A `use` task lowers to a `delegate` with `propagate_failure`: a child that
returns `ok: false` fails the parent step with `child_failed` instead of being
stored and continued past.

**Trajectory.** `HarnessRun::trajectory` holds every conversation of the run
as its own embedded trajectory, starting with its system message as a `system`
step (`extra.harness.conversation` names it, and `extra.harness.conversations`
lists them in the order each began), so no task's exchange is mixed into
another's; `HarnessRun::conversations()` returns them as `(name, trajectory)`
pairs. When every turn of a conversation names one model role,
`extra.harness.role` names it and the trajectory's `agent.model_name` is the
model the host serves that role with, so a conversation can be told apart by
who answered it. A response's reasoning is the `reasoning_content` of its step; it is
recorded only, and no later request carries it.

A conversation's trajectory records what its model was given. A task's
attachments are part of its user step (text and images in order); an image a
tool returned stays in that tool's observation; `agent.tool_definitions` is the
set of tools the conversation's requests offered (the task's own `tools`, not
the run's whole set). An image is an ATIF image segment whose `path` is
`images/<sha256 of its bytes>.<png|jpg|gif|webp>`, relative to the trajectory
file, so a trajectory stays small, one picture shown twice is stored once and
the name verifies the bytes. `HarnessRun::trajectory_images()` returns the
files; `write_trajectory_images(dir, &images)` writes them, and `sven harness
run` does so next to `--trajectory` and beside `--conversations`. An image that
cannot be kept (audio, a type ATIF has no name for, a remote URL, bad base64)
appears in its step as a text segment `[image not recorded: <reason>]`.

**Workspace per run, tools on every host.** `HarnessRun::in_workspace(dir)` roots
one run's file, search and shell tools, its gates and its snapshot reads in
`dir`, so one engine serves many concurrent runs, each in a tree the host laid
out and reads afterwards. `shell_gate` and `read_json_snapshot` are registered by
the SDK for every harness run, confined to the run's workspace, whatever toolset
the engine has; a host tool of the same name (a fixture) replaces them.

## Runtime

`HarnessMachine` is one `Machine` with a fixed hierarchy of fourteen states,
whatever the plan's size; the current step and every result live in a durable
context fact, so a run snapshots and restores like any kernel machine.

| State | The run is |
|-------|------------|
| `Ready` | created, waiting for the message that starts it |
| `Advancing` | working off pure steps (`assign`, `branch`, `return`, `fail`) |
| `WaitingForModel` | in a `predict` or `agent` turn |
| `WaitingForTool` | waiting for a tool result (also while a person is asked to approve it) |
| `WaitingForVerifier` | waiting for a verdict |
| `WaitingForChild` | in a `delegate` |
| `WaitingForPerson` | at a person gate, waiting for the answer; nothing is in flight |
| `Blocked` | a step of a run driven from a conversation cannot go on without a person; nothing is in flight and nothing is sent |
| `Paused` | a person paused the loop and the turn in flight has ended |
| `Completed`, `Failed`, `Cancelled` | terminal; further events are absorbed |

(`Root` is the fixpoint superstate.) The machine only emits typed effects
(`CallLlm`, `CallTool`, `Verify`, `InstantiateSubmachine`,
`RequestHumanApproval`); executors perform them. A run waiting on live child
runs is not quiescent, so a deadline or cancellation is honoured rather than
reported as a stall.

### Agent steps

The first turn offers the step's `tools` list, or the session's agent-mode
tools when the step lists none. A list is also an allowlist: a proposed call
outside it is never run, is reported back to the model as refused with the
reason, and does not count as a tool call. A turn of only refused calls
continues at once. A tool that fails reports the failure to the model; it does
not fail the run.

Every tool a `tools` list names must be one the host offers the run: which
tools exist is the host's to know (its tool set, its build, the confinement of
the host, the MCP servers it starts), so the compiler does not check names,
and a run naming one the host does not offer is refused before its first step
with an error naming each missing tool, before any model is asked.

**Steering.** A person corrects a run while it works with a steer signal
(`HarnessRun::steering`, `sven harness run --control-socket`). It is an input
event of the run's machine, so a recording keeps it and a replay re-dispatches
it. What was sent waits in the run state; the next continuation turn of an
agent step carries it, after the results of the calls in flight, as one user
turn labelled `steer` (several messages joined by a blank line), and the
session announces `Steered`. An agent whose model answers before reading it is
asked again with it instead of ending its step. Sent while no agent step runs
(a gate, a `predict`), it waits for the next agent step; one the run never
reaches again is not delivered.

**A person's answer.** The same channel carries the answer at a person gate
(`HarnessSteering::answer(gate, &PersonAnswer {verdict, findings, by, comments, subject})`): an
input event, recorded and replayed like a steer. It settles the gate only
while the run waits there; an answer for another gate, or one sent while the
run does something else, changes nothing.

### Conversation steps

A message step with `context: conversation` does not ask a model itself. It
emits one `CallLlm` effect on the thread `conversation`, whose request carries a
`loop_turn` (the step's task, the item, the attempt, which prompt of the attempt
and of what kind: `step`, `confirm`, `repair`, `fill`, `resume` or `continue`),
and waits. The host that owns the conversation, the **turn executor**, writes
the prompt into its thread as the loop's, lets its agent take the turn, and
answers with the internal signal `harness.loop.turn`, whose payload says how the
turn ended: the agent's last text, how it stopped, whether it called a tool, and
the loop calls it made that sven accepted (a `report` with a valid verdict, a
`fill` with a value the field's declaration admits). The machine decides
everything from that and from its own checks, never from the text:

* A step with checks is completed by them; a `blocked` report in any of its
  turns blocks it at once.
* A step without checks is decided by the verdict. A valid `report` call is the
  verdict and no verdict turn follows. A working turn that ends without one is
  followed by exactly one verdict turn (`confirm`), a constrained answer under
  the schema of `Verdict::schema`; an answer that is not a valid verdict is asked
  again at most two times, then the step is Blocked with "the model gave no
  valid verdict". The goal policy decides what a valid verdict does: `done`
  completes, one `blocked` blocks (`STEP_BLOCKED_AFTER` is 1), `continue` takes
  another turn, three turns with no action block, and the turn budget (20)
  blocks.
* A required field still empty when its step ends earns one fill turn under a
  schema made from the field's declaration; a field the model cannot find blocks
  the step with "needs a value for <field>". A required input with no value
  opens the run the same way.
* In a run driven from a conversation, every `fail` step, a turn that fails for
  a reason outside the step and the policy's stops rest the run in `Blocked`
  with the reason and the evidence kept in the run state. Only the resolve
  signal leaves it: `redo` runs the task again as a new attempt, `done` and
  `skip` go on after it.
* `harness.loop.pause` lets the turn or command in flight end and then rests the
  run in `Paused`; `harness.loop.resume` (or the first message after a restart)
  sends a `resume` prompt for a step that was in the middle of its turns, and
  goes on at the next step otherwise. A host that restarts in a turn finds the
  turn interrupted and sends the same resume prompt.
* `harness.loop.stop` is a person's "Stop here" (UNB-3). It marks the step whose
  conversation turn is in flight; the host ends that turn, and when it has ended,
  however it ended (what the model said or reported in it decides nothing), the
  run rests in `Blocked` with the reason `stopped by you`. It is not a pause: no
  resume goes on, and `redo`, `done` and `skip` decide as for any Blocked step.
  A stop with no conversation turn in flight (a command runs, the run rests)
  changes nothing. A turn that a loop prompt started cannot stop a step: the
  `loop` tool has no `stop_step` (its `control` takes `start`, `pause`, `resume` and `rerun`, and only `pause` in such a turn), as it has no `cancel` or `resolve`.

**Who takes the turns.** The host gives the run a `ConversationTurns` (`HarnessRun::with_conversation_turns`);
a run without one blocks at its first conversation step with the reason. In the SDK,
`AgentTurns::for_run(agent, &run)` takes them on a live `Agent`: each prompt is a
host notice that starts a turn (`Agent::loop_turn`), the turn has the origin `Loop`, and the
agent's `loop` tool answers the model's `report` and `fill` calls at the run's `LoopDesk`
(`Agent::drive_with`). `AgentTurns::send_person` is how a surface sends the person's message
while the loop runs: it is answered after the turn in flight ends and before the loop's next
prompt, which then says that the person wrote. A model request for the verdict turn is held
to its schema as the served model's facts say (`strict_tools`, `structured_output`); with no
constrained output the schema is in the prompt and the answer is validated all the same. The
`sven rc` host takes the turns on the conversation's own session.

**What a loop prompt carries.** Each prompt begins with a header of at most 12 lines: the loop's name, `step n of m` and the step's title, `item k of j` and its id inside a for-each, the step's `done` text, and the titles of the step before and the two after (`HarnessPlan::task_lines`, left out of the plan's digest). In a turn the person starts, while the conversation has a loop, the request also carries one block of at most 1,200 characters (name, state, step, the reason when Blocked, the count of fields without a value); it is put on the newest message of each request and never stored. A conversation with no loop adds nothing.

**The `loop` tool** has eight actions: `find`, `read` (the plan, a saved loop by `name`, one `step`, or `as_yaml`), `write` (from a saved loop or template, or a compact `document`: the tool adds `api_version`, `agent.context: conversation` and a bound on model turns; every field needs a description; at most 200 steps), `edit` (operations that name steps: `add`, `change`, `move`, `remove`), `fill`, `report`, `control` (`start`, `pause`, `resume`, `rerun`) and `save` (`template: true` drops every filled value and refuses a prompt, command or check that still holds one). A step that started cannot change; a step that was in the saved loop or template, or that a person wrote last, and every command and check is protected: a turn that a loop prompt started cannot change it at all, and a turn the person started needs their approval to remove or weaken it. Its schema is in the strict subset, so a model served with strict tool schemas cannot send a call that does not fit. A run that was given none (`sven harness run`) makes one conversation that all its conversation steps share (SCX-5).

### Running a step again, and what the journal keeps

A run of a loop that rests (Blocked, Paused or ended) can be continued with one
step run again: the loop command `rerun` (`step`, and `with_stale`, `confirm`),
or the `loop` tool's `control` with `do: rerun`. The engine builds a
continuation of the run that rests, so no earlier attempt is lost:

* The step is run again as a new attempt; the continuation does not carry it.
  A Blocked or Paused run is superseded at once; an ended one is continued, and
  the last task it ran is run again too.
* Every completed step that reads the step's results (its output, or a variable
  it sets) is carried over and marked stale. They are not run again by
  themselves: `with_stale` runs them again too, and leaving them keeps their
  earlier results.
* A step with `effect: external` is run again only with `confirm`.
* It is refused while a goal is active in the conversation (a thread has one
  driver), against a run other than the one that rests, and for a step the plan
  does not have. One item of a for-each cannot be run again yet: run the
  for-each step again.

The commands `open`, `start` (with no revision, the plan the conversation
holds), `fill` (an input before the start; a running run's variables are the
model's), `rerun`, `close`, `save`, `library` and `resolve` (for a Blocked step: `redo`, `done`,
`skip`) and `stop_step` (the running step, which then rests Blocked as "stopped by you") reach a host that lists the capability `conversation-loops`, over the
remote-control wire and over ACP (`_sven/loop/command`). Each carries the state
it was made against and is refused when that state has passed.

The journal of the conversation holds the loop: `loop_revision_accepted` for
each accepted plan or edit (with who changed it, the operations, and an outline
for readers that do not compile), `loop_filled` for a value and where it came
from, `loop_verdict` for each verdict, a Blocked step included, and messages
with an `origin` that names the loop, step, item, attempt and kind of prompt.
A surface draws the plan, the states, the stale marks and the fields from them
(`loop_pane` in the interaction model).

### MCP servers the launcher names

The person or server that starts a run may give its agents HTTP MCP servers
the package cannot name: `--mcp-server NAME=URL` (with `--mcp-token-file
NAME=FILE`) on `sven harness run`. sven reaches them itself with the token it was given; the agent sees their
tools as `NAME-<tool>`, under `NetworkAccess`, which the workflow must declare
in `capabilities`.

### Toolkits as MCP servers

A package brings a toolkit (a decompiler, a CAD kernel) as an MCP server:
`mcp.yaml` beside its main workflow names each server, and
`sven harness run` starts them as the person running it. A `sven rc` host
starts those of a revision's `mcp.yaml` resource, each confined (see
[Remote control](../guides/remote-control.md#loops)).

```yaml
servers:
  rea:
    command: rea                 # a program in the package's bin or on PATH
    args: [mcp]
    env: { REA_MCP_OUTPUT_SCHEMA_PROFILE: "off" }   # literal values only
    read_only: [/proc]           # a confined host: directories it may read
    timeout_secs: 1800           # the longest one call may take
    tools: { "*": allow, gdb_console: deny }        # allow or deny, never ask
```

Each server starts with a clean environment (its declared variables, the
host's `PATH`, `HOME` and `TMPDIR` of its own; a program in the package's
`bin` is started from there) and is
required: the run's session waits for it and fails before its first step if
it does not start and offer a tool. A step names the tools it may call
(`rea-open_binary`); a step's list that names a server's tools also makes
that server required in a run configured some other way. MCP tools have the
`NetworkAccess` capability, so a harness that uses them declares it, and
`sven harness run` grants it only with `--allow-capability NetworkAccess`.
### Children

`delegate` starts a child run through the kernel's child spawner (a `use` task
lowers to one). A child gets its own tools, executor and cancel scope; it can
verify and delegate in turn within `delegate_depth`, because the spawn
descriptor carries the child's depth. A child that ends in `fail` does not fail
its parent by itself: its result is the envelope `{ok: false, code, message,
usage}` and the parent step stores it like any value, or fails with
`child_failed` when it propagates failure, as a `use` task does. Cancelling a
run cancels its children, and a run's tool calls end with it (the executors are
bound to the run's cancel scope, so a call that outlives its `execute` is
dropped when the run ends).

### Authorization

Four rules bound every harness session; each is enforced by the kernel's
permission gate or its executors, not by the harness text.

1. **Declaration.** The permission policy of a run is its plan's declared
   capabilities. A child's policy is its inherited contract narrowed by its
   own declaration (`ChildRunContract::narrow`): it holds what both its
   parent and its own document allow, never more.
2. **Host approval.** The host's policy for the session still applies to a
   harness: the read-only agent modes narrow it, and under manual approval
   every call that is not read-only is held and a person is asked. The
   machine drives that flow (`RequestHumanApproval`, then
   `HumanApproved` or `HumanRejected`), one call at a time in the order the
   gate reported them; a refused call fails the step like any failed call.
3. **Registry reconciliation.** A harness derives a call's capability from the
   tool's name, which a tool can contradict. In harness sessions and harness
   children each call is also held to the capability its registered tool
   really has; a mismatch is answered `ToolFailed` and the tool does not run.
   Reconciliation is not applied when a `tool_executor_override` replaces the
   tool slot, because that executor is the override's own.
4. **Allowlist.** An `agent` step's `tools` list, as above.
5. **Host ceiling.** `EngineBuilder::host_capabilities` caps every harness
   run (and so every child) on an engine: the run's policy is the
   intersection of its declaration and the ceiling, so a ceiling narrows and
   never grants. `sven harness run` sets it from
   `--allow-capability`. Without a ceiling the declaration is the whole cap.

`delegate` needs `SpawnChild`, and a child's depth is bounded by
`execution.limits.delegate_depth`.

### Observability

The run keeps a trace of `TraceRecord`s: `StepStarted`,
`StepCompleted`, `BranchSelected`, `Verified`, `ChildStarted`,
`ChildCompleted`, `GateEvaluated`, `TurnRetried`, the item records of loops,
`Failed` and `Outcome`. Each is
published as a `HarnessEvent` session event (`Started`, `StepStarted`,
`StepCompleted`, `BranchSelected`, `ChildStarted`, `ChildCompleted`,
`Verified`, `BudgetExhausted`, `Failed`, `Completed`). The headless runner prints them as `[sven:harness] ...` lines;
ACP forwards them as thought lines with the event under `_meta["sven.harness"]` ([ACP](acp.md#event-mapping)).

**In the author's terms.** A workflow's generated steps are named in its plan's
`source_map`. `sourced_trace(plan, trace)` (and `SourceTracker`, for a stream)
returns each record with a `source` object: `task`, `role` (`work`, `check`,
`repair`, ...), `gate`, `attempt` (the verification attempt, 0 the first),
`item_id` (the `for_each` item whose body the record belongs to) and `result`
(`passed`, `failed` or `completed`, for a gate, a verifier, a child or a
finished item). The record's own fields are unchanged. `sven harness run`
prints and writes (`--trace`) records this way.

**Timestamps.** The machine is clock-free, so a record does not say when it
happened. The CLI adds `"ts_ms"` to every record it writes (`--trace`) or prints
(`[sven:harness]`): the wall clock, in milliseconds since the Unix epoch, at the
moment it observed the record, so per-step and per-item timings are differences
between stamps. A run that resumes a checkpoint stamps the records the
checkpoint carried with the time the resume began. `harness replay
--expect-trace` ignores the stamp.

## Checkpoints, recordings and replay

`HarnessRun::on_publish(sink)` hands the host a `Publication` (step, task,
files with digests, and a `HarnessCheckpoint` of the run right after it) for
every task that publishes, the last one included when the run ends right
after it; the work after the task waits until `sink` has returned. Keeping
the files and the checkpoint together lets a host resume a killed run past
every published task; a published file replaced before the resume is what
the tasks after it read.

**Checkpoint.** A run stopped by a bound (`RunConclusion::Timeout` or
`BudgetExhausted`) leaves a `HarnessCheckpoint`: the kernel snapshot, the plan
digest, the bundle digest and the run id. It is `Serialize`/`Deserialize`, so
it can be stored as JSON and resumed in another process with
`Harness::resume`. A checkpoint under another plan or bundle is refused. The
operation the stop interrupted did not complete; on resume it starts again
(a gate, a model turn or a verification costs no repair attempt). A resumed run keeps the run id and continues the trace. The restored machine
re-emits nothing for an operation in flight (model turn, tool call, child
batch, approval question), and a completion it has already consumed - a
repeated tool result, model turn, approval or branch completion - settles
nothing a second time; `harness_checkpoint_interruptions.rs` holds these
cases for each waiting state.

**Item checkpoints.** A host that must survive a kill it cannot catch (an OOM
kill, a power cut) asks for a checkpoint each time a `for_each` item finishes:
`HarnessRun::on_item_checkpoint(sink)` hands it an `ItemCheckpoint` (the
loop's task, the item's id and the checkpoint). The checkpoint is taken at the
dispatch that completes the item, not when the run next comes to rest, and
that dispatch's effects - the next item's first model call, say - wait until
`sink` has returned (`RuntimeBuilder::with_dispatch_barrier`), so what the
sink keeps is kept before the next item does anything. It is a checkpoint like
the one a deadline leaves, resumable with `Harness::resume`, and the item in
flight starts its interrupted step again. `on_publish` sinks are handed their
publications the same way. `sven harness run --checkpoint-out FILE` keeps the
latest one in `FILE` (flushed to the disk and replaced atomically, removed when
the run ends with a verdict). The trace is published from a tap of the run
after every dispatch (`ErasedRuntime::snapshots`): a step's records do not
wait for the step to end.

**Supersede and continuation.** A loop can change while a run of it works
(SL-SPEC-002 RUN-3). `HarnessSteering::supersede()` tells the run: the task
that runs is not changed or cut short, and the run ends at the next step
between tasks (where a task outside any loop is entered, or a step of no
task, such as the completion), recording `superseded` and resting in the
terminal state `Superseded` with nothing in flight
(`HarnessOutcome::superseded()`, no verdict, conclusion
`StoppedWithoutConclusion`). A run that waits on an uncertain task ends at
once. What it left is `HarnessRun::checkpoint()`, which is never resumed: a
checkpoint is not read against another plan. Instead
`new.continuation(&old, &left, &earlier_runs)` builds a new state from it
for the new revision, and `new.start_continuation(continuation)` starts a run
of it under a new run id after checking it. A task is carried over (its
outputs, step results and variables kept, the task not run again) when it
completed in the old run, its [task digest](#digests) is unchanged, it is not
a loop or in one, it has one way in and one way out, and everything it reads
is unchanged: each task whose output it reads is carried too, and every task
that may set a variable it reads is carried (through the plan view's
bindings, to a fixed point). Every other task runs. The continuation also
keeps the model turns, tool calls and cost the earlier runs spent (the
declared budgets are what is left), the inputs, the tasks still uncertain,
the earlier run ids and the files they published, by digest. The check
refuses a continuation built for another plan, a carried task whose digest
is not the plan's or that cannot be skipped whole, a kept step result of no
carried task, and a budget already overspent; it names every problem. The
new run's trace opens with `continued` and records `task_carried` where the
walk skips a task; its journal holds `run_continued` after its `run_started`,
and the old run's ends `superseded`. A start without a continuation is a
clean run: its inputs are only what the start names.

**Recording.** `HarnessRun::with_recording()` keeps the machine's input event
log - kickoff, model answers, tool results, child verdicts, approvals -
exposed as a `HarnessRecording` (JSON, format `sven-harness-recording/1`) by
`HarnessRun::recording()` after `execute`. A machine is deterministic in its
events, so that log, not the trace, is the run's complete input (a trace holds
no step values).

**Replay.** `Harness::replay(&recording)` re-dispatches the log into a fresh
machine (or the checkpoint a resumed run started from) and executes no
effect: nothing asks a model, runs a tool or starts a child. It returns a
`HarnessReplay { state, result, trace, steps, effects }` where `effects` are
those the machine emitted, never run. Two replays of one recording are
identical. A recording of another plan or bundle, or of an unknown format, is
refused.

**Trajectory.** `HarnessRun::trajectory()` exports the run's conversations
(the shared plan thread's messages, then each named conversation embedded) as
an ATIF trajectory, with the harness name, digests, run id and trace under
`extra.harness` and the token usage and step count in the final metrics.
Children's conversations are not included.

**Counts.** `HarnessOutcome::step_counts()` and `HarnessReplay::step_counts()`
count `StepStarted` per step.

## SDK API

```rust
use sven_sdk::{Engine, RunOptions};

let engine = Engine::builder().model_provider(provider).build()?;
let harness = engine.load_harness("samples/harnesses/ticket-routing/harness.yaml")?;

let mut run = harness
    .start(serde_json::json!({ "ticket": "crash on start" }))?
    .with_recording();
let outcome = run.execute(RunOptions::new()).await?;

match &outcome.result {
    Some(Ok(value)) => println!("returned {value}"),
    Some(Err(failure)) => println!("failed {}: {}", failure.code, failure.message),
    None => println!("stopped by a bound; checkpoint: {:?}", run.checkpoint().is_some()),
}

let replay = harness.replay(&run.recording().unwrap())?;   // offline, executes nothing
assert_eq!(replay.trace, outcome.trace);
```

| Item | |
|------|--|
| `compile_harness(yaml)`, `harness_plan_view(&bundle)` | compile a document offline; the [plan view](#the-plan-view) of a revision (`harness_plan::HarnessBundle`) |
| `harness_edit::{apply_edits, read_part, revision_digest, load_revision}` | [edit](#editing-a-workflow) a revision by key-path operations, read a part, name a revision, read one from a file |
| `Engine::load_harness(path)`, `load_harness_from_str(yaml)` | parse, validate, compile offline and register under the plan's name; a document or a bundle (top-level `document` and `imports`); a duplicate name is refused |
| `Harness::{name, digest, plan, validate_inputs}` | the compiled plan (`sven_sdk::harness_plan`) and an input check |
| `Harness::start(inputs)` | a `HarnessRun`; inputs are checked against the plan first |
| `Harness::resume(checkpoint)` | continue a checkpoint under the same program |
| `Harness::replay(&recording)` | offline replay |
| `Harness::{continuation, start_continuation}` | continue a superseded run of an earlier revision ([Supersede and continuation](#checkpoints-recordings-and-replay)) |
| `HarnessRun::execute(RunOptions)` | run to a verdict or a bound; once per run |
| `RunOptions::{cancel, deadline, max_output_tokens}` | cancellation is a `CancelToken`; a bound suspends |
| `HarnessRun::{events, subscribe_trace, run_id, checkpoint, with_recording, recording, trajectory, conversations}` | observation and export |
| `HarnessRun::on_item_checkpoint(sink)` | an `ItemCheckpoint` (task, item, checkpoint) each time a `for_each` item finishes |
| `HarnessRun::on_item_conversations(sink)` | the conversations that changed (`ConversationUpdate`: index, name, trajectory) each time a loop item finishes |
| `HarnessRun::on_checkpoint(sink)` | the run as it rests at every step boundary (a step began or finished, a task became uncertain, a wait for a person, a supersede); keep the latest and a killed run resumes from it |
| `HarnessRun::{with_scratchpad, scratchpad}` | choose the run's private directory; read it once the run executed |
| `HarnessRun::with_artifact_resolver(resolver)` | resolve the run's `artifact` inputs through an `ArtifactResolver` (`ArtifactDirectory::new(dir)`: versions are files named by their id); see [Artifact values](#the-language) |
| `HarnessRun::steering()` | a `HarnessSteering` whose `steer(text)` hands a person's message to the run while it executes ([Steering](#agent-steps)) and `answer(gate, &PersonAnswer)` a person's verdict at a person gate; `false` when it is not executing or its queue is full |
| `HarnessSteering::supersede()` | the run's loop changed: end superseded at the next step between tasks |
| `HarnessSteering::resolve(task, Resolution, by)` | a person's decision on an uncertain task: `Done`, `Redo` or `Skip` ([Tasks with an outside effect](#the-language)) |
| `HarnessSteering::goal(task, &GoalControl, by)` | a person changes, clears or marks met the goal of the task's agent while its step runs ([Task goals](#the-language)) |
| `HarnessCheckpoint::state()` | the state a stopped run rests in (`WaitingForPerson` at a person gate) |
| `HarnessOutcome { conclusion, result, usage, trace, steps }` | `result` is the plan's verdict, `None` when a bound stopped the run first |
| `TraceRecord`, `HarnessEvent`, `harness_plan::*` | re-exported so an application need not name the crates behind the facade |

Many runs can be in flight through one engine; they share the model client
and the registry and nothing else.

## Testing

The engine is tested where it lives, with models written in Rust:
`sven-harness-spec` (parsing, validation, lowering, plan digests),
`sven-harness-runtime` (the machine, with plans compiled through the `testing`
feature) and `sven-sdk` (runs, replay, authorization, children, item
checkpoints and a thousand-run concurrent stress test) script the model and
the tools they need. The command line is tested against the real binary and a
loopback chat-completions server that plays a script, so a run's model is
always one the test controls (`make test/harness/cli`). `make test/harness`
runs all of these and reaches no live model.

A harness itself is observed by running it: `sven harness run` with
`--trace`, `--record` and `--trajectory` shows what the run did, and
`sven harness replay` re-derives its verdict and trace offline from the
recording. The samples are data directories; the repository's `harness_cli`
test checks that every one of them validates.
