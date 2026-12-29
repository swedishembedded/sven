<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# Design history

Architecture decision records explain why the framework looks the way it
does. Each record describes the situation at the time it was written. They are
history, not instructions: the current behaviour of sven is described in the
guides, concepts and reference sections, and where a record and the reference
disagree, the reference is right.

| Record | Decision |
|--------|----------|
| [ADR 0001](0001-delete-graph-dsl.md) | Remove the graph-machine DSL in favour of Rust `Machine` implementations |
| [ADR 0002](0002-delete-trajectory-exporter.md) | Remove the exporter that turned trajectories into training data |
| [ADR 0003](0003-agents-as-typed-objects.md) | Treat agents as typed, resumable objects behind an SDK |
| [ADR 0004](0004-programmable-harnesses.md) | Define agent programs as YAML that compiles through the kernel |
| [ADR 0005](0005-declarative-harness-v2.md) | Add a declarative harness v2 language that lowers tasks, gates and iteration onto the v1 machinery |
| [ADR 0006](0006-v2-is-the-only-harness-language.md) | Make the workflow language the only harness language and remove the step-map document language |
| [ADR 0007](0007-user-seat.md) | Make the counterpart of an interactive task a pluggable seat, live or simulated, with provenance and measured leakage |
| [ADR 0008](0008-confined-folder-host.md) | Confine a remotely driven `sven rc` on a person's computer to its working directory with Landlock, failing closed unless explicitly opted out |
| [ADR 0009](0009-loop-language-extensions.md) | Add task goals, person gates, command tasks and artifact values as workflow constructs lowered onto the one machine, keeping the `tool` step and `parallel` removed |
| [ADR 0010](0010-person-gate-names-a-role.md) | Let a person gate name the role that decides, carried in its event and enforced by the host, not the engine |
| [ADR 0011](0011-one-interaction-model.md) | Make one pure interaction model the only interpretation of a conversation for every surface, with frames that name their place in an answer, settings entries, tool entities and person gates that name their subject |
| [ADR 0012](0012-loops-in-a-conversation.md) | Let a loop drive the conversation's own agent (`context`), rest Blocked instead of failing when a person must decide, and run a step again (`rerun`), on the one engine |
| [ADR 0013](0013-journal-versions.md) | Record editing, rerun, retry and removal of messages as append-only journal entries (`version_started`, `entries_withdrawn`), offered by the capability `journal-versions` and folded by the interaction model |
| [ADR 0014](0014-journal-facts-of-a-server.md) | Record what a server decides about a conversation (the writer and files of a message, approval details, a move, the context window) as additive fields and kinds, offered by the capability `journal-facts` |
