# The Sven SDK

`sven-sdk` (directory `crates/sdk`) is the framework's public surface: what an
application depends on to run agents, of which the `sven` CLI is one consumer.

Suspend/resume mechanics at the kernel level are in
[resumable-agents.md](../internals/resumable-agents.md).

## Three layers, three lifetimes

| Layer | Owns | Lives for |
|-------|------|-----------|
| `Engine` | Model client and its connection pool, configuration, approval policy | The process |
| `Agent` | One conversation's history and kernel state | A task |
| `AgentState` | The same, serialized, holding no live handles | Storage |

The split is the point. Everything expensive is on the engine, so an agent is
cheap enough to create per request; everything durable is in `AgentState`, so an
agent can be put down and picked up somewhere else.

```rust
let engine = Engine::builder()
    .model_provider(provider)   // shared by every agent this engine makes
    .build()?;

let mut agent = engine.agent("agent");
let reply = agent.send("summarise the build failure").await?.reply;

let stored = serde_json::to_string(&agent.suspend())?;
// …another request, another process…
let mut resumed = engine.resume(serde_json::from_str(&stored)?)?;
resumed.send("now propose a fix").await?;
```

`Engine` is cheap to clone - it is a bundle of handles - so a service builds one
at startup and clones it into each request.

Each `send` (and `answer`) assembles a kernel session from the `AgentState` and
tears it down when the run ends. What lives only for that run: the tool
registry and its buffers, MCP connections, and the kernel's channels. That is
what makes every run resumable in another process; it also means a run pays
for connecting its MCP servers again. The shared model provider is not rebuilt.

`samples/agent/task` is a complete application on the facade alone: its own
tools, bounded runs, a parked question answered after a suspend and resume,
manual approval decided by the application, an independent check, and an ATIF
trajectory. `samples/host/sessions` is a host serving several sessions on one
engine: a gate handler per session, approvals parked across a restart and
decided from the stored state, and a numbered event stream.

## Tools

An engine's agents get exactly the tools the application names. The default
`Toolset` is none: no built-in tools and no MCP servers, only what is
registered with `EngineBuilder::tool`. A preset opts into sven's own tools:

```rust
let engine = Engine::builder()
    .toolset(Toolset::coding())   // read/write/edit files, search, shell, todo, ask_question
    .tool(Arc::new(MyTool))       // registered on top; wins a name collision
    .build()?;
```

`Toolset::research()` is the read-only preset. A registered tool is gated and
audited like a built-in one: its `kernel_capability` (required) picks the
permission bucket - the mode decides whether it may run, the approval policy
whether a call waits for a person (see "A tool of your own").

An engine built from `Config::default()` puts the definition of every tool it
offers in every request, your own tools included. To send only a few core tools
and let the model load the rest, set `tools.disclosure.mode` to `deferred` in
the `Config` you pass (or load the configuration file, which defaults to it);
tools you register are then deferred like the built-in ones - give each a
`summary` - and are called, gated and audited as before once the model loads
them. See [tool-disclosure.md](../internals/tool-disclosure.md).

### Cargo features

What a preset can offer, and which modes an engine can run, is decided when
the application is compiled. `sven-sdk`'s default features are `coding`,
`research`, `dbus`, `android` and `sqlite-memory`:

| Feature | Compiles in |
|---------|-------------|
| `coding` | image and audio attachments (`attach_file`), images in `read_file`, speech-to-text for audio a model cannot take (Unix) |
| `research` | images in `read_file` |
| `dbus` | `provider: dbus`, brain's D-Bus model transport (Unix) |
| `android` | the `android` tool and the `ui-test` mode that drives it |
| `sqlite-memory` | `memory::SqliteMemory`, the bundled SQLite memory store |

`default-features = false` is the minimal SDK: the kernel, every HTTP model
provider and the plain-text tools, with no D-Bus, image, audio or Android code
linked in at all. Its `Toolset::coding()` offers no `attach_file`, its
`read_file` reads an image as a binary file, `provider: dbus` is refused by
name, and there is no `ui-test` mode: `Engine::modes()` does not list it and
`Engine::resume` refuses an agent in it. With `android`, a `ui-test` agent is
given the `android` tool (and `ask_question`, answered as the engine answers
questions) whatever its `Toolset`. Enable a preset on top of it:

```toml
sven-sdk = { version = "3", default-features = false, features = ["research"] }
```

## Project root

`EngineBuilder::project_root` names the directory an engine's agents work in:

```rust
let engine = Engine::builder()
    .toolset(Toolset::coding())
    .project_root("/srv/workspaces/job-42")   // must exist and be a directory
    .build()?;
```

With a root set:

- **The built-in file tools** (`read_file`, `write_file`, `edit_file`,
  `find_file`, `grep`, `attach_file`) resolve a relative path against the root
  and refuse any path that resolves outside it. An absolute path inside the
  root is fine. The refusal is the tool's result, naming the root, so the
  model reads why.
- **`shell`** starts in the root when the call names no `workdir`, and refuses
  a `workdir` outside it. **`task`** starts its sub-agent in the root and
  holds its `workdir` inside it the same way.
- **The audit log** goes to the user's state directory
  (`$XDG_STATE_HOME/sven/audit/<root path>.jsonl`), never into the root, unless
  the host names a file with `EngineBuilder::audit_log`; and the verifier
  checks paths relative to the root.
- **Discovery** runs from the root as the CLI runs it from its project:
  skills, sub-agent personas, `.sven/knowledge/`, the project context file
  (`AGENTS.md` and friends) and the git summary in the system prompt.

Nothing is written to the process working directory, so one process can run
agents in many roots at once.

**How a path is judged.** `..` is resolved lexically (`a/../../x` is
`../x`), then symlinks are followed through the longest part of the path that
exists: a link inside the root that points outside it leads outside, and is
refused. A path that does not exist yet is judged by its nearest existing
ancestor, and a dangling symlink on the way is refused, because writing
through it would create its target wherever that is. The tool then operates on
the resolved path, not the string it was given. The rule is implemented once,
by `sven_tool_api::PathScope`, which the verifier also uses.

**A shell is not a sandbox.** The root confines the file tools and where a
command starts; it does not confine what a command does. `cat ../secret`
works, and so does anything else the process may do. An application that
needs containment runs the agent in a sandbox (a container, a VM, a
restricted user) and points the root at the directory inside it, or
substitutes a confined `shell` (below). The check is
also a point-in-time one: a process that swaps a directory for a symlink
between the check and the write is not defended against. Tools the
application registers with `EngineBuilder::tool` are its own and are not
confined.

**Delegated children inherit the root and the execution capability.** A
child (a `task` sub-agent, or a harness `delegate` or `parallel` child) runs
on the tool registry of the agent that started it, so the same scope binds
every path-taking tool it calls and it cannot be pointed at a path the parent
cannot reach. A tool registered with `EngineBuilder::tool` under the name of a
built-in (for example a `shell` that runs commands inside a kernel sandbox the
application controls) replaces that built-in for the agent and for all its
children. This is the contract for containment: the root confines the
in-process tools, and the application's own tool confines the process-spawning
ones; neither relies on detecting a violation afterwards. Both are pinned by
`crates/sdk/tests/it/project_root_children.rs`.

**Running commands in the application's own sandbox.** Setting
`Config::tools.launcher` to `[program, args...]` (in code; it is never read
from a configuration file) makes the built-in `shell` start `program args...
bash -c <command>` in the call's working directory instead of `bash -c
<command>`. Environment, process group, timeout, cancellation and output are
those of any shell call, and the exit status is the launcher's. A launcher that
runs the command elsewhere maps the working directory itself. A fork replays
its recorded shell calls through the engine's launcher. A launcher together
with `tools.confine` is refused by `EngineBuilder::build`: Landlock on the
launcher would confine the sandbox manager, not the command. Not available on
Windows. Pinned by `crates/tools-exec/tests/launcher.rs`.

Without a root, paths resolve against the process working directory as they
always have, the audit log goes to the user's state directory under the
working directory's path, and nothing is discovered.

**Where the audit trail goes.** By default every session run from one directory
appends to one shared file in the user's state directory. A host that runs
many sessions (a test suite, an embedding application with its own run state)
names a file with `EngineBuilder::audit_log(path)`: every agent and harness run
on that engine appends there instead, so the trail is kept with the host's run
and unrelated sessions do not contend for one lock. Pinned by
`crates/sdk/tests/project_root.rs`.
The CLI and TUI never confine their tools.

## Human gates

An agent's mode decides what it may do. Its engine's `ApprovalPolicy` decides
only whether an allowed call waits for a person:

- `ApprovalPolicy::Auto` (the default): every call the mode allows runs
  without asking anyone - shell and deletes included - and a decision a
  machine puts to a person is approved.
- `ApprovalPolicy::Manual`: every call that is not read-only - the agent's and
  its children's - is put to a human-gate handler as a `HumanGate::Approval`
  carrying the tool and its arguments, one call at a time. An engine under
  manual approval with neither a handler nor `park_approvals` does not build
  (`CallError::Precondition`): nobody could approve, and approving on their
  behalf is what manual approval rules out.

The handler gets every question the agent asks as a `HumanGate::Question` too:

```rust
let engine = Engine::builder()
    .approvals(ApprovalPolicy::Manual)
    .human_gates(|gate| match gate {
        HumanGate::Approval { run_id, approval_id, capability, prompt, call, reply_tx, .. } => {
            // `call` is the tool call it gates (name and arguments), if any;
            // `run_id` and `approval_id` say which run and which call this is.
            // Ask someone, reply now or later.
            let _ = reply_tx.send(policy_allows(capability, call.as_ref(), &prompt));
        }
        HumanGate::Question { prompt, reply_tx } => {
            let _ = reply_tx.send(answer_for(&prompt));
        }
    })
    .build()?;
```

`EngineBuilder::human_gates` is the handler of every agent of the engine. A
host that serves several sessions on one engine gives each agent its own with
`Agent::with_human_gates`, which takes the place of the engine's for that
agent (it is not part of the `AgentState`, so a resumed agent gets it again).
A gate also names its run: the `run_id` of a `HumanGate::Approval` is the
`run_id` of the `RunEvent`s of the same run, so a host with one handler can
route by it instead.

### What an embedded agent reads from the host

An agent's system prompt is `agent.system_prompt` of the engine's `Config` when
that is set (a role given to one agent overrides it), otherwise sven's own
prompt. An embedded engine reads no skills or sub-agents from the host user's
home directory (`~/.agents`, `~/.cursor`, ...): the agent is shaped by the
application and its project, never by whichever user runs the process. Skills
and sub-agents of the project root are still found. An application that wants
the `sven` application's behaviour calls `EngineBuilder::host_instructions(true)`.
Of the skills found, `EngineBuilder::skill_origins` keeps only those of the
kinds it lists (`SkillOrigin::Project`, `Ancestor` for a directory above the
project, `Home`, `System`, `Served`); any other is neither listed to the model
nor loadable. By default every skill found is kept.
The agent never opens the user's memory store either; register a tool for that.

### The user seat

When the counterpart is a whole conversation partner (a client, a student)
rather than a question, `sven_sdk::seat` puts it behind one `Seat` interface.
`LiveSeat` is a person on a line-based terminal; `SimulatedSeat` is an agent
played from a YAML `SeatSpec` (persona, goals, verbatim opening, hidden facts
with disclosure keywords, answer key, role-break phrases, seed). The answer key
is never given to the seat's model; it is only used to flag a reply that states
it. `seat::converse(&mut learner, &seat, max_rounds)` runs the conversation and
returns a `ConversationRecord`; `EngineBuilder::seat` answers the learner's
`ask_question` from the same seat. The learner cannot tell the seats apart. The
record carries `Provenance` (`live` with the consent and retention terms, or
`simulated` with spec id, spec hash and seed) and, for a simulated seat, the
`SeatChecks`: answer-key leaks, hidden facts told before they were asked for,
and role breaks, as counts per reply. Live records must be scrubbed before
training use (`Provenance::requires_scrub`) and never pooled with simulated
ones. The checks are deterministic: verbatim matches plus a token-overlap
paraphrase check (75% of a secret's content tokens in one window); synonyms and
inferences are not caught. See [ADR 0007](../adr/0007-user-seat.md).

The run waits for the reply, bounded by its cancel token and deadline. A gate
dropped without a reply never leaves it waiting: a question is answered with
`NO_USER_ANSWER`, and an approval is denied with the reason `handler_dropped`,
which the model reads like any other refusal ("a human did not approve it:
handler_dropped"). The SDK sets no deadline of its own - an embedding
application states the bound it wants with `RunOptions::deadline` (the headless
runner, by contrast, applies `agent.max_run_timeout_secs`, four hours by
default), so an application whose handler can stay silent should always give
its calls one. An approved call runs exactly as the model proposed it. A
refused call is answered in the conversation with the reason, so the next
request is valid for every provider and the model learns why.

Without a handler nobody is there to ask, and nothing waits for anybody: a
question is answered at once with `sven_sdk::tool::NO_USER_ANSWER` ("No user
is available to answer this question. Proceed on your best judgement and
state the assumption you made."), and the model carries on, naming its
assumption.

### Approvals that wait

A host that cannot answer on the spot - the person is away, the process is
restarting - parks approvals with `EngineBuilder::park_approvals` (under
`ApprovalPolicy::Manual`; no handler is needed). The run returns at once, ending
`RunConclusion::Waiting` with the approval in `outcome.approval`, and
`Agent::decide` continues it, also after a suspend and resume in another
process:

```rust
let outcome = agent.send("ship it").await?;
if let Some(approval) = outcome.approval {
    let state = agent.suspend();                 // store it anywhere
    // ... later, anywhere ...
    let mut agent = engine.resume(state)?;
    let outcome = agent
        .decide(approval.id, Decision::Deny { reason: "change freeze".into() })
        .await?;
}
```

An approval is for the one call it names (`approval.call`, with its arguments
exactly as proposed); the next call of the same kind is parked again. A host
that restarted finds what waits in the stored state alone, with
`AgentState::pending_approval`. `Decision::Approve` runs the call as proposed;
`Decision::Deny` does not run it and the model reads the reason. The run keeps
the `RunId` it had, and an approval is decided once: deciding another id, or
the same one again, is `CallError::Precondition`.

Only the agent's own calls are parked. A call made by a sub-agent started with
the `task` tool is still put to the handler (and refused without one): the
sub-agent does not outlive the run. A harness run puts its approvals to the
handler as well.

## Questions that wait

An engine built with `EngineBuilder::park_questions` parks a question the
model asks with `ask_question` (the coding and research presets offer it)
instead: the run returns at once, ending with `RunConclusion::Waiting` and
carrying the question in `outcome.question`. The answer may come from someone
else, much later, in another process:

```rust
let outcome = agent.send("start a web service").await?;
if let Some(question) = outcome.question {
    let state = agent.suspend();                 // store it anywhere
    // ... later, anywhere ...
    let mut agent = engine.resume(state)?;
    let outcome = agent.answer(&question.id, "Axum").await?;
}
```

The answer becomes the result of the call that asked, so the model reads it as
if it had been given on the spot. A parked run is neither a success nor a
failure; its trajectory carries no reward until it concludes.

## Bounded runs

`send` returns a `RunOutcome`: how the run ended (`conclusion`), the `reply`,
and the tokens it used (`usage`, `None` for a count the provider did not
report). `send_with` adds bounds:

```rust
let cancel = CancelToken::new();
let outcome = agent
    .send_with("fix the failing test", RunOptions::new()
        .cancel(cancel.clone())                  // cancel.cancel() from anywhere
        .deadline(Duration::from_secs(300))
        .max_output_tokens(20_000))
    .await?;
match outcome.conclusion {
    RunConclusion::Success => println!("{}", outcome.reply),
    RunConclusion::BudgetExhausted => { /* out of tokens or tool rounds */ }
    RunConclusion::Cancelled | RunConclusion::Timeout => { /* stopped from outside */ }
    RunConclusion::Waiting => { /* see outcome.question */ }
    RunConclusion::StoppedWithoutConclusion => { /* the last turn announced a call it never made; the reply is not an answer */ }
    other => { /* not produced by send */ }
}
```

`RunOptions::sampling` fixes the decoding of every model request of the run,
children's included: a `sven_sdk::model::SamplingParams` with temperature,
top-p, top-k and seed, each optional; `want_logprobs(true)` additionally asks
for the sampled token ids and log-probabilities, and `top_logprobs(k)` (which implies it) for the `k` most probable ids
and log-probabilities at every generated position. A provider that cannot return them refuses the request, and a
response without them fails the turn. A provider declares which
controls it honours (`ModelProvider::sampling_controls`): the driver registry
says what each API applies (every OpenAI-protocol server temperature and top-p;
brain, Google, Cohere and brain over D-Bus all four; Anthropic all but the
seed), and a server adds to that by naming more in its model listing
(`supported_parameters` or `capabilities`). A run that sets a control its
provider does not declare fails with `CallError::SamplingRefused`, which names
the controls, before anything is sent. With `model.sampling_best_effort: true`
the controls are sent anyway, the run warns once, and each step records them
under `extra.sven.sampling_unhonoured`; `extra.sven.sampling_honoured` lists
the controls that took effect (a seed the server echoes counts as honoured).
A provider of the application's own (`model_provider`) reads the controls
itself and declares all four unless it says otherwise.

A stop from outside says why in the trajectory: the aborted turn is filed as
`[aborted: <reason>]`. `cancel.cancel_with("repetition stop: ...")` gives the
reason; a plain `cancel()` reads "run cancelled by the caller", the deadline
"run deadline reached" and the output-token budget "output-token budget
reached". Only a person's Ctrl+C in the interactive session reads "turn
cancelled by user". (When the model had streamed text before it was stopped,
the trajectory keeps that text without the label.)

A bound that fires interrupts the model call in flight and cancels the turn;
the agent keeps the history and kernel state it had, so it can be sent to
again. The tool-round budget is `AgentConfig.max_tool_rounds`; a turn the
budget cut short still ends with an answer, and reports `BudgetExhausted`.

## Standing goals

`Agent::goal(command)` gives the agent a [goal](../guides/goals.md) it keeps
working toward: `GoalCommand::Set { objective, max_turns, check }` starts it,
and the run lasts until the goal is done, blocked, paused or out of turns
(within the run's bounds, as `goal_with` takes them). `Pause`, `Resume`,
`Clear` and `Check` steer it. The goal is kept with the agent's state, so
`AgentState::goal()` reads it without running anything and a later run
continues it. `max_turns` is `None` for the default of 20 turns,
`Some(TurnBudget::Limited(n))` for `n` (1 to 500) or `Some(TurnBudget::Unlimited)`
for no limit; the `Goal` it produces records `max_turns: Option<u32>`, `None`
meaning unlimited (JSON `null`).

```rust,ignore
use sven_sdk::{GoalCheck, GoalCommand, GoalStatus, TurnBudget};

agent.goal(GoalCommand::Set {
    objective: "the parser tests pass".into(),
    max_turns: Some(TurnBudget::Limited(20)), // or Some(TurnBudget::Unlimited)
    check: Some(GoalCheck { argv: vec!["cargo".into(), "test".into()], timeout_secs: 600 }),
}).await?;
assert_eq!(agent.state().goal().map(|g| g.status), Some(GoalStatus::Completed));
```

## Typed model-driven methods

A `Method<T>` is a contract: instructions, a return type, and the limits on
obtaining it. The caller supplies typed input and gets a validated `T` back.

```rust
let triage = Method::<Triage>::new("triage")
    .role("You triage bug reports for a Rust systems project.")
    .task("Classify the report. Be conservative.")
    .max_repairs(2)
    .postcondition(|t: &Triage| {
        if (1..=5).contains(&t.severity) { Ok(()) }
        else { Err(format!("severity must be 1-5, got {}", t.severity)) }
    });

let result: Triage = engine.call(&triage, &report).await?;
```

The schema the model is constrained by is **derived from `T`** rather than
written by hand, which is what stops the description the model is given from
drifting away from the type the caller actually receives.

`Engine::call` is the lightweight form - no instance state, nothing accumulates
between calls. `Engine::agent_for(&method)` returns an `Agent` whose successive
calls build on each other.

### Strategies

| Strategy | Machine | For |
|----------|---------|-----|
| `Predict` (default) | `predict` | Interpretation without investigation: classification, extraction, assessment. **No tools at all.** |
| `Investigate` | `agent` | Work that must find things out first - reading, running, searching - before it can answer. |

Strategy is configuration, not a call-site argument: the same `Method` and the
same call site work either way. A cheap model can serve a narrow classification
while a stronger one investigates, without either contract changing.

### Correction is bounded, and failures keep their kind

A rejected answer stays in the thread and the diagnostic is appended after it,
so the model sees what it got wrong rather than being asked again from a clean
slate. An answer longer than `REPAIR_EXCERPT_BYTES` stays as its head and tail
with the omitted length between them, so a correction costs a bounded part of
the context however long the reply was; the agent's record keeps it whole.
`max_repairs` bounds this; zero means the first answer is the only one.

Three outcomes, deliberately not collapsed into one:

| Outcome | Means |
|---------|-------|
| `CallError::Invalid` | No answer could be read as `T` at all - a structural failure |
| `CallError::Postcondition` | Well-formed, but broke an invariant the type cannot express |
| `CallError::Infrastructure` | The kernel or provider failed. **Not** a model mistake |
| `CallError::Stopped` | A bound given with `call_with` stopped the call: cancelled, out of time or out of tokens |

`call_with(method, input, RunOptions)` bounds the whole call: the deadline and
the output-token budget are shared by every correction attempt, and cancelling
stops whichever attempt is running. `sven_sdk::schemars` is the schema crate a
return type derives `JsonSchema` from, at the version the SDK uses.

The first two are different evidence. A postcondition failure proves the model
understood the shape it was asked for and got the *content* wrong; an `Invalid`
proves nothing of the sort. A structurally valid object can still carry a
fabricated citation, which is why return-type validation and postconditions are
separate checks rather than one.

## Declaring an agent as a trait

`#[agent]` turns a Rust trait into an agent type. The role is the trait's
documentation, each task is its method's documentation, and each schema is
derived from the method's return type.

```rust
/// You are a meticulous Rust reviewer who never speculates.
#[sven_sdk::agent]
trait Reviewer {
    /// Assess the change for correctness risk.
    async fn assess(&self, change: Change) -> Assessment;

    /// Whether this may merge unattended. Policy, so it is code.
    fn may_merge(&self, a: &Assessment) -> bool {
        a.risk < 50
    }
}

let mut reviewer = Reviewer::new(&engine);
let assessment = reviewer.assess(change).await?;
```

**A method with a body is deterministic; a method without one is model-driven.**
That is the whole split, expressed as something the compiler already tracks -
no marker attribute to forget and no second list to keep in sync. A model-driven
method becomes `async fn … -> Result<T, CallError>`; a method with a body is
emitted unchanged and never reaches the model.

The generated type owns an `Agent`, so it suspends and resumes like any other:
`new`, `resume`, `suspend`, `state`, `events`.

Parameters are passed to the model as a named object (`{"change": {…}}`) rather
than positionally, so the model is told what each value *is*. A trait or method
without a doc comment is a compile error: a model told only a method's name has
been told almost nothing, and failing at build time is better than discovering
it in an answer.

### Why the repair loop is in the SDK, not in a machine

A pure transition cannot deserialise a candidate into the caller's return type -
the machine has no idea what that type is. So the `predict` machine does one
thing: it runs a constrained, tool-free turn and records the raw candidate.
Validating it, and deciding whether to spend another attempt, belongs to
whoever declared the return type.

This is not a second agent loop. The SDK posts messages and reads replies, the
way any surface does; it does not stream from the model or dispatch tools. The
one agent loop is still the kernel's.

## Searching over candidates

`sven_sdk::search` is a generic search facility. It is a library beside the
state machine, not a machine in it: it owns no agent loop and no model call.
You give it:

- an initial candidate (any `Clone + Serialize` value: a harness document, a
  prompt, a patch);
- a `Proposer` that derives a new candidate from a parent and reports what the
  proposal cost in tokens;
- a `CandidateEnvironment` that provisions an isolated environment for one
  candidate, runs it within `EvalLimits`, and returns a `SearchEvaluation`:
  `terminal` (the verifier's `VerifierVerdict`, or none), `utility` (a finite
  dense score), named `signals`, `tokens` and the `TrajectoryRef`s of the sven
  runs it made. The frozen task is whatever the environment was built over;
- a `SearchBudget` (`max_evaluations`, optional `max_tokens` and `max_wall`,
  `stop_on_verified`) and a seed.

`search(Strategy::BestOfN | Strategy::SimulatedAnnealing { initial_temperature,
cooling }, ...)` evaluates candidates one after another, or, for best-of-N with
`SearchBudget::parallelism` above 1, that many at once: proposals are still drawn
in index order, so the trace does not depend on how evaluations interleave, and
the token and wall budgets are checked between batches. Annealing is sequential
(its next candidate depends on the last). `sven_sdk::compile_harness(yaml)` checks
a harness document a program wrote, as loading it would, without an engine. Best-of-N proposes
every candidate from the initial one; annealing is a Metropolis walk (an
improvement is always accepted, a worse candidate with probability
`exp(delta / T)`, `T` cooling geometrically). The same seed reproduces the
search when the proposer and environment are reproducible.

The utility guides; the verifier decides. `SearchReport::best_verified` is the
verified candidate with the highest utility and is `None` when nothing passed,
however high the utility got; `best_utility` may be unverified partial credit
and must not be reported as success. `SearchReport::trace` holds every
candidate, its evaluation and its proposal cost in order, which is how the
winning candidate is traced back to the trajectories that justify it.
`SearchMetrics` reports evaluations, verified evaluations, evaluations to the
first verified candidate, solved per evaluation, tokens, wall time and
diversity (distinct candidates over evaluations). A candidate that crashes or
times out is a result (a failed verdict and its floor utility); an `Err` from
the environment or proposer, or a non-finite utility, aborts the search.

**Independent attempts.** k attempts at one task, each in a workspace of its own,
are a best-of-N search whose proposer gives back the task itself (numbered by
`ProposalStep::index`, which can also choose the attempt's seed), with
`max_evaluations: k` and `stop_on_verified: false`, and an environment that
builds each attempt an engine over a fresh directory (`EngineBuilder::project_root`),
runs it and verifies the result there, outside the agent. `SearchReport::trace`
then holds every attempt with its verdict, utility and trajectory references, in
order, so the host's own selector chooses among all of them; the same seed gives
the same attempts (`crates/sdk/tests/it/attempts.rs`).

Validation (`crates/sdk/tests/it/search.rs`): a hidden 24-bit string with the
fraction of matching bits as partial credit and an all-bits-match verifier.
From the all-zero candidate with single-bit-flip proposals, 20 seeds and a
budget of 1000 evaluations, annealing (`initial_temperature` 0.05, `cooling`
0.995) verified a solution in 20 of 20 searches, 5425 evaluations in total
(mean 271), and best-of-N in 0 of 20 (20000 evaluations spent, utility rose
but nothing verified). This is a check of the facility on a toy with a known
solution, not a claim about real tasks.

## Evaluating a model on a fixed panel

`sven_sdk::evaluation` evaluates one model on a fixed list of tasks, so an
embedding application that trains a model can evaluate each checkpoint the same
way and compare the reports. A `Panel` is built from `PanelTask`s (an `id`, a
harness `document` and its `inputs`); it is refused when it is empty, two tasks
share an id or a document does not compile. `Panel::digest` names what it asks
(each task's id, plan digest and inputs, in order), so two reports with the same
digest evaluated the same tasks.

`Engine::evaluate(&panel, RunOptions::new)` runs every task on the engine's
model, one after another, each under a fresh set of run options (a deadline is
per task), and returns a `PanelReport`: the panel's digest and one
`TaskEvaluation` per task, in panel order, with its `TaskVerdict` and the run's
trajectory, whose requests name the model that answered. The verdict is the
harness's own: `Passed(value)` when the plan reached its `return`, `Failed {
code, message }` when it reached its `fail` (a `gate` that refused is
`gate_failed`), `Stopped` when a bound ended the run first, and `Error` when the
task could not run (its document did not load, its inputs were refused, the run
errored). A task that failed or could not run is reported, never dropped, and
only `Passed` counts in `PanelReport::passed`. Verification is whatever the
task's document does: a `gate` step runs a command, so the model's claim decides
nothing.

Which checkpoint is evaluated is the application's choice, made when it builds
the engine (its model provider); the panel owns no scheduler, checkpoint store
or training loop. One engine may evaluate a panel more than once.

## Memory

`sven_sdk::memory` re-exports the store contract (`MemoryStore`, `AccessContext`,
`Embedder` and the rest of `sven-memory-api`), the bundled `HashingEmbedder`
and `SemanticMemoryTool`, and, with the `sqlite-memory` feature,
`SqliteMemory`. `MemoryScope::new(store, access, space)` binds one agent to one
space of a store as an `AccessContext` allows; the store applies the grant
inside its own queries, so one store can serve many agents without them seeing
each other's memory. `MemoryScope::frozen` pins the scope to the content the
space has now, read-only, so an evaluation recalls from one memory.
`Agent::with_memory` gives an agent its scope; its `semantic_memory` tool
replaces one of the same name the engine registers. See
[Memory](../concepts/memory.md).

## Sharing, and what is actually shared

`EngineBuilder::model_provider` is what makes many agents affordable. Without
it, each session constructs its own provider from config, which means a fresh
HTTP client and connection pool per turn. It is also the seam a metering or
gateway wrapper hangs off: wrap the provider once and no agent can reach the
model unwrapped.

A provider built with `from_config_probed` also holds what its local server
reports serving: the model's context window and applied adapter. Shared, it is
probed once and refreshed on a short TTL for every agent at the same time, so
a hot-swapped adapter is seen by all of them. Per-turn providers each probe at
the start of their session instead. See
[Local model discovery](configuration.md#local-model-discovery).

Agents on one engine share those resources and **nothing else**. Histories are
per-instance; one agent cannot see another's conversation.

## Extending sven from outside it

A framework whose capabilities can only be added by editing it is not a
framework. Both extension points take types defined in *your* crate.

### A tool of your own

```rust
let engine = Engine::builder()
    .tool(Arc::new(StockPrice))   // repeatable
    .build()?;
```

Registered on top of the built-in set, so the agent keeps everything it already
had. From then on it is permission-gated and audited exactly like a built-in:
`kernel_capability()` (required: the widest effect any call has) decides
which bucket the kernel gates it under, and `call_capability(args)` refines
it per call for a tool whose actions differ in effect: the agent's mode
decides whether that bucket may run at all, and nothing asks a person unless
the policy requires approval for it, one call at a time. `default_policy()`
applies where a host's permission requester fronts the registry directly
(the ACP server's IDE prompt): `Ask` puts the call to the host, `Deny` never
runs it. Declaring the capability honestly is what
keeps the permission model meaningful - a tool that reaches the network and
claims otherwise has disabled a guarantee for everyone.

Caller-supplied tools are registered last, so a deliberate shadowing of a
built-in name wins. Silently ignoring it would be the more surprising choice.

Everything needed to implement one is re-exported from `sven_sdk::tool`, so an
application never names a kernel crate.

### A machine of your own

```rust
let engine = Engine::builder()
    .machine("echo", Box::new(|| Box::new(Hsm::new(EchoMachine::new()))))
    .build()?;

let mut agent = engine.agent("echo");
```

The kernel drives it exactly as it drives the built-in machines: permissions,
audit, and suspend/resume all apply. Registering an existing mode name replaces
it; registering a new one extends the registry rather than replacing it.

**Implement `all_states()`** or agents running your machine cannot be suspended
or resumed - see [resumable-agents.md](../internals/resumable-agents.md).

`sven_sdk::machine` re-exports `Machine`, `Reaction`, `Context`, `Effect` and
the rest of what an implementation needs.

## When a step ends

A step ends when the kernel has nothing left to do, not when a model turn
completes. Those coincide for a machine that drives the model, but a machine
that answers from its own state never completes a turn at all, and waiting for
one would hang forever.

`ErasedRuntime::capture` is served only once the event queue has drained, which
makes it exactly the "nothing left to do" signal. `Agent::send` races it against
the observation stream, preferring observations so that a model turn still ends
on `TurnComplete` with its text collected.

## Approval policy

No run ever waits for a person the application does not provide: under the
default `ApprovalPolicy::Auto` nothing is asked, and a question without a
handler is answered at once. `ApprovalPolicy::Manual` is the one way to put
calls to a person, and it requires a handler to put them to.

## Errors keep their identity

`CallError` separates a caller mistake (`Precondition`), a state that cannot be
resumed (`Resume`), and a transport or kernel failure (`Infrastructure`).
Retrying and paging someone are not interchangeable responses, and an outage
must never be reported as the model having answered badly.

A model that simply answers poorly is not an error at all - it is the reply.

## Observing a run

`Agent::events()` yields the same `SessionEvent` values the TUI and the
headless runner consume, so a custom surface renders progress without naming a
kernel crate. It is an `EventStream`: a `Stream` of `RunEvent`s (and
`recv().await` for a plain loop), each carrying

- `run_id`: the run the event belongs to. A message starts a run; an answer or
  a decision continues the run it resumes.
- `seq`: its place in the agent's stream. It only grows, over every run of the
  agent and across a suspend and resume (the counter is part of the
  `AgentState`), so a host that stores events can order them.
- `event`: the `SessionEvent`.

Subscribe before calling `send`; a stream created afterwards sees only what is
still buffered.

The buffer is bounded (1024 events per subscriber) and a run never waits for a
subscriber. One that falls behind is told, not left guessing: where events were
lost the stream carries `SessionEvent::EventsDropped { count }`, which takes the
`seq` of the first event it stands in for, so the event after it follows the
last lost one. The same marker is inserted when the kernel's own observations
outrun the run's loop. An application that must see every event resynchronises
from the agent's conversation on a marker: `Agent::trajectory()` is built from
what the kernel holds and is complete whatever the stream dropped.

`SessionEvent` is `#[non_exhaustive]`: match it with a wildcard arm, and a
variant added later breaks nobody.

sven logs through `tracing` (targets `sven_*`). The SDK installs no
subscriber: the application's own subscriber, whatever it is, receives them.

## Trajectories

`Agent::trajectory()` exports what the agent did as an ATIF document
(`sven_sdk::atif`): every message, every tool call with its result, the model
and the tool definitions it was offered. It is built from the agent's record of
the whole conversation, checked against the conversation the kernel holds, so it
is complete even when progress events were dropped, and a resumed agent exports
the same document. It carries no reward: whether the work was right is for a
verifier to decide. What each step records about how it was decoded (prompt and
sampled token ids, log-probabilities, seed, adapter and checkpoint digests) and
how a run is journaled, reproduced and embedded under a parent is in
[Training-grade trajectories](../internals/trajectories.md).

An agent step is one model response: its reasoning and text, the tool calls
it made together, and the results of exactly those calls. The response that
follows the results is the next step, so `user -> call A -> result A -> calls
B, C -> results B, C -> final text` exports as one user step and three agent
steps (A with its result, B and C with both results, the text), and each model
request's tokens are on the step of the response it answered. A consumer that
trains on turns reads the model's turn boundaries from the steps.

What the document says about the model's view of the run:

- **Compaction.** When the conversation outgrows the model's context the
  kernel replaces its front with a summary. The record keeps every message the
  compaction replaced, and each compaction is a `System` step with
  `extra.context_management` (`type: "compaction"`, `boundary: "replace"`) and
  the token counts under `extra.sven`, placed where it fired. A trajectory with
  such a step is not what the model saw as one conversation, and a consumer that
  trains on whole conversations excludes it. (A run whose observation events
  were dropped falls back to the kernel's thread, which holds only what survived
  each compaction; its compaction markers then lead the document.)
- **Run profile.** A run under a fixed [run profile](../guides/run-profiles.md)
  records its version in `agent.extra.sven.profile` (`compact/3`); a run under
  `default` has no such key.
- **Tools.** `agent.tool_definitions` are the schemas the model's requests
  carried in the agent's last step: the machine's named tools, else the tools
  registered for its mode. A tool the mode filters out, or that `Toolset` or
  configuration disabled, is absent.
- **Malformed tool calls.** A call whose arguments were not valid JSON, even
  after repair, is not run: the model receives an error result saying so. Its
  `arguments` are `{}`, and the step's tool call also carries the model's text
  in `extra.raw_arguments` and `extra.unparsed_arguments: true`. The
  conversation replayed to the model keeps `{}`; only the exported record has
  the raw text. Only the call that failed is marked, even when the server gave
  several parallel calls the same id (they are made distinct).
- **Gate decisions.** A step that made a call the permission gate decided
  about carries `extra.sven.gate`: `{"schema": "sven.gate.v1", "decisions":
  [...]}`, one entry per such call. An entry has `decision_id` (the id of the
  approval request), `call_id` (the call's `tool_call_id` in the same step),
  `capability`, `policy`, `decision` (`approved` or `denied`), `decided_by`
  and, when whoever decided said, `reason`. `decided_by` is `human` (a person
  answered through the gate), `auto` (the session approves on its own, or a
  rule pre-approves the call), `handler_dropped` (the holder of the gate went
  away without answering and the call was refused, reason `handler_dropped`),
  or `policy` (the permission policy decided, nobody was asked). `policy` names
  the rule that routed the call: `state_allow_set` (the capability is not
  permitted in the current state), `requires_approval`, or `allowed`. A call
  the policy let through unasked has no entry unless the check below found
  something. An approval still parked is not a decision yet and has no entry
  until `Agent::decide` answers it.
- **Argument violations.** Before a tool runs, its call's arguments are
  checked against the tool's parameter schema with a deterministic JSON Schema
  validator. Each way they disagree is a `violations` entry on the call's gate
  record: `path` (a JSON Pointer into the arguments), `rule` (the schema
  keyword that failed, such as `required` or `type`) and `message`. The check
  only observes: the call still reaches the tool, which answers a bad argument
  in its own words. A violating call the policy let through unasked is
  recorded as `approved` by `policy` under the rule `allowed`. Calls refused
  at the gate never reach the tool and carry no violations.
- **Memory use.** The `semantic_memory` tool (added with
  `Engine::builder().tool`) reports every recall; any other tool that reads
  from memory reports what it returned with
  `sven_sdk::tool::record_memory_retrieval`, called from inside its
  `execute`. The step that made the call carries `extra.sven.memory`:
  `{"schema": "sven.memory.v1", "retrievals": [...]}`, each retrieval with
  `call_id`, `query`, `space_ids`, `generation_id`, `snapshot_id` (if any) and
  `results`, each result with `unit_id`, `revision`, `anchor`, `score`,
  `rank` and `inserted` (whether it was put into the model's context). The
  executor fills in `call_id`. The tool must record before it hands work to a
  task of its own.
- **Skill use.** The step whose `skill` call loaded a skill carries
  `extra.sven.skill`: `{"schema": "sven.skill.v1", "loads": [...]}`, each load
  with `call_id`, `command`, `version` (the frontmatter's, if it declares one),
  `origin` (where it was found: `system`, `home`, `project`, `ancestor` for a
  directory above the project or home, or `served` by the host) and
  `skill_md_sha256`, the SHA-256 of the `SKILL.md` bytes that were loaded,
  as 64 lowercase hex digits. The digest, not the version, identifies the
  revision the model was given; a skill's bundled files are not part of it. A
  load that failed (no such skill, an unreadable file) has no entry.
  `validate_trajectory` refuses a digest of any other form.
- **Tool durations.** The step that made a call that ran carries
  `extra.sven.timing`: `{"schema": "sven.timing.v1", "calls": [...]}`, each
  entry with `call_id` and `duration_ms`, the wall-clock time in milliseconds
  (fractional, finite, not negative) from the executor starting the tool to the
  tool's outcome: a result, a failure, or the executor's watchdog aborting it.
  Time spent waiting for an approval is not part of it. A call that never ran
  (the gate refused it) and a call still parked on a question have no entry.
  `validate_trajectory` refuses an entry that names a call of another step or
  carries a negative or non-finite duration. ATIF itself stays at v1.7: the
  figure lives under sven's `extra` namespace like the other records, and a
  record's `schema` string versions its shape, so a reader refuses a version it
  does not know.
- **Guarantees.** Both records are filed from the kernel's conversation store,
  not from progress events, so a subscriber that lagged cannot lose them; they
  persist in `AgentState`, so a resumed agent exports them again. A reader
  refuses a `schema` it does not know. `sven_sdk::atif::validate_trajectory`
  checks both records: their shape, their schema versions, and that every
  `call_id` names a call of the step that carries them.
- **Not recorded.** The system prompt (the kernel regenerates it every turn),
  reasoning text, sampling parameters and per-step token metrics are not in the
  document.

```rust
let trajectory = agent.trajectory();
sven_sdk::atif::persist::write_trajectory_atomic(&path, &trajectory, None)?;
```

## Records of what an application did

An application that records more than the conversation (checks it ran,
decisions it took, files it changed) keeps those records in the log format
sven's own audit trail uses: `sven_sdk::chain` is a hash-chained, append-only
JSONL log. `append_chain` serialises writers across threads and processes,
chains from the tip on disk and repairs a torn final line; `verify_chain`
reports an edited, reordered, inserted or deleted record. It detects
accidental corruption and non-adaptive tampering, not an adversary who can
rewrite the whole file.

```rust
use sven_sdk::chain::{append_chain, verify_chain};
append_chain(&path, vec![serde_json::json!({"kind": "check", "ok": true})])?;
assert_eq!(verify_chain(&path)?, 1);
```

## Which definitions were in effect

`sven_sdk::workspace` lists the Markdown subagents, skills and commands that
apply in a project, by the rules the interactive sessions use (a project's own
definitions override those of its parent directories and of the user's home).
An application that runs an agent can record their names, files and contents
with its result, so a later reader knows which definitions produced it.

```rust
let agents = sven_sdk::workspace::discover_agents(Some(&project_root));
```

## Forking a recorded transcript

A session normally starts clean. `Engine::fork` starts one from a recorded
transcript and the workspace an agent had reached, so another model can
continue the same tool loop:

```rust
use sven_sdk::fork::{Fork, RecordedState};

// At record time: the transcript the model was shown and the tree it left.
let recorded = RecordedState::of(&agent.state().transcript(), &tree)?;

// Later, on an engine built with the teacher's provider and the fresh tree as
// its project root (the same toolset and tools the recorded session had):
let mut teacher = teacher_engine
    .fork(&Fork::new(transcript, &fresh_tree, recorded))
    .await?;
teacher.continue_with(RunOptions::new()).await?;
```

The fork replays every recorded tool call, in order, through the tools the
engine offers (held to `tools.disabled` and `tools.only`, as its sessions
are), into the fresh workspace, and compares each observation with
the one the transcript recorded (after the same error marking and repeat note
the tool executor applies). It is refused with a
`ForkError` naming the first disagreement when a replayed observation differs
(`ResultMismatch`; `RecordedCut` when the recording holds a result that an
older sven cut to a cap, which cannot be replayed whole), the workspace it leaves does not hash to the recorded
digest (`WorkspaceMismatch`), the visible transcript does not hash to the
recorded one (`TranscriptMismatch`), or a recorded call cannot be replayed
faithfully (`UnknownTool`, `Unreplayable`, unpaired calls). A refused fork
returns no agent.

`Agent::continue_with` asks the model for the conversation's next turn without
adding a user message, which is what makes the continuation the recorded
conversation's own. `workspace_digest` hashes a tree's paths and contents and
ignores `.git` and `.sven`; `transcript_digest` hashes the transcript's
canonical JSON. A recorded transcript may open with one `Turn::System`, which
becomes the agent's role and therefore its system prompt on the continuation.

## The state's format

An `AgentState` names the format it was written in (`AgentState::version`,
`AgentState::CURRENT_VERSION`). A state written before states were versioned
reads as version 0 and resumes: the fields a newer format added start from
their defaults (the event numbering at zero, no parked run, no call durations), and it is written
back as the current version. A state from a newer format than the build
reads is refused by `Engine::resume` with `CallError::Precondition` instead
of being resumed wrongly.

## Where the state comes from

`AgentState` carries the conversation history and a kernel `Snapshot`. The
snapshot is taken through `ErasedRuntime::capture`, which is served only once
the kernel's event queue has drained - so it always shows the machine at rest
rather than part-way through a turn.

That guarantee leans on a documented ordering: the inward completion event is
posted *before* the outward `TurnComplete` that tells a caller the turn is
over. The turn executor keeps it for the machines whose turns it ends, and a
machine that ends its own turns (the reactive agent) announces `TurnComplete`
only from the transition that processed that event. The completion event is therefore already queued ahead
of any capture request, and the capture is served after the machine has
processed it. Without that ordering a snapshot could catch the machine mid-turn,
and resuming from one would land in a state that ignores the next user message -
intermittently, which is the worst way for it to fail.

## Configuration

An engine built without an explicit config uses `Config::default()`, not the
user's configuration file. An embedded agent should not silently inherit
whatever happens to be on the host's disk; a caller that wants the file loads it
with `sven_sdk::config::load` and passes it to `EngineBuilder::config`.

## Harnesses

A harness is an agent workflow written in YAML (tasks, trusted gates, bounded
repair, loops over a frozen backlog and imported workflows).
`Engine::load_harness` compiles one offline, `Harness::start` returns a
`HarnessRun` whose `execute` reaches a verdict or a bound, and a stopped run
leaves a serializable `HarnessCheckpoint` that `Harness::resume` continues. A
run can also be recorded (`with_recording`), replayed offline
(`Harness::replay`), exported as a trajectory and counted per step. The
language, the authorization model and the full API are in
[harnesses.md](harnesses.md); the command line is `sven harness`
([Harnesses](../guides/harnesses.md)).

For a workflow the run adds: `in_workspace(dir)` roots one run's
tools and gates in a directory (one engine serves many concurrent runs);
`with_artifact_resolver(resolver)` resolves its `artifact` inputs to local
files (an async `ArtifactResolver`, such as `ArtifactDirectory`);
`with_artifact_publisher(publisher)` stores the files of its `publish` steps
as verified versions (an `ArtifactPublisher`) before the run goes on;
`on_item_checkpoint(sink)` hands a durable checkpoint to the host each time an
item of a `for_each` finishes (an `ItemCheckpoint`: task, item, checkpoint); `EngineBuilder::model_role`
maps the roles a document names to providers; `corrections()`,
`refused_messages()` and `trajectory()` read what the run did after it ends;
`load_harness_from_str` takes a package (a bundle that carries imports) and
registers it whole; `sourced_trace` reads a trace in the author's terms.

## Examples

`crates/sdk/examples/` holds runnable programs, one concept each:

| Example | Shows |
|---------|-------|
| `classify.rs` | A typed method with no agent instance |
| `suspend_resume.rs` | Advance one step, persist, free, resume |
| `watch_events.rs` | A custom surface built from the event stream |
| `verified_workflow.rs` | Deterministic orchestration around model judgement, where a code-level check can reject the model's claim |
| `declared_agent.rs` | An agent declared as a trait, with the deterministic/model-driven split |
| `custom_tool.rs` | Giving an agent a capability the kernel has never heard of |
| `capture_run.rs` | Prompts run against an OpenAI-compatible endpoint with sampling and sampled-token capture on, writing the ATIF trajectory |

## The CLI on the SDK

`sven agent step` is the shell-level form of the same lifecycle:

```sh
sven agent step --state ./review.json "read src/lib.rs and summarise it"
sven agent step --state ./review.json "now list its public types"
```

Each invocation is a separate process. It loads the agent from the state file,
advances it by exactly one step, persists, and exits - nothing of the agent
survives between the two commands except the file.

It is built on `sven-sdk` rather than on `RuntimeBuilder`, which makes it the
working proof that the published surface is sufficient: if `sven agent step`
cannot do something, neither can anyone else's application. Its contract is
pinned by `tests/e2e/basic/16_agent_step.bats`.

A state file that exists but cannot be parsed is an error, not a fresh start.
Silently discarding a conversation would surface much later, as an agent that
had inexplicably forgotten everything.
