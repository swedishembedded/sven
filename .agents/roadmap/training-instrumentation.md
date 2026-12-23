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
model was shown them with failures marked, and the directory each session
worked in. Completion-token and
turn caps are the run budget. Sven records; applications consume.

## Needs a GPU run or hardware

- **Fork replay drift** (`sdk/src/fork.rs`): normalise the remaining
  nondeterministic fields and replay with the recorded build. Over 1275 real
  trials 260 of 543 forks were refused before the fixes of 2026-11-18/19.
  Acceptance needs a real pass: under 10% refused over at least 500 failures.

## Not started (outside this release)

- **Model-shown observations in the terminal's sessions.** The SDK and the
  headless runner record the text the model was shown and mark failures
  (`docs/internals/trajectories.md`); a session the TUI saves marks failures
  but keeps the untruncated tool output, because the TUI folds its chat from
  events and never reads the session's call results. Acceptance: a TUI
  session's observations equal the tool messages of the next request.
- **A digest of the session's workspace.** Sessions name the directory they
  worked in (`extra.sven.working_directory`) but not what it held, so two
  sessions in one directory at different revisions look alike. A digest
  needs a cheap, bounded source (the repository's HEAD where there is one)
  rather than hashing the tree at every save.
- `Agent::trajectory()` embedding a run's children (collected by
  `ChildRecords`, exported only by harness runs).
- File tools rooted in a given directory, so an application can run an agent
  against a copy of a repository without a sandbox shell.
- **RS-S2** Shortcut telemetry as facts: per tool call, paths read or written
  that match host-given patterns, commands naming a version-control
  directory, network attempts.
- **RS-S3** Served-prompt reconstruction. Today a rewrite is a `System` step
  (`extra.sven.segment`, `rewritten`: `system`, `tools` or `history`) and a
  compaction a step with `extra.context_management`; neither says what was
  replaced or what replaced it, and a trajectory never holds the system
  prompt text, so the prompt of a request after a rewrite cannot be rebuilt
  from the trajectory. What closing it needs: (1) a digest of every request's
  served prompt on its request record (`PromptManifest` already digests the
  system text and the tool list; the history is not digested); (2) on each
  `ContextRewritten`, the digest of the replaced span from
  `Segments::observe` (`crates/executors/src/turn/segments.rs`, where the
  previous request's history digests are already kept) carried as an
  optional field of the event (additive) to the step; (3) the text that
  stands in for the replaced span (the compaction notes, which
  `ContextCompacted.summary` carries but the step drops; the recap of
  `turn::reconstruct`; what an emergency trim kept) recorded on the step;
  (4) an opt-in validator (`validate_trajectory` must stay as lenient as
  today for trajectories already written) that refuses a rewrite step
  without the digest; (5) a test that rebuilds each request's history from
  the steps and compares it with the recorded digest.
- **CL-S4** An opaque session token passed to a model provider that keeps
  per-session state, absent from prompts and logs.
