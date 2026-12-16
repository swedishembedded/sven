<!--
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

SPDX-License-Identifier: Apache-2.0
-->

# Presence and telemetry

What sven tells the server it is signed in to about who is using it and
what its sessions are doing, so the server can count its users and its load.
sven only reports; the server decides. Nothing here opens a port on the
person's machine: every report rides a request the client already makes, with
the key it already holds. No report carries a prompt, an answer, a tool's
name or arguments, a command, a path or an error's wording.

## Client kinds

One function (`ClientKind::of`, `sven-control`'s `presence` module) classes a
run of sven:

| kind | run | a person? |
|---|---|---|
| `cli` | the full-screen UI (`sven`, `sven --resume`, `sven rc attach --tui`) | yes |
| `ide` | `sven acp serve` started by an editor, or `sven rc --acp` | yes |
| `machine` | `sven rc` on a person's own computer | no |
| `environment` | `sven rc --login-file` in an environment a server provisioned | no |
| `hosted` | `sven rc --hosted` | no |
| `non_interactive` | `--headless`, a prompt or workflow on the command line, `sven harness`, a sub-agent | no |

## Presence

The full-screen UI and an editor's agent report the presence of the person at
them, with the key of their computer: the saved sign-in of `sven auth login`.
A run with no saved sign-in (a model provider's own key only) holds no such
key and reports nothing; neither does a sub-agent, nor any non-interactive run.

The client `POST`s to `{control_url}/presence` with that key at once:

```json
{"client": "cli", "instance": "cli-6f1c...", "generation": 4, "activity": true}
```

and again every `renew_seconds` of the answer `{"renew_seconds": 30,
"lease_seconds": 120}`, each wait scattered by up to a fifth either way (held
between 5 s and 10 min whatever the server says). `activity` says the person
used the client since the previous renewal: a key, a paste or a mouse action
in the full-screen UI, anything an editor sent its agent. Renewals, model calls
and other background traffic are never activity. On exit the client sends the
same body with `"disconnect": true` and waits at most 3 s for it to be heard.

| answer | what the client does |
|---|---|
| 200 | renews after `renew_seconds` |
| 409 `obsolete_generation` | starts a new generation and renews at once (three times in a row at most, then stops for the run) |
| 429 `too_many_requests` | waits its `Retry-After` |
| 404, 405 (an older server) | stops until it restarts |
| 401 `not_a_machine_key`, 400 | stops until it restarts |
| a 5xx, or no answer | tries again after the usual interval |

`instance` and `generation` come from a slot the client claims under sven's
state directory (`sven/presence/<client>-<n>.json`, locked while the process
lives): two clients running at once never share an instance, and the next
client in a freed slot, after a crash for example, renews the same instance
with a larger generation, which replaces the dead process's lease at once
rather than leaving it to expire. Without the directory the client renews as a
fresh instance of its own.

A `sven rc` host of a person's own computer says `presence` among its
capabilities when it attaches (`x-sven-capabilities`): the server then knows
the interactive clients of that computer report their own presence. A host of
an environment or a hosted host never says it.

## What a host's sessions are doing

A `sven rc` host (on a person's computer, in a server's environment, or
hosted) adds to its event uploads (`POST {control_url}/events`) what a server
needs to count executions and their load. Version 1 of the contract.

### Activity events

Among the batch's events, after the event that caused each:

```json
{"seq": 42, "event": {"type": "activity", "session_id": "6f1c...", "execution": 7,
  "seq": 19, "at_ms": 1765900000000, "kind": "tool_ended", "outcome": "failed",
  "reason": "tool_error", "duration_ms": 1830}}
```

| `kind` | when | extra fields |
|---|---|---|
| `execution_started` | a turn starts (the session goes `running`) | |
| `execution_ended` | it ends (the session goes `idle`, `completed` or `cancelled`) | `outcome`, `reason` when failed, `duration_ms` |
| `model_request_started` | the turn opens, or the tool results go back to the model | |
| `model_request_ended` | the model's response ends (its usage, a tool call, an error, or the turn's end) | `outcome`, `reason`, `duration_ms` |
| `tool_started`, `tool_ended` | a tool call starts and finishes | `outcome` (`failed` with `tool_error` when it ended in error), `duration_ms` |
| `subagent_started`, `subagent_ended` | a sub-agent starts and finishes | `outcome`, `reason` `subagent_error`, `duration_ms` |
| `awaiting_input` | the turn asks the person a question, or waits for a tool call to be allowed | |
| `interrupted` | a restart of the host cut off an operation, found as its session opens again ([Recovery](#recovery)) | `operation` (`model_request`, `tool`), `resumable`, `outcome` `interrupted`, `reason` `host_restart` |

`outcome` is `completed`, `cancelled` (the person stopped it), `failed` or
`interrupted` (it never ended: its execution ended first). `reason` is a
stable code: `model_error`, `tool_error`, `agent_error`, `subagent_error`,
`host_restart`. A reader takes a value it does not know as `unknown`.

An execution is named by the batch's `run`, `session_id` and `execution`,
which grows with every execution of the run. The event's own `seq` grows with
every activity event of the run, so it grows strictly within a session too
(with gaps); with `run` it tells an event sent again after a reconnect from a
new one, as the batch's envelope `seq` does.

### Status

Every batch carries `status`, the host as it is when the batch is sent:

```json
"status": {"contract": 1, "version": "9.1.0", "client": "machine",
  "observed_at_ms": 1765900000000, "last_meaningful_activity_ms": 1765899990000,
  "active": {"agent_task": true, "tool": false, "terminal": false, "background": true},
  "executions_active": 1, "subagents_active": 0,
  "process": {"state": "available", "cpu_millicores": 420, "memory_bytes": 183500800, "processes": 4}}
```

- `active`: an execution runs (`agent_task`), a tool call runs (`tool`), a
  terminal the server opened is open (`terminal`), a background command of a
  session runs (`background`).
- `last_meaningful_activity_ms`: the last activity event, message from the
  person in another client, terminal output, or background command starting
  or ending. Uploads, heartbeats, this status, usage reports and presence
  renewals never move it, so a server's idle timer can trust it.
- `process`: what sven's own process tree uses: this process and every
  process it started that still runs, each counted once by its own CPU time
  and resident memory (a parent's time for children it already reaped is not
  added). CPU is the tree's time since the previous measurement over the wall
  time between them. Measured from `/proc` on Linux at most every 15 s; on
  other platforms `{"state": "unavailable", "reason": "unsupported_platform"}`,
  and `"unreadable"` where `/proc` cannot be read. It is what sven sees of
  itself: the host's container or cgroup accounting, where there is one, is
  the authority. A hosted host reports it too: it is its own process tree,
  nothing of the host's.

### What a server computes from them

| metric | from |
|---|---|
| `sven_sessions_active` | `status.executions_active`, the latest per host (a gauge per host; sum over hosts) |
| `sven_subagents_active` | `status.subagents_active`, the same way |
| `sven_execution_duration_seconds` | `duration_ms` / 1000 of each `execution_ended`, counted once per (`run`, `session_id`, `execution`) |
| `sven_execution_failures_total{reason}` | each `execution_ended` with `outcome: failed`, by its `reason`, once per (`run`, `session_id`, `execution`) |

The process figures are per host and fit a gauge per host; the reasons are the
bounded set above.

## Recovery

What a `sven rc` host keeps so that a restart (a crash, a reboot, a stopped
process) neither loses work nor does anything twice. It recovers
conversations and the operations it knows of, never arbitrary processes: a
command a tool call had started dies with the host.

| kept | where | when |
|---|---|---|
| the conversation, tool calls and results included | `<data dir>/sven/remote/sessions/<session>.json` | after each finished turn, each finished call, each notice, and as each call starts |
| the standing goal | `<session>.goal.json` | when it changes |
| what is in flight: the turn being answered, each call started and not finished, and whether running it again is safe | `<session>.inflight.json` | at a turn's start, as each call starts and finishes; removed when the turn ends |
| commands taken from the server | the server, until the host acknowledges them | a command not acknowledged is sent again; the host drops a `seq` it already took |
| events not yet stored | the host's upload queue | sent again until the server stores them; `(run, seq)` makes a resend harmless |

All three files are the owner's alone and replaced atomically. When the
server opens a session again after a restart, the host reads what it kept:

- A turn that was being answered is continued when the server asks for its
  request again, from the work it had done, rather than started over. A model
  request is safe to repeat (it changes nothing outside the run), so it is
  `resumable`.
- A tool call left without a result gets one saying it was interrupted. Only a
  call to a tool that only reads (`read_*`, `grep`, `search_*`, `list_*` and
  the like: `is_retry_safe_tool`) is said to be safe to run again. Every other
  call (a command, a write, a web or MCP call, a sub-agent) is said to have
  maybe taken effect, so the agent checks before doing it again. The host
  never runs any call again on its own.
- Each cut-off operation is reported as an `interrupted` activity event with
  its `operation` and `resumable`, and, when a call may have taken effect, the
  conversation shows a warning saying so.

## Compatibility

Every field and capability here is additive. An older server ignores the
capability, answers the presence route with 404 (the client stops for the
run) and ignores event types and batch fields it does not know. An older sven
never calls the route and never says the capability; the server counts its
computer as a client whose people it cannot see.
