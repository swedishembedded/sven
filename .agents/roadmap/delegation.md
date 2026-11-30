<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# delegation

Scope: what a person controls about the agents a session starts and reaches: who started a turn, the subagent policy, the lifetime of every agent under a live root, and messages between a person's own sessions.

## Done

- `sven team` and the collaboration surface only it fed are deleted: the
  team crate and its CLI, the hidden team-member flags, the team slash
  commands, the TUI team picker and the collaboration session event.
- Turn origin (`crates/machines/src/machines/turn_origin.rs`): a turn a host
  notice started is not the person's; a person-only tool (`set_goal`) it
  proposes is refused before it runs and answered with the reason.

- Lifetime (`crates/tools-exec/src/lineage.rs`): every sven runs under a
  keeper (a subreaper) that ends its tree with its agent or with the session
  it is bound to; `tests/root_lifetime.rs` and `formal/tla/ChildLifetime.tla`.
  Described in `docs/concepts/delegation.md` (Lifetime).

- Peer notices (`NoticeFrom::Peer`): a message another session of the same
  person sent is framed as a peer's that grants nothing, its turn is not the
  person's, and hosts say `peer-notice`.

- Sub-agent policy (`crates/bootstrap/src/task_tool/policy.rs`): allowed
  models, model per mode, parallel limit (8 by default, 0, or unlimited), set
  by `set_subagent_policy` in the person's turns only and enforced for every
  `task` and `plan_tasks` child. `docs/concepts/delegation.md`.

## Left

- Lifetime on macOS and Windows: no subreaper, so a detached command is
  not followed there.

- Sub-agent policy kept across a restart (a `Context` fact or the session
  store), a configured default (`delegation.subagents`), and `/subagents`
  commands that set it without the model.
- Durable notice hand-off: a host acknowledges a notice only after its
  session recorded it, and drops a repeated one (today it is acknowledged
  when routed, so a notice a full or closing session refuses is lost).
