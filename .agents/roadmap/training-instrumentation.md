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
worked in and the revision it held, and the digest of the prompt each request was served with what
rebuilds it (an opt-in strict validator checks it). Completion-token and
turn caps are the run budget. Sven records; applications consume.

## Needs a GPU run or hardware

- **Fork replay drift** (`sdk/src/fork.rs`): normalise the remaining
  nondeterministic fields and replay with the recorded build. Over 1275 real
  trials 260 of 543 forks were refused before the fixes of 2026-11-18/19.
  Acceptance needs a real pass: under 10% refused over at least 500 failures.

## Not started (outside this release)

- **Served prompts of harness threads.** A harness run's plan thread and its
  children record each request's prompt digest but not their
  `context_rewritten` steps, so after a rewrite their prompts do not rebuild
  and `validate_trajectory_strict` refuses them. Closing it: keep each
  rewrite (with its `ReplacedSpan`) in the conversation store beside the
  compactions, at its position in the thread's transcript, and file it in
  `record_steps` as the agent's export does.
- `Agent::trajectory()` embedding a run's children (collected by
  `ChildRecords`, exported only by harness runs).
- File tools rooted in a given directory, so an application can run an agent
  against a copy of a repository without a sandbox shell.
- **RS-S2** Shortcut telemetry as facts: per tool call, paths read or written
  that match host-given patterns, commands naming a version-control
  directory, network attempts.
- **CL-S4** An opaque session token passed to a model provider that keeps
  per-session state, absent from prompts and logs.
