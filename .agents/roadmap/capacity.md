<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# capacity

Scope: sven's part of the capacity specification SE-CAP-001 (infrastructure repository, `doc/capacity/se-cap-001.md`, section 11, milestones M4 and M8): client kinds and presence, activity and status in the event uploads, sven's own process resources, recovery of a `sven rc` host after a restart, and the load entry point of work package H (capacity verification).

## Status

Built (`docs/reference/telemetry.md`; `make test/e2e/presence`,
`make test/e2e/recovery`):

- SVEN-001..010: `ClientKind::of` classes every run; the CLI and editors
  renew presence with the saved sign-in; `sven rc` on a person's computer
  says `presence`; no listener on the person's machine.
- SVEN-011..024, 034..040: `activity` events and the batch's `status`
  (contract 1), deduplicated by `(run, session_id, execution)` and the
  run-wide `seq`; periodic traffic never moves `last_meaningful_activity_ms`.
- SVEN-025..033: the process tree from `/proc` (Linux), `unavailable`
  elsewhere, sampled at most every 15 s, off the sessions' path; a running
  process counts the time of the children it reaped, so commands that ended
  between two samples are counted.
- Per-session cost of a host that keeps many sessions (`sven acp serve`,
  `sven rc`): its sessions share one connection to each home's memory store
  (`sven_bootstrap::memory_stores`) instead of opening one each.
- SVEN-041..050: the in-flight record beside each kept conversation,
  `interrupted` events with `resumable`, retry-safe calls only for tools that
  only read, a warning to the person.
- Spec requirement 052, sven side (11.1): a host says `limits` and keeps the
  server's `set_limits` `subagents_max` across its sessions
  (`sven_tool_api::subagent_slots`, FIFO, never failing a waiting
  delegation); `subagents_active` counts only running ones
  (`docs/reference/telemetry.md` "Limits the server sets").
- The document processing budget a server sends in `set_limits`
  (`documents_max`, `document_memory_mb`): conversions at once across the
  host's sessions, refused past it before anything is read with the activity
  reason `document_budget` (`sven_tool_api::document_budget`); each document
  worker started after it limits its address space to the smaller of the
  host's 1024 MiB and the server's. A server that sends neither leaves both
  unbounded as before (N-1 test in the host's router).
- Local surfaces (AT-084, sven side): the full-screen UI and headless runs
  keep the same record beside their trajectory, answer cut-off calls as
  interrupted on reopening and tell the person; `tests/local_recovery.rs`
  kills a headless run's process group mid-call and continues it.
- The host-level restart (SVEN-045/046): `crates/capacity/tests/host_recovery.rs`
  kills a real `sven rc` host mid-shell-call against the scripted server,
  starts it again and reopens the session; the interrupted model request and
  call (not resumable), the warning and a side effect that ran once are
  asserted (`make test/e2e/recovery`). Its safe-call half (a read the host
  may repeat) is unit-tested in `sven-session-store`, not at host level.

- Trace context across sven's protocols (W3C `traceparent`/`tracestate`):
  `session/prompt` `_meta`, the model requests' HTTP headers, the `task`
  tool's sub-agent prompt `_meta`, and `send_input` plus the uploaded events'
  envelopes (`docs/reference/acp.md` "Trace context",
  `docs/reference/telemetry.md` "Trace context"). Each turn, model request and
  sub-agent run is one bounded stage record in the session's `TurnTrace` and
  one `sven::trace` tracing event. Not carried: Bedrock requests and brain over
  D-Bus (no HTTP header to set), and tool and MCP HTTP calls (a tool call has
  no turn context to hand its client yet).

- WP-H, `make test/capacity/clients` (`crates/capacity`,
  `docs/reference/telemetry.md` "Capacity verification"), the profiles under
  the ids of SE-CAP-001 appendix C: N instances of WK-003 (a connected `sven rc`
  host plus closed-loop mock turns of the bench hello-world task), WK-004
  (resident hosted hosts) and WK-005 (hosted turns) against a server, and of
  WK-007 (web research through a stub web), WK-008 (iris' knowledge tools
  over MCP), WK-009 (documents) and WK-010 (four sub-agents at once), headless
  mock-model turns of a bench capacity fixture that need no server. Held for
  a duration, stopped always, one JSON result with each instance's process
  tree measured from outside by `sven_remote::process_tree`; the agent
  profiles' turns leave `tool-results.txt` for bench's digest check.
  `SELF_TEST=1` runs every profile offline (scripted server, stub web and
  scripted MCP server on loopback), WK-005's chat path included.
  Open loop (`--rate-per-minute`: turns on a fixed schedule spread over the
  instances, tested on a paused clock in `pacing.rs`) and `--turns` (the hold
  ends once every instance has run them, so the self-test ends on events, not
  on a hold of real time). Exit accounting (`process_tree.at_exit`): each
  host and turn reports, as it ends, the kernel's usage of its tree (pidfd,
  `waitid` with `WNOWAIT`), so turns shorter than a sample are attributed.

## Measured

Each comparison is a baseline against a candidate, interleaved A B, after a
warm-up, on an otherwise idle 48-core host (busy cores in the windows around
every run 1.4 to 1.7 of the 4.8 allowed; 1-minute load 1.4 to 2.6), median
[range]. The runner's `sven.capacity/1` form held the capacity runs; the
reader benchmark has no form yet and was read with the same host probe.

- Exit accounting (`process_tree.at_exit`): WK-009 on the bench hello-world
  task, 4 instances, 5 turns each, the same `sven` binary on both sides,
  5 runs a side. The share of the tool's own children's CPU
  (`RUSAGE_CHILDREN`) that the result attributes to instances: 0.000 [0.000
  to 0.000] before (the one-second samples saw no turn), 0.859 [0.856 to
  0.865] after, 5.0 to 5.3 CPU seconds of 5.8 to 6.2; the rest is the
  tool's own workspace preparation. Turn p50 277 [269..282] ms against
  276 [269..281] ms and completed turns a second are indistinguishable:
  the accounting costs the turn nothing measurable. Peak memory per
  instance 36.7 [31.8..47.5] MB against 32.0 [31.5..38.2] MB, intervals
  overlapping.
- The event stream reader (`crates/http/benches/sse.rs`, 5 runs a side of 5
  repeats each, median of the runs' medians [range], per pass): a 3 MiB event
  in 16 KiB reads 180 [179..188] ms to 4.2 [3.1..6.6] ms; a 1 MiB image event
  in segments 164 [158..190] ms to 1.4 [1.0..1.5] ms; a 2 MiB model line in
  segments 1074 [1070..1081] ms to 3.2 [3.1..3.3] ms; 2000 commands in 1 to
  7 byte reads 36.7 [17.0..49.0] ms to 2.8 [2.1..4.6] ms; a model's 40000
  small lines in segments 4.23 [4.20..4.51] ms against 4.05 [3.88..5.63] ms,
  ranges overlapping (indistinguishable). Every other scenario's slowest
  candidate run is faster than its fastest baseline run.
- Trace context overhead (`crates/turn/benches/trace.rs`, 9 repeats): a
  request's stage with no turn open 36 ns, in a traced turn (child span,
  `traceparent` text, record, `tracing` event with no subscriber) 2.0 us,
  parsing a `traceparent` 64 ns, against a model request of milliseconds. The
  event stream reader is unchanged by it: `sven-http` is not touched, and the
  `sse` bench binary built from the commit before and after is byte-identical;
  its A B A B runs on a host at load 6 to 9 of 48 cores varied by up to 2.2x
  between identical binaries, so that comparison is marked invalid, not
  passed.

## Finish for release

- **Delegated sub-agents' conversions are outside the document budget.** A
  sub-agent is a `sven` process of its own: its `document_convert` calls are
  not counted against `documents_max`, and its workers keep the host's own
  memory limit. Counting them needs the budget shared across the host's
  processes (or passed to the child).
- **Per-instance cgroups.** The exit accounting (`process_tree.at_exit`)
  sees every descendant reaped inside an instance's trees; a process that
  outlives its parent and is reparented away is still missed. A cgroup per
  instance (`cpu.stat`, `memory.peak`) would hold those too, where the tool
  is given a delegated, writable cgroup subtree.
- **A sub-agent's failure is known only from the parent.** `tool-results.txt`
  lists a sub-agent's calls from the shared mock request log, and whether one
  failed from the parent's standard error. The task tool now relays the
  child's whole turn (its notifications are handled in the order sent,
  before the prompt's response, `crates/bootstrap/src/task_tool/connection.rs`);
  WK-010 with a failing child call is still to be run against the bench
  fixtures to show the `error` line.

## Not started (outside this release)

- **Presence from an ACP editor signed in after it started**: `sven rc --acp`
  and `sven acp serve` start presence only when a sign-in is saved at their
  start.
- **A call noted strictly before it runs.** The record is written as the
  kernel reports the call starting; a kernel hook before dispatch would close
  the remaining window.
