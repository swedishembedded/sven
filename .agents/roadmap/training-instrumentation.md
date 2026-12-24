<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# training-instrumentation

Scope: What a trajectory records so an application that trains models can learn from it and a run can be reproduced.

## Status

Described in `docs/internals/trajectories.md`: sampling controls and whether
each took effect, prompt and completion token ids and log-probabilities, the
server's seed, adapter, base digest, backend and engine per step and per
request, brain's `policy_trace` (top-K and sampler support per position,
policy version and lineage, tokenizer and template digests) over HTTP and
D-Bus with one parser, `truncated` marks, the whole conversation under
compaction, an append-only journal with an incomplete marker, children
embedded in a harness run's trajectory, metrics kept across runs of one
`Agent`, per-request identity, the model each request asked for, time to first token, latency and
cost, per-tool
wall time, and replies kept exactly as they arrived
(`SampledReply`, `ContextRewritten{segment, cause}`), observation results as the
model was shown them with failures marked, the directory each session
(a harness run's and a `task` sub-agent's included) worked in and the revision it held, and the digest of the prompt each request was served with what
rebuilds it (an opt-in strict validator checks it). Completion-token and
turn caps are the run budget. Sven records; applications consume.

## Needs a GPU run or hardware

- **Fork replay drift** (`sdk/src/fork.rs`): normalise the remaining
  nondeterministic fields and replay with the recorded build. Over 1275 real
  trials 260 of 543 forks were refused before the fixes of 2026-11-18/19.
  Acceptance needs a real pass: under 10% refused over at least 500 failures.

## Not started (outside this release)

- `Agent::trajectory()` embedding children: nothing to embed yet. A child is collected
  (`ChildRecords`) only where the kernel services `InstantiateSubmachine`, which the harness machine
  emits and the agent machine never does, and an `Agent`'s sessions register no harness documents.
  An agent's `task` sub-agents are ACP processes, recorded by the headless runner. Revisit when an
  agent mode can delegate to harness children.
- File tools rooted in a given directory, so an application can run an agent
  against a copy of a repository without a sandbox shell.
- **RS-S2** Shortcut telemetry as facts: per tool call, paths read or written
  that match host-given patterns, commands naming a version-control
  directory, network attempts. Not specified enough to build: the ledger names no
  pattern syntax or host interface, no rule for finding paths inside a shell command, and no
  definition of a network attempt (a refused call, a socket, a tool that fetches). Needs the
  consuming application's field list first.
- **CL-S4** An opaque session token passed to a model provider that keeps
  per-session state, absent from prompts and logs. Not specified enough to build: no provider
  that keeps such state, wire field, token lifetime or redaction rule is named.
