<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# delegation

Scope: what a person controls about the agents a session starts and reaches: who started a turn, the subagent policy, the lifetime of every agent under a live root, and messages between a person's own sessions.

## Status

Built and described in `docs/concepts/delegation.md`: turn origin (a host
notice's turn is not the person's; person-only tools refused in it), the
sub-agent policy (`set_subagent_policy`: allowed models, model per mode,
parallel limit), agent lifetime under a subreaper keeper
(`tests/root_lifetime.rs`, `formal/tla/ChildLifetime.tla`) and peer notices
(`NoticeFrom::Peer`). `sven team` is deleted.

## Not started (outside this release)

- The sub-agent policy kept across a restart (a `Context` fact or the session
  store), a configured default (`delegation.subagents`) and `/subagents`
  commands that set it without the model.
- Durable notice hand-off: a host acknowledges a notice only after its
  session recorded it, and drops a repeated one (today a notice a full or
  closing session refuses is lost).
- Lifetime on macOS and Windows (no subreaper there).
