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

## Left

- Root lifetime: every agent process is a root or bound to a live root and
  ends with it (SIGKILL included), with a TLA+ model of the lifetime protocol.
- Subagent policy: model allow list, model per mode, parallel limit (default
  8, or unlimited), set by the person by command or sentence, enforced by the
  `task` tool and `plan_tasks` alike.
- Peer notices: a second notice frame and origin for another session's
  message, and a notice acknowledged only after the session recorded it.
