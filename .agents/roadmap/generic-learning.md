<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# generic-learning

Scope: sven owns enforcement of the token and turn budget, forking from a recorded state with a named context block removed, and per-completion context provenance: the agent half of the generic learning loop.

## Status

The generic loop's rules (same observation, reasoning length is a budget,
evaluation that can see the effect, no string matching) hold in every
repository of the stack. Built: GL-S1 the run budget
(`docs/reference/configuration.md#run-budget`), GL-S2 forking without a
named context block (`docs/guides/request-replay.md`), GL-S3 per-completion
context provenance (`docs/internals/token-ledger.md`).

## Finish for release

- [ ] **GL-S4 Interactive runs recorded like headless ones.** Since 06b2ecc5
  the TUI sends what a headless run sends and marks typed turns
  `extra.sven.origin: human`, and its `--record-requests` log is the headless
  format. Left: its ATIF trace is folded from the chat view, so steps lack
  per-request `metrics`, `extra.sven.timing`, `tool_definitions`,
  `final_metrics` and the outcome stamp the headless `StepAssembler` writes.
  Acceptance: the trace of an interactive run of a scripted mock task equals
  the headless trace of the same turns step for step, apart from the `human`
  steps.

## Not started (outside this release)

- **GL-S2b** `--load-trace` taking a step index, and dropping a named block
  that is a message rather than a system-prompt section.
- **GL-S1b** Side-by-side sub-agents share one budget reservation (today each
  is handed the parent's whole remainder), and a failed child's spending is
  still charged.

## Stop doing

- Turning thinking off as the default for traces; length is the budget's job.
- Per-benchmark prompt text as the way to shape reasoning.
