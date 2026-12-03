<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# harness-performance

Scope: Making sven a fast, efficient, precise and robust coding harness for any model, and proving it with measured runs.

## Status

Measured on one locally served 27B model (Qwen3.8 27B GGUF through brain),
headless, on SWE-bench Verified (12 dev), Terminal-Bench 2 hard (6 dev) and
20 embedded firmware tasks, one sample per task: small samples, close
results are noise. Landed changes that helped: the back-to-back loop
detector (SWE dev 6 -> 9 of 12), a loop asked again once, the short
tool-agnostic core prompt (embedded 6 -> 9 of 20), `edit_file` accepting
hunks without `@@` and refusing ambiguous ones (edit failures 16% -> 9%),
`find_file` deferred, the end-of-request time budget, transient model
failures retried at 5/15/45 s, and verification that asks for an edge-case
test. No effect: thinking budgets, an `old_text`/`new_text` edit interface,
trimming tool definitions, an exploration-discipline prompt, dropping earlier
reasoning. What limits success: nearly every failure is the run timeout;
reasoning is ~83% of output tokens, and sven explores more before its first
edit (21 calls against another agent's 6).

Protocol: dev splits for tuning, eval splits only to confirm; arms run
concurrently on one server, at least 3 samples per task, paired sign test;
replay a recorded request with one section swapped
(`docs/guides/request-replay.md`) before confirming on tasks. CI pins prompt
bytes (`crates/turn/tests/it/system_prompt_golden.rs`).

## Needs a GPU run or hardware

- A small real-model suite before a release, paired against the previous
  release, with zero harness aborts.
- Multi-sample runs on the eval splits against reference agents, then a
  second model family.

## Not started (outside this release)

- Outcome classes for every run (solved, wrong, timeout, harness abort,
  server error) and a zero-harness-abort gate on scripted runs.
- One-call navigation (definition, callers, outline) and project facts found
  by a script (test runner, single-test command, build), each A/B'd.
