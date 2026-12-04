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
`Agent`, per-request identity, and replies kept exactly as they arrived
(`SampledReply`, `ContextRewritten{segment, cause}`). Completion-token and
turn caps are the run budget. Sven records; applications consume.

## Needs a GPU run or hardware

- **Fork replay drift** (`sdk/src/fork.rs`): normalise the remaining
  nondeterministic fields and replay with the recorded build. Over 1275 real
  trials 260 of 543 forks were refused before the fixes of 2026-11-18/19.
  Acceptance needs a real pass: under 10% refused over at least 500 failures.

## Not started (outside this release)

- **Model-shown observations.** A headless step records a tool's raw
  output, not the text the model was shown (limits, truncation and framing
  differ), so a trainer has to read the request log instead. Acceptance: for
  a recorded run, every step observation equals the matching tool message of
  the next request.
- **The session's working directory.** A session records no working
  directory, so an application that learns from a developer's sessions cannot
  tell which project each belongs to and keep a project on one side of its
  evaluation. Acceptance: every session the TUI, the headless runner and the
  SDK save carries `extra.sven.working_directory`, and sessions saved before it
  read back without it.
- **A failed tool result marked on the step.** A tool output's `is_error`
  reaches the trajectory only through the request log's `error: ` framing.
  Acceptance: an observation result of a tool that reported an error carries
  `extra.is_error` `true`, for every surface that saves a session.
- Per-tool duration and time to first token on the step.
- A mid-session model change recorded per step, not only as a notice.
- `Agent::trajectory()` embedding an SDLC run's children (collected by
  `ChildRecords`, exported only by harness runs).
- A per-request cost on `extra.sven.requests`.
- File tools rooted in a given directory, so an application can run an agent
  against a copy of a repository without a sandbox shell.
- A cost cap per run, to compare arms at equal cost.
- **RS-S1** k independent attempts of one task in isolated workspaces, every
  outcome and trajectory handed to a host-implemented selector (sven ships
  only "first" and "all").
- **RS-S2** Shortcut telemetry as facts: per tool call, paths read or written
  that match host-given patterns, commands naming a version-control
  directory, network attempts.
- **RS-S3** Served-prompt reconstruction: compactions are recorded as
  `ContextRewritten`; left is the replaced span's digest, so the prompt of
  every later call rebuilds from the trajectory to the digest the provider
  received, and a trajectory missing one fails validation.
- **CL-S4** An opaque session token passed to a model provider that keeps
  per-session state, absent from prompts and logs.
