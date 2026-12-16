<!--
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

SPDX-License-Identifier: Apache-2.0

Swedish Embedded AB implements solutions for measuring what an agent fleet
costs and how many agents a machine can host, for its clients. If your team
needs expertise in agent capacity measurement then you can procure our
services by sending an email to info@swedishembedded.com.
-->

# Terminology

The words sven uses for who is connected to a server and what its sessions are
doing. They are the terms of the capacity specification SE-CAP-001 (section 3
and its sven requirements, SVEN-001 .. SVEN-050) as sven's code and
[telemetry reference](telemetry.md) name them: one term for one concept. sven
only reports; the server counts and decides, so a term that is a count or a
judgment is the server's and says what sven reports for it.

Connected user, active agent and resident agent are never interchangeable: a
person is not an agent, an agent that works is not one that is merely
present, and a running environment (a server's own term) is neither.

## Clients

| Term | Meaning in sven | Named in code as |
|------|-----------------|------------------|
| client kind | What a run of sven is, as a server counts its clients. One function classes every run. | `ClientKind::of` |
| interactive CLI | The full-screen UI (`sven`, `sven --resume`, `sven rc attach --tui`): a person is at it. | `cli` |
| editor | An editor's agent over ACP (`sven acp serve`, `sven rc --acp`): a person is at it. SE-CAP-001 also calls it the ACP client or IDE. | `ide` |
| machine host | `sven rc` serving a folder of a person's own computer. The server's machine connection. | `machine` |
| environment host | `sven rc --login-file` in an environment a server provisioned. | `environment` |
| hosted | `sven rc --hosted`: a server's own hosted agent host. | `hosted` |
| non-interactive | A headless run, a CI runner, a harness, a sub-agent: nobody is at it. | `non_interactive` |
| app | A server's own kind for its web or desktop application. sven has no client kind of it and reports none. | |
| host | One `sven rc` process and the sessions it runs for a server. | |

## People

| Term | Meaning in sven | Named in code as |
|------|-----------------|------------------|
| presence lease | The server's record that a person is at a client, held for `lease_seconds` and renewed by the client's `POST /presence` every `renew_seconds`. sven renews it with the key of the person's computer; it never holds the lease. | `presence` module of `sven-control` |
| presence instance | One client's identity in presence: a slot of sven's state directory, so two clients at once never share one. | `instance` |
| presence generation | Grows each time a client claims a slot again, so the next client in a freed slot replaces a dead one's lease at once. Not an execution generation. | `generation` |
| connected user | A distinct person with a valid presence lease. The server counts them; sven reports presence only for the interactive CLI and the editor. | |
| active user | A connected user with recent meaningful activity. sven says whether the person used the client since the last renewal. | `activity` of a renewal |
| meaningful activity | What a person or an agent did that a server may take as use: a key, a paste, an execution, terminal output, a background command starting or ending. Uploads, heartbeats, status, usage reports and renewals are never it. | `last_meaningful_activity_ms` |

## Agents

| Term | Meaning in sven | Named in code as |
|------|-----------------|------------------|
| session | A conversation an agent keeps, named by a UUID. | `session_id` |
| execution | One turn of a session, from the person's message to its end. | `execution` |
| execution generation | The number that names an execution within a host's run; grows with every execution of the run. With the run and the session it names the execution (SVEN-022, SVEN-043). | `execution` of an activity event |
| sequence number | Grows by one for each event a host sends. An event's own number is unique within a run; with the run it tells an event sent again after a reconnect from a new one (SVEN-023, SVEN-024). The envelope's `seq` numbers uploads, an activity event's `seq` numbers activity. | `seq` |
| active agent | An agent whose session runs an execution now. sven reports the count of such sessions of a host and whether a tool, a terminal or a background command is active. | `status.executions_active`, `active.agent_task` |
| resident agent | An agent a server keeps hosted, whether or not it works: a `hosted` host. Present is not active. | `hosted` |
| sub-agent | An agent a session delegates to with the `task` tool. It runs as a process of its own (`sven acp serve`, client kind `non_interactive`) and counts against the sub-agent limit the server sets. | `subagents_active`, `subagents_max` |
| activity event | A report of a step of an execution: it starts or ends, a model request, a tool call, a sub-agent, a wait for the person, an interruption. | `activity` |

## Recovery

| Term | Meaning in sven | Named in code as |
|------|-----------------|------------------|
| recovery state | What a host keeps so a restart finds its sessions again: the kept conversation and the in-flight record beside it. A session opens again from it only when it is valid (SVEN-041, SVEN-045). | `sven_session_store::inflight` |
| in-flight record | The model request and tool calls a session had started and not finished, noted before anything else of them happens. | `InFlightRecord` |
| interrupted operation | A model request or tool call a restart cut off, found as its session opens again (SVEN-046). Reported as an `interrupted` activity event with its `operation`, whether it is `resumable`, and the reason `host_restart`. | `ActivityKind::Interrupted` |
| resumable | Repeating the interrupted operation changes nothing outside the run: a model request, or a call to a tool that only reads. Any other call is answered as interrupted and never run again by the host (SVEN-047, SVEN-048). | `resumable`, `is_retry_safe_tool` |

## Capacity verification

| Term | Meaning in sven | Named in code as |
|------|-----------------|------------------|
| instance | One client the capacity tool starts for a profile and measures: a host, or, for an agent profile, only its turns. | `i-<n>` |
| profile | A capacity workload (`WK-003` ...) of SE-CAP-001 appendix C that the tool runs `N` instances of. | `WK-<n>` |
| turn | One run of a profile's script by an instance, its own copy of the fixture, reported with a status and its artifacts. | `turn_id` |
