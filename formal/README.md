# Formal models

Machine-checked models of the parts of sven whose correctness argument is
otherwise only a comment and a handful of example transitions.

Run them with `make test/formal` (`test/formal/tla` for the TLA+ models,
`test/formal/lean` for the Lean proofs). It is not part of `make check`: the
models need a JRE and a 2 MB download, the proofs a pinned Lean toolchain,
and `check` is the inner loop.

## What this is for

`crates/hsm` is the whole of sven's control flow. Every agent loop, every
permission decision and every audit record is downstream of it, so the parts
of it that are true "for all states and all events" are exactly the parts a
test cannot reach. A test shows that the transition its author thought of
does the right thing. It cannot show that no reachable configuration and no
event produce a state the machine was never supposed to be in. That second
statement is what these models are for.

Three rules keep the suite honest.

**Every model names the code it models.** A model that has drifted from the
implementation is worse than no model, because it still passes. Each spec's
header says which file it is a model of and which claim in that file it is
checking, so drift is at least visible to anyone editing either side.

**Some models are supposed to fail.** Where the code made a design choice with
a plausible alternative, the spec is parameterised by that choice and run both
ways: once as written (must pass) and once as the rejected alternative (must
fail, on a named property). `formal/run-tla.sh` checks both outcomes. A suite
in which everything passes cannot tell you whether it is checking anything.

**A gap is checked in, not left implied.** Where a model finds a property the
code does not satisfy and closing it is real work, the failing configuration
stays in the suite as a `gap:` entry. It is reported as `ok (GAP)`, separately
from a rejected design, and the runner tells you to promote it the day it
starts passing. `Submachine.tla`'s `NoOrphanedChild` is the one today.

A third kind is kept apart from both: a `tradeoff:` entry is a property the
code gives up ON PURPOSE, priced by a sibling configuration that shows what
keeping it would cost. It is reported as `ok (COST)`. A gap that starts
passing is progress; a trade-off that starts passing means somebody changed
the design and should say so.

## What is checked today

### `Hsm.tla` -- the engine's configuration is always the ancestor chain

Models `crates/hsm/src/dispatch.rs`: the two-phase engine every sven agent
loop runs on. Phase 1 walks the `Super` chain from the active leaf until some
state handles the event; phase 2 exits from the active leaf to the least
common ancestor of the handling state and the target, fires the transition
action, enters down to the target, and drills through composites' `Init`
transitions.

The property that holds all of it together is one line: between dispatches,
the set of states the machine is inside is exactly the active leaf and its
ancestors, each entered once and exited once. Nothing in the code computes
that set -- which is the point. It is what a caller believes when it reads a
state label, and the algorithm has to earn it on every path.

Checked: `TypeOK`, `ConfigurationIsTheAncestorChain`,
`EachStateEnteredAndExitedOnce`, `CommonAncestorUndisturbed` (a transition
between two states under a shared ancestor does not exit and re-enter it),
`SelfTransitionRestartsItsState`, `EveryEventResolves` (every state/event pair
ends in a transition, an internal transition, or an explicit refusal -- nothing
falls off the top of the hierarchy undefined), `NoDeadEnd`,
`RestsWhereItCanRun`, and `DispatchTerminates`.

Assumed, because `Machine`'s contract states it and the engine
`debug_assert!`s it: `superstate` reaches the root from every state, so the
phase-1 walk and the exit walk terminate. A machine that violates that hangs
the engine before any property here has anything to say. The `Init` drill is
deliberately NOT assumed well formed -- see below.

The model found two things.

**The `Init` drill had no bound.** `drill_into_composites` re-dispatches `Init`
to whatever state it just entered and follows the answer. Nothing in
`Machine`'s signature constrains an `Init` target to a descendant, so two
states whose `Init` name each other spin in that loop forever -- inside the
runtime's single consumer task, so the agent stops answering with no error, no
log line and no way back. The engine now stops at a state it would enter twice
in one drill (and `debug_assert!`s, because it is a contract violation).
`HsmUnguardedDrill.cfg` is the loop as it was; `HsmGuardedDrill.cfg` is the
same malformed machine with the guard. The guarded run deliberately checks
only termination: a machine whose `Init` names a non-descendant has already
broken the hierarchy contract and the guard does not promise to repair it,
only to turn a hung agent into a wrong state.

**A snapshot could be resumed into a composite.** `Machine::all_states()`
enumerates composites too, because coverage tooling needs them, and
`restore_in_place` accepted anything it enumerated -- so a session could be
resumed into `Session` rather than into `Idle` or `Generating` beneath it. A
running machine never rests there: every dispatch drills past a composite into
a substate. Resumed into one, the substate's entry action has not run and
every event the substates handle is ignored, so the agent sits in the
superstate answering nothing. `restore` now refuses with
`RestoreError::CompositeState`, and `ErasedMachine::all_state_labels` reports
only what can actually be resumed. `HsmRestoreAnyState.cfg` is the old
behaviour.

`HsmExitFromSource.cfg`, `HsmLcaShortcut.cfg` and
`HsmLocalSelfTransition.cfg` are the three rejected designs: exiting from the
handling state rather than the active leaf, taking the source's parent as the
LCA, and treating a self-transition as local. Each must fail on its own named
property.

Deliberately not modelled here: effect *payloads*. `Effect`s are values a
transition returns, so within the engine an effect is emitted exactly once per
dispatch, in exit/action/entry/init order, and a transition has no way to
observe its own effect's result -- results arrive later as `Event`s, through
the queue, which is the separation `sven-kernel` enforces by construction
rather than by argument. What happens to an effect after the engine returns it
is `EffectDelivery.tla`, below.

### `Submachine.tla` -- a child hands control back exactly once

Models `crates/hsm/src/submachine.rs::Submachine`, the kernel's composition
primitive: while a child is installed every event goes to the child first,
what the child does not handle bubbles to the parent, and a child that reaches
its terminal state is dropped and announced as
`InternalEvent::SubmachineCompleted`.

The module's own doc states the promise: "When the child reaches its terminal
state, the parent is notified and the child is dropped." The word doing the
work is WHEN. The host looks for completion in exactly one place -- after
routing an event -- so the promise holds only if every way a child can become
terminal passes through that place. One does not: `instantiate_child` runs the
child's `init` and then asks nothing, so a child whose initial transition
lands in its terminal state (a factory asked for a step whose work turns out
to be done) was installed as if it were live. The parent was never told, and
the next event -- if one ever came -- was dispatched into a machine that had
already ended. `instantiate_child` now checks.

Checked: `TypeOK`, `NotifiedAtMostOnce`, `TerminalChildIsNotLeftInstalled`,
`NoEventReachesAFinishedChild`, `CompletionReachesTheOwner`.

**`SubmachineParentLeaves.cfg` is a tracked GAP, not a rejected design.**
`Submachine` records no link between a child and the parent state that owns
it, so a parent that transitions away leaves the child installed and still
FIRST in line for every event -- a machine belonging to a state nobody is in
any more, eventually announcing its completion to a parent that moved on.
Closing it is a design decision about agent semantics (does leaving cancel the
child or park it?) and needs ownership declared somewhere the kernel can read
it, so it is checked in failing rather than papered over. It is not reachable
from sven's own machines today, because nothing in the workspace composes with
`Submachine` -- the production child path is `sven-kernel`'s `ChildSpawner` --
but `Submachine` is public API of `sven-hsm` and this is what it promises.

### `EffectDelivery.tla` -- an effect that is refused is still an answer owed

Models `crates/kernel/src/lib.rs::run_effects`, the other half of
`crates/hsm/src/effect.rs`'s design. A transition performs no I/O; it returns
`Effect` values and the kernel decides what may run. That is what keeps the
machine pure -- and it also means the machine's progress now depends on
somebody else delivering an answer.

The kernel treats the two kinds of effect differently, and says so. A
`CallTool` is classified per call, so a refused tool comes back as
`Event::ToolFailed`, which the machine sees as an ordinary tool result and can
act on. Everything else is validated all-or-nothing: the refusal goes to the
audit trail and to observers, and each refused effect a machine may be
waiting on is answered with `sven_kernel::failure_event` (`LlmFailed`,
`ToolFailed` or `EffectFailed`).

The model asks what a machine waiting on that batch does next. Without the
answer, nothing: it sits in the state the transition moved it into, waiting
for a reply nobody will post -- no error, no timeout, no retry -- with a
healthy looking state label.

Checked: `TypeOK`, `NoSilentStall`, `InnocentEffectSurvivesARefusal`.

`EffectDeliveryAsShipped.cfg` and `EffectDeliveryPerEffect.cfg` are the two
designs that pass, and they cost different amounts: answering the refusal
(what ships) closes the stall while keeping the indivisible batch; gating each
effect separately -- what the tool path already does -- also keeps the allowed
effects of a refused dispatch running. `EffectDeliveryUnanswered.cfg` is the
rejected alternative and must fail on `NoSilentStall`.

**`EffectDeliveryBatchDrop.cfg` is a priced TRADE-OFF, not a gap.** The
all-or-nothing batch is deliberate: a dispatch that wanted a gated side
effect AND to ask the model what to do next does neither rather than half of
it. The
configuration is checked in failing so the price stays visible and so that
changing the batch rule cannot happen silently.

Reachability: `Effect::InstantiateSubmachine` carries
`ToolCapability::SpawnChild`, so a state whose policy lacks it has its spawn
refused and answered with `EffectFailed` - the `refusedNonTool` case. The same
answer is what an executor gives an effect it has no slot for. A child's
terms never grant it, so a child that tried to spawn would be refused.

Cancelling a run is outside this model on purpose: it stops the consumer loop
and drops the effects in flight, but nothing is left waiting on them - the
machine that emitted them is not dispatched again, and the child runs it
started are cancelled with it (`kernel/src/children.rs`).

### `Goal.tla` -- a goal runs only while it is active, in an answer the person can see

Models `crates/machines/src/machines/reactive_agent.rs` with `goal_flow.rs`
and the surfaces that show it (`crates/remote/src/host.rs`, the TUI): a
person's `/goal` commands and stops, the kernel dispatching one event at a
time, the executors answering turns and checks, and a surface that shows one
answer per input and closes it at `TurnComplete`. The goal policy itself is
abstracted to its outcome classes and proved in full in Lean (below).

Shipped, for every interleaving at the bounds (4 inputs, 3 goal turns):

- `NoGoalTurnUnlessActive`: a pause or clear the kernel has processed is
  never followed by a turn of the goal it stopped.
- `NoWorkAfterTheAnswerEnded`: a goal turn starts only while the person's
  answer is open, so nothing it does arrives after a server stopped
  listening (a turn the person already stopped is the exception: the cancel
  queued behind it cuts it).
- `CompletionNeedsAPassingCheck`, `TurnsWithinBudget`, and the liveness
  `EveryAnswerEnds`: an answer the person opened is always ended.

Three designs are pinned as rejected, each failing on its own property: the
turn executor ending the person's turn after every reply
(`GoalExecutorEndsTurn.cfg`), a surface sending the goal's continuation
(`GoalSurfaceContinues.cfg`, the race a lock around "read the goal, start the
turn" exists for elsewhere; here the kernel decides inside one dispatch), and
the model's report completing a checked goal (`GoalReportDecides.cfg`).

The model found two things the first implementation got wrong or did not
say. A command sent while an answer was open could be dispatched once the
kernel was at rest, start a goal turn and end an answer nobody was waiting
for; `Event::Goal` now carries `awaits_answer`, and only a command the person
waits for starts work or ends a turn. And a turn's end named no input, so a
stopped answer's late end closed the next answer the person opened - for a
plain message as much as a goal. Every answer is named now (`answer_id`, from
the server's `send_input` to every event `sven rc` sends for it) and the
machine ends a stopped turn itself, once, whatever was in flight:
`GoalStopRace.cfg` (stop at any moment) passes, and `GoalNoAnswerIds.cfg`
keeps the unnamed protocol as the rejected design.

### `LoopDriver.tla` -- a loop that drives a conversation's agent (ADR 0012)

Models one thread with a loop of four steps (a message step, a command step
and a for-each of two message items), a person who sends messages and
commands (each with a request id that can arrive twice), a session goal, a
host that restarts, and a model that reports or stays silent. The goal policy
is abstracted to its parameter; `lean/Sven/Goal.lean` proves it for every
value from 1.

Invariants: `OneDriverInFlight`, `NoPromptWhenNotDue` (no loop prompt unless
Running and no message of the person waits), `CommandStepNeedsExit`,
`CompletedStepsStay`, `ItemsInOrder`, `LoopTurnsHaveNoAuthority` (a turn of
origin `Loop` never starts, resumes, cancels or unblocks a loop, or changes a
protected step), `OneEffectPerRequest` (across a restart), `BlockedAtOnce`
(the first `blocked` verdict blocks a step), `MessageStepNeedsAVerdict`. The
liveness `LoopSettles` (`LoopDriverLive.cfg`) holds when the person never
pauses or cancels. Each rule has a configuration that switches its mechanism
off and fails on that rule alone (`LoopDriver*.cfg`).

### `ChildLifetime.tla` -- nothing an agent starts outlives the session that started it

Models `crates/tools-exec/src/lineage.rs` on one tree: a root run's keeper
and agent, a sub-agent's keeper and agent, a command, and a command that
detaches through a shell that exits. Any process but the root's keeper may
be killed outright at any moment, and an orphan goes to its nearest living
subreaper or to init, as the kernel does. Once the root's agent has ended,
everything else ends (`NothingOutlivesTheRoot`). Each rejected design fails
on it: no keepers, the sub-agent only dying with its parent
(`PR_SET_PDEATHSIG`, the code before), and keepers that are not subreapers.

### `TurnStop.tla` -- a stopped turn ends once and starts nothing more

Models `crates/kernel/src/erased.rs`'s dispatch loop with
`crates/kernel/src/cancel.rs::TurnScope` and the way a surface stops a turn
(`session_handles.rs::cancel`): the turn's scope is cancelled first, which
stops the work in flight, and `Event::UserCancelled` is posted after it,
which the machine answers by ending the turn and announcing so. Every effect
of a dispatch runs under the turn scope current then, and a cancelled scope
drops them.

The stop's event races the results of the work it stopped, and of work that
finished just before it. The model found that the kernel lost the turn's end
both ways. A stop dispatched before the stopped call's result ran under the
scope it had itself stopped, so its own announcement was dropped. A model's
final reply already queued when the stop came ended the turn in the machine
with its announcement dropped, and the stop then found the machine at rest
with nothing to end. Either way the surface was never told: a remote host
held the person's next message behind a turn that was over. The kernel now
renews the scope for the stop's own dispatch and never drops an announcement
that the turn ended; the stopped turn's other work is still dropped.

Checked: `TypeOK`, `EveryTurnEndsOnce`, `NoModelCallAfterStop`,
`StopPausesGoal`. Each half of the fix is pinned by the configuration
without it, and renewing before every dispatch (which would be simpler) by
`NoModelCallAfterStop`: the stopped call's continuation would ask the model
again after the stop.

### `lean/Sven/Goal.lean` -- the goal policy decides honestly for every value

A model of `crates/machines/src/machines/goal.rs`, rule for rule, with proofs
for every goal and every sequence of turns: only a passing check completes or
verifies a checked goal, a check without a verdict never completes one, a
stopped goal takes no turn, only an active goal with turns left continues, a
goal stops within the turns it has left whatever each turn reports, and a
goal is blocked only after the same blocker on three turns in a row or three
turns without action. `formal/run-lean.sh` rejects a `sorry` and prints the
axioms each headline theorem rests on (`Sven/Audit.lean`): Lean's own only.
The Rust policy is held to the same properties by an exhaustive test over a
grid of goals and turns (`the_code_has_the_properties_the_model_proves`).

## The tools

TLC comes from the pinned, SHA-256-verified `tla2tools.jar` that
`formal/fetch-tools.sh` downloads into the gitignored `formal/tools/`. The jar
is third-party and is never committed; the pin and the checksum are, so what
ran is what the suite says ran.

The Lean proofs build with the toolchain `formal/lean/lean-toolchain` pins
(installed by `elan`) and no dependencies; their build directory
`formal/lean/.lake/` is gitignored.

## Adding a model

1. Write `formal/tla/<Name>.tla` as a statement about a design, with no
   concrete scenario in it.
2. Where the claim needs a concrete instance -- a particular hierarchy, a
   particular set of callers -- put it in `formal/tla/MC_<Name>.tla`, which
   `INSTANCE`s the spec. That is what keeps the spec readable as a claim
   rather than as a test fixture. A spec with no scenario constants
   (`Submachine.tla`) does not need one.
3. Write `<Name>.cfg`, and where there is a rejected alternative worth pinning
   down, `<Name><Alternative>.cfg` too.
4. Add both to the `suite` table in `formal/run-tla.sh` with their expected
   outcomes.
5. Add a section here saying what it establishes AND what it assumes.

---

Swedish Embedded AB implements solutions for proving that a control-flow
kernel behaves the way its designers believe it does, before an agent acts on
a configuration nobody modelled. If your team needs expertise in formal
specification and model checking of real systems then you can procure our
services by sending an email to info@swedishembedded.com.
