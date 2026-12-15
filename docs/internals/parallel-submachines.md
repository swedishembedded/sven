# Parallel Submachine Fan-out

When a harness's `delegate` and `parallel` steps start several children, sven
runs them **concurrently** - each in its own isolated child kernel - and hands
their results back to the parent. This document describes the kernel
machinery that makes that possible (`ChildSpawner`, the contract every child
runs under, the child registry, `spawn_with_children`, isolated child
contexts, and the `SubmachineCompleted` result payload), the production
`HarnessChildSpawner`, and how a child reaches the parent's human gates.

For the kernel basics this builds on, see [HSM Architecture](hsm-architecture.md);
for the harnesses that drive it, see [Harnesses](../reference/harnesses.md).

---

## Why concurrent child kernels

The kernel already supports an *in-process* child (`Submachine<P>`), but that
runs the child synchronously inside the parent's dispatch - fine for a single
nested workflow, wrong for parallelism. To run N tasks at once without blocking
the parent's single run-to-completion consumer loop, each task gets its **own
`ErasedRuntime`**: its own event queue, its own consumer task, and its own `Context`
and conversation store. The parent stays responsive and the tasks make progress
simultaneously.

The runtime services `Effect::InstantiateSubmachine` through an installed
`ChildSpawner`, and `InternalEvent::SubmachineCompleted` carries a `result`
payload so a finished child can hand its structured output back to the parent
for append-only aggregation.

---

## Kernel building blocks

### `ChildSpawner`

The kernel is machine-agnostic, so it cannot build a concrete child from an
opaque descriptor. The `ChildSpawner` trait (`kernel/src/children.rs`) bridges
that gap:

```rust,ignore
#[async_trait]
pub trait ChildSpawner: Send + Sync {
    async fn spawn_child(
        &self,
        machine: MachineId,
        descriptor: Value,
        run: ChildRun,
        parent: EventSink,
    );
}

pub struct ChildRun {
    pub contract: ChildRunContract,
    pub cancel: CancelScope,
}
```

Given the parent-assigned `MachineId`, the opaque `descriptor` (which names the
work), the `ChildRun` terms, and a clone of the parent's `EventSink`, an
implementation must run the child **concurrently on its own task with an
isolated `Context`** under `run.contract`, stop it when `run.cancel` is
cancelled, and, when the child ends, post
`Event::Internal(InternalEvent::SubmachineCompleted { machine, result })` back to
the parent. `spawn_child` must return promptly (spawn-and-forget); the long child
work belongs on the task it spawns, never inline - that is what keeps fan-out
parallel.

### The contract a child runs under

A child inherits its parent's authority and can only narrow it. The kernel
builds `run.contract` (`hsm/src/contract.rs`) from what the parent's policy
allows in the state that emitted `InstantiateSubmachine`, narrowed by the
parent's own contract when the parent is itself a child. A spawner narrows it
further with its own terms through `ChildRunContract::narrow`, which keeps a
capability only where both sides allow it, keeps every approval requirement,
and takes the tighter of each budget (`max_tool_rounds`, `max_output_tokens`)
and the earlier deadline. An approval is for one call, so a child holds none
of the parent's.

`ErasedRuntime::spawn_child_run` starts an in-process child under those terms:
the runtime's policy is the contract's, the child's cancel scope is cancelled
at the contract's deadline, and the child's own children inherit no more than
it holds. Starting a child needs `ToolCapability::SpawnChild` in the parent's
current state, so a child whose inherited policy lacks it cannot fan out
again.

### `spawn_with_children` and the child registry

`ErasedRuntime` exposes `spawn_with_children`, which takes an
optional `Arc<dyn ChildSpawner>`. Inside the consumer loop:

- After each dispatch, the effect batch is validated as usual; each allowed
  `Effect::InstantiateSubmachine` gets a cancel scope derived from the
  runtime's own, which is recorded in the **child registry**
  (`HashMap<MachineId, CancelScope>`), and is handed to
  `spawner.spawn_child(...)` with the contract; every other effect goes to
  the executor.
- Before each dispatch, a `SubmachineCompleted` event removes its child from
  the registry.
- Cancelling the parent (`cancel()`) cancels every child through the derived
  scopes. When the parent's loop ends for any reason - a terminal state,
  `cancel`, `abort`, the handle being dropped - the registry is dropped and
  cancels every child still live, so no child outlives its parent.

If **no** spawner is configured, `InstantiateSubmachine` effects flow to the
`EffectExecutor`, and the `CompositeExecutor` answers them with `EffectFailed`.
A harness machine avoids this by fanning out only when the `parallel_execution`
fact is set, which the session builder does exactly when it installs a spawner.
Aggregation itself lives in the *parent machine*, which owns the append-only
thread; the kernel only tracks liveness.

### Isolated child `Context` and the `result` payload

Each child runs with a **fresh `Context`** - its own facts, conversation store,
audit trail, and retry counters - so children never share mutable state. The
child's output travels back to the parent solely through the `result`
field of `SubmachineCompleted` (which defaults to `Null` for children that
produce no structured result). The parent consumes that payload and appends a
synthesis turn to its own thread; it never reaches into a child's state.

```mermaid
flowchart TD
    subgraph Parent["Parent kernel (a harness run)"]
      P1[delegate / parallel step] --> P2[emit N x InstantiateSubmachine]
    end
    P2 -->|runtime validates effects| R[child registry:<br/>register + call spawner]
    R --> S[HarnessChildSpawner.spawn_child<br/>one per child]
    S --> C1[Child kernel 1<br/>fresh Context + store<br/>harness run]
    S --> C2[Child kernel 2<br/>fresh Context + store<br/>harness run]
    C1 -->|SubmachineCompleted result| AGG[Parent:<br/>collect results]
    C2 -->|SubmachineCompleted result| AGG
```

---

## The production `HarnessChildSpawner`

`HarnessChildSpawner` (`bootstrap/src/child_spawner.rs`) is the production
`ChildSpawner`. For each child it builds a **fully isolated child kernel**:

- a fresh `Context`,
- a `TurnExecutor` with its own isolated `ThreadStore` and
  `call_id → thread` registry, its output tokens capped by the contract,
- a `CompositeExecutor` with `TurnExecutor` + `ToolExecutor` + timers (and a
  verifier jailed to the session's project root), and a `UserExecutor` on the
  parent's gate channels when the parent has them,
- the harness machine named by the descriptor, started with
  `ErasedRuntime::spawn_child_run`,
- the inherited contract narrowed by the child's own declared capabilities: a
  child holds only what both its parent and its own document allow.

Cancelling the child - the parent is cancelled or shut down, or the deadline
passes - stops its turn in flight and aborts its tool calls in flight.

It spawns the child runtime and a **spawn-and-forget** harvester task that waits
for the child to finish and posts `SubmachineCompleted { machine, result }` to
the parent. Because the harvest runs on its own task, the parent loop is never
blocked and siblings run concurrently.

`RuntimeBuilder` installs a `HarnessChildSpawner` in a session with registered
harness documents, and seeds the parent's `parallel_execution` fact when it
does - so a runtime without a spawner never emits orphaned
`InstantiateSubmachine` effects.

### What a descriptor names

`spawn_child` decides what to start from the effect's `descriptor`:

| Descriptor field | Child |
|------------------|-------|
| `harness` (name, with optional `entry`, `input`, `depth`) | A registered harness document run as an isolated child kernel; this is how a harness's `delegate` and `parallel` steps start children (see [Harnesses](../reference/harnesses.md)) |
| anything else | The child fails immediately with `ok: false` and says why, rather than hanging |

---

## Children and the parent's human gates

`RuntimeBuilder` gives the `HarnessChildSpawner` the parent session's own
question and approval channels (`with_gates`), the ones its `UserExecutor`
answers through and that `KernelChannels` hands to the host. Each child gets a
`UserExecutor` on those same channels, so a question or an approval the child
puts to a person reaches the host exactly as the parent's does: the person's
answer in an interactive session, the no-user answer at once otherwise, and,
under manual approval, the parent's approval channel.

The wait is bounded by the child's contract: its deadline or its parent's
cancellation stops the child whether or not the question was answered, and a
question still pending then is withdrawn. The child's `UserExecutor` stops
waiting once the child's kernel is gone (`EventSink::closed`) and drops its
reply receiver; the question bridge sees the kernel's reply channel close and
drops the frontend's in turn; the TUI takes the prompt down when the reply
channel it answers through closes (`overlay::question::watch_withdrawal`).

---

## Source of truth in code

- `hsm/src/contract.rs` - `ChildRunContract` and `narrow`.
- `hsm/src/permissions.rs` - `ToolCapability::SpawnChild`,
  `PermissionPolicy::ceiling_in` / `intersect`.
- `kernel/src/children.rs` - `ChildSpawner`, `ChildRun`, the child registry
  (`Children`).
- `kernel/src/cancel.rs` - `CancelScope`.
- `kernel/src/erased.rs` - `ErasedRuntime::spawn_child_run`.
- `hsm/src/event.rs` - `InternalEvent::SubmachineCompleted { machine, result }`.
- `hsm/src/submachine.rs` - the synchronous in-process `Submachine<P>` path.
- `kernel/tests/child_spawner.rs` - proves concurrent fan-out and result
  aggregation (peak concurrent children ≥ 2; summed child results).
- `kernel/tests/child_run_contract.rs` - a child never holds more than its
  parent, a state without `SpawnChild` cannot spawn, and a child is stopped
  by its parent's cancellation or shutdown and at its deadline.
- `bootstrap/src/child_spawner.rs` - `HarnessChildSpawner` (the child
  executor, the gate channels).
- `bootstrap/src/runtime_builder.rs` - installs the spawner and the
  `parallel_execution` fact.
