<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# goals

Scope: standing goals (`/goal`): what is left after the supervised goal loop, its check commands and its terminal and `sven rc` surfaces shipped.

## Status

Shipped and described in `docs/guides/goals.md`: the goal policy
(`crates/machines/src/machines/goal.rs`, `formal/lean/Sven/Goal.lean`,
`formal/tla/Goal.tla`), check commands through the confined gate runner,
`update_goal` and `set_goal`, `/goal` in the TUI, `sven rc`, headless runs,
ACP and `Agent::goal`, goals kept across restarts.

## Not started (outside this release)

- **Waiting** on a live handle or deadline (`ScheduleTimeout`) without
  spending a model turn.
- **Recovery guidance** matched to the kind of a recurring blocker.
- **Blocker identity** that survives rewording (today the first twelve
  normalised words).
- **Measurement**: a bench comparing the goal loop with an unsupervised run on
  the same tasks (verified completions, cost per completion, false
  completions and blocks). Needs model runs.
