<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# harness-workflows

Scope: Open work on the harness workflow language and runtime (`sven-harness-spec`, `sven-harness-runtime`, `sven harness`).

## Status

Version 2 is the only language and `docs/reference/harnesses.md` describes
it (ADR 0006 records why version 1 went): a conversation per task and item,
`do:` bodies, check tasks, typed run variables with `capture` and the trust
rule, script gates, a run scratchpad, `on_item_failure`, trace timestamps and
`--conversations`. Live runs of the rust-refactor sample on a brain-served
27B fixed five engine defects (history past 48k tokens, SIGPIPE in a gate,
blank gate output, truncated capture, variable sets missing from the trace).
One file took 27.2 min end to end (repair gate 55 s, `make test` gate 4.3
min); decode speed on the serving side bounds it (~55 tok/s single stream on
int8 KV).

## Needs a GPU run or hardware

- An auditor that never published `findings` (run 5, file 2: about 30 reads,
  three endings without `harness_vars_set`, rolled back as designed). Rerun
  that one file with `--conversations` and decide whether the cause is the
  prompt, context pressure or the repetition guard.

## Not started (outside this release)

- **Concurrent items**: `for_each: {concurrency: N}` over a body that is a
  single `use:` task, keeping up to N child runs in flight and settling items
  in index order. Needs a split of the harness budget between children
  (as `RunBudget::reserve_child` splits the process budget), a checkpoint of
  the children in flight, and the body's context as the child's inputs. A host
  can run several `sven harness run` processes over disjoint items today.
- **Agents that author harnesses**: `harness_validate {path}` and
  `harness_run {path, inputs}` tools (capability `SpawnChild`) that compile a
  document from the workspace under the same validator and trust rule and
  start it through `ChildSpawner::spawn_harness_child` within the caller's
  remaining budgets.
- A cheaper per-file check than the project's full `make test`.
- **Approval in a served run** (SVEN-006, C01-011). The work protocol's only
  server-to-worker signal is `Desired`; the worker builds its engine with no
  approval policy, so a call outside what the plan grants is refused and an
  `ask` MCP tool runs unasked. Wire `EngineBuilder::human_gates` in
  `src/run/harness/work.rs` to a `POST {run_url}/approvals` and an answer in
  `HeartbeatAnswer`, the run resting in `WaitingForTool` and checkpointing
  meanwhile; a work protocol revision. A relayed approval is not a security
  boundary: the plan's capabilities stay the ceiling.
- **Steering a harness agent step** (9.7). Headless conversations take a steer
  over the control socket; a harness run takes none. Reach
  `RuntimeHandle::try_steer` from `HarnessRun` as a recorded input event (the
  harness machine is deterministic in its inputs, so a steer that is not in
  the recording breaks replay), served through the control socket for
  `harness run` and a `messages` list in `HeartbeatAnswer` for `harness work`.
- **Harness events over ACP** (IDE-004, IDE-007): `crates/acp/src/bridge.rs`
  does not forward `SessionEvent::Harness`, so an editor cannot follow a
  harness a conversation started.
- **Records of a served run mid-run** (SVEN-013). Revision 2 uploads trace,
  trajectory and audit log at a pause and at the finish; a worker killed
  between publications loses its episode's audit log, and a monitor sees no
  trace until then. Stream trace records in the heartbeat or a
  `POST {run_url}/events`.
- **A served run refused before its first step reports nothing.** A
  precondition (a tool the document names that the worker does not offer, a
  server that does not connect) ends `harness work` with an error and no
  `finish`, so the server sees a worker that exited. Report it as a failed
  verdict with its code.
- **Tools a served run offers that cannot work there.** `Toolset::coding()`
  gives a served run `web_fetch`, `web_search` and `http_request`, which a
  worker without egress cannot use. Offer them only when the descriptor names
  a proxied web endpoint, as `media_base_url` does for video.
- **Capabilities from a tools list.** A document whose `agent.tools` names
  `write_file` but sets no `profile` derives only `ReadFile`, so its agent's
  writes are refused; derive the capabilities of the named tools.
