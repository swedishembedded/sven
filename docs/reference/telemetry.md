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
name or arguments, a command, a path or an error's wording. The
[terminology](terminology.md) defines the words used here.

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
| `non_interactive` | `--headless`, a prompt on the command line, `sven harness`, a sub-agent | no |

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
| `tool_started`, `tool_ended` | a tool call starts and finishes | `outcome` (`failed` with `tool_error` when it ended in error, `document_budget` when the host's document budget refused a conversion), `duration_ms` |
| `subagent_started`, `subagent_ended` | a sub-agent starts and finishes | `outcome`, `reason` `subagent_error`, `duration_ms` |
| `awaiting_input` | the turn asks the person a question, or waits for a tool call to be allowed | |
| `interrupted` | a restart of the host cut off an operation, found as its session opens again ([Recovery](#recovery)) | `operation` (`model_request`, `tool`), `resumable`, `outcome` `interrupted`, `reason` `host_restart` |

`outcome` is `completed`, `cancelled` (the person stopped it), `failed` or
`interrupted` (it never ended: its execution ended first). `reason` is a
stable code: `model_error`, `tool_error`, `agent_error`, `subagent_error`,
`host_restart`, `document_budget`. A reader takes a value it does not know as `unknown`.

An execution is named by the batch's `run`, `session_id` and `execution`,
which grows with every execution of the run. The event's own `seq` grows with
every activity event of the run, so it grows strictly within a session too
(with gaps); with `run` it tells an event sent again after a reconnect from a
new one, as the batch's envelope `seq` does.

### Trace context

A server that traces its requests puts the W3C Trace Context of a message in
its `send_input` command: `traceparent` and, optionally, `tracestate` (at most
512 bytes; a longer one is dropped). The host's turn for that message is a
child span of that trace, and every `session` event the host uploads while the
turn runs carries the turn's own context on its envelope, so the server joins
the trace by its id:

```json
{"seq": 43, "traceparent": "00-0af7651916cd43dd8448eb211c80319c-9c1d0e2b7a4f5e66-01",
  "tracestate": "vendor=1", "event": {"type": "session", "session_id": "6f1c...", "event": {...}}}
```

Events outside a traced turn, and from a host or server that does not send
the fields, carry none. A missing or invalid `traceparent` starts a trace of
the host's own and sends none; the context identifies and never authorizes.
The model requests of a traced turn carry it as HTTP headers and its
sub-agents get it in their prompt (`docs/reference/acp.md`, "Trace context").

### Stages of a turn

Each finished stage of a traced turn is one `tracing` event on the
`sven::trace` target (fields `trace_id`, `span_id`, `parent_span_id`, `stage`,
`start_unix_ms`, `duration_ms`, `outcome`) and one record in the session's
bounded log. Every stage is a child span of its turn; `stage` is one of a
fixed set, so a record never holds a prompt, a path or any content. The stages
run one after the other, in the order below, so their durations sum to no more
than the turn's (a compaction inside `prompt_build` is the one nesting: its
`model_request` lies within it).

| `stage` | what it times | how often |
|---|---|---|
| `turn` | the whole turn, from the input to its answer | every turn |
| `workspace_prepare` | the conversation's directory, scratch space and runtime context | once per session, in its first turn |
| `model_probe` | asking the model server what it serves | once per session |
| `mcp_connect` | starting the connections to the configured MCP servers | once per session |
| `mcp_wait` | waiting for every MCP server to answer (bounded by the session's wait), and for the servers marked required | once per session |
| `skills_load` | reading the skills the session offers, the signed-in server's included | once per session |
| `context_build` | wiring the project knowledge the tools search | once per session |
| `memory_open` | opening the memory store (builds with the `memory` feature) | once per session |
| `tool_registry` | building the tool registry | once per session |
| `system_prompt` | composing the system prompt and seeding the conversation | once per session |
| `kernel_start` | assembling the executors and starting the kernel | once per session |
| `prompt_build` | building one model request, up to the request itself | every turn, and again for each tool round |
| `model_request` | one request to the model server, streamed to its end | every model request |
| `sub_agent` | one run of the `task` tool | per sub-agent |
| `turn_close` | the last event uploaded and the conversation kept, after the last token | every turn |

A session opens inside its first turn, so the first turn's `turn` record is
longer than a later one by exactly the once-per-session stages; the gap
between `turn` and the sum of its stages is what no stage covers.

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
  process it started that still runs. CPU is the tree's time since the
  previous measurement over the wall time between them, each running
  process counting its own time and that of the children it already reaped,
  so a command that started and ended between two measurements is counted,
  and none twice. Memory is the resident set of the processes that run now.
  Measured from `/proc` on Linux at most every 15 s; on other platforms
  `{"state": "unavailable", "reason": "unsupported_platform"}`,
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

## Limits the server sets

The server decides how much a host takes on; the host keeps to it locally
(SE-CAP-001 11.1). Every host that keeps limits says `limits` among its
capabilities (`x-sven-capabilities`). The server then sends, on the host's
command stream, after the host attaches and again whenever a limit changes:

```json
{"seq": 12, "command": {"type": "set_limits", "subagents_max": 4,
                        "documents_max": 2, "document_memory_mb": 1024}}
```

- `subagents_max`: the most sub-agents (`task` delegations) running at once
  on the host, all its sessions together. Past it a delegation waits in line,
  first come first served across the host's sessions, and starts when one
  ends or the limit rises; it never fails for waiting, and its result says it
  waited for the server's limit. `0` refuses every delegation, waiting ones
  included, with a reason the agent reads. Lowering it stops no running
  sub-agent. Absent or `null`: no limit (a host starts with none).
- `documents_max`: the most document conversions (`document_convert`)
  running at once on the host, all its sessions together: the document
  processing budget. A conversion past it is refused at once, before it
  reads anything (a conversion can run for hours, so it does not wait): its
  result begins "Refused by the document processing budget:" and says why,
  and its `tool_ended` fails with the reason `document_budget`. `0` refuses
  every conversion. Lowering it stops no running conversion. Absent or
  `null`: no limit.
- `document_memory_mb`: the memory, in MiB, of one document worker (the
  confined `sven document worker` process a hosted host parses a document
  in): the address space the worker limits itself to (`setrlimit`) before it
  reads. It only ever lowers the host's own limit (1024 MiB), never raises
  it, and applies to workers started after it arrives; a running worker
  keeps the limit it started with. Absent or `null`: the host's own.
- Conversions a delegated sub-agent runs are its own `sven` process's and
  are not counted against `documents_max`; their workers keep the host's own
  memory limit.
- The latest command taken applies until another comes or the host stops; a
  command sent again is harmless. A field the host does not know is ignored,
  so a server may add limits.
- A waiting sub-agent is neither started nor shown: `subagent_started` and
  the status's `subagents_active` count only the ones that run.

An older host never says `limits` and the server sends it nothing (no limit,
as before); an older server never sends the command and the host keeps no
limit, and a server from before the document budget sends only
`subagents_max`: the host then keeps no document budget, as before. The session's own policy (`set_subagent_policy`, the person's
`max_parallel`) applies first, then the host's slot.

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

`make test/e2e/recovery` kills a real `sven rc` host outright while a shell
call runs (`crates/capacity/tests/host_recovery.rs`, against the capacity
self-test's scripted server), starts it again, opens the session and has it
continue the answer: the model request and the call are reported interrupted
(the call not `resumable`), the warning is shown, and the command's side
effect is there exactly once.

### The full-screen UI and headless runs

They keep the same in-flight record (`sven_session_store::inflight`) beside
the session's trajectory, as `<trajectory>.inflight`: the full-screen UI for
every session it runs here, a headless run for the trajectory it writes
(`--trace`, which `--resume` maps onto, else its automatic log). A turn is
noted with its first event, each call as it starts and finishes; a headless
run writes its trajectory as each call starts and finishes, so a call it was
running is in it. When the session is opened again (`sven --resume`, choosing
it in the full-screen UI, a headless run continuing the trajectory), what is
left was interrupted: each call kept without a result is answered as
interrupted (safe to run again only when it only reads), the person is told
which calls may have taken effect (a line in the conversation, or
`[sven:warn] interrupted: ...` on standard error), and nothing runs again on
its own. The record is taken once. A run stopped by a signal it can handle
ends its calls itself (their result says how they were stopped); the record
matters when the process is killed outright or the machine stops
(`tests/local_recovery.rs`).

## Capacity verification

`sven-capacity-clients` (`crates/capacity`) answers "how many sven clients can
this machine host against a server?". It launches N instances of one of seven
workload profiles, holds them for a duration, stops every process it started
and writes one JSON result. The profiles are the ones of SE-CAP-001 appendix C
(`capacity/profiles` of the bench repository); the three that connect to a
server hold a `sven rc` host against it, the four agent profiles run
headless turns only (the agent runtime's own cost). It measures each
instance's process tree from outside with the same measurement a host
reports in its status (`sven_remote::process_tree`), so the figures mean what
the server's `sven_*` metrics mean.

```
make test/capacity/clients CAPACITY_PROFILE=WK-003 CAPACITY_INSTANCES=4 CAPACITY_SECONDS=600 \
  CAPACITY_SERVER=http://127.0.0.1:3000 CAPACITY_LOGINS=<dir> CAPACITY_OUT=<result.json> \
  [CAPACITY_TASK=<bench task dir>] [CAPACITY_CONVERSATIONS=<dir>]
make test/capacity/clients CAPACITY_PROFILE=WK-007 CAPACITY_INSTANCES=4 CAPACITY_SECONDS=600 \
  CAPACITY_OUT=<result.json> [CAPACITY_TASK=<bench capacity fixture dir>]
make test/capacity/clients CAPACITY_PROFILE=WK-008 ... CAPACITY_IRIS_MCP=<url> CAPACITY_IRIS_KEY_FILE=<file>
make test/capacity/clients SELF_TEST=1 [CAPACITY_OUT=<file>]
```

**Pacing** (every profile with turns). Without `CAPACITY_RATE`
(`--rate-per-minute`) each instance runs a closed loop: its next turn starts
when its last ended. With it, turns start on a fixed schedule whatever the
others' latency (an open loop, as independent people arrive): the rate is
spread evenly over the instances, instance `n` of `N` at `R` a minute
starting its `k`-th turn at `(k * N + n) * 60 / R` seconds into the hold, so
one instance may run several turns at once, each measured. `CAPACITY_TURNS`
(`--turns`) has each instance run that many turns; the hold then ends as soon
as every connected instance has run them, and `CAPACITY_SECONDS` only bounds
it. Either is refused for WK-004, which runs no turns. A turn that outlasts
the hold by two minutes is cut off (`failed`, "cut off") and its processes
stopped.

| profile | an instance is |
|---------|----------------|
| WK-003 `sven_turn` | a `sven rc --login-file` host, connected, and a closed loop of headless `sven --model mock` turns of the bench task (`tasks/smoke/hello-world`), each in a fresh copy of its repository; the host's idle cost is part of every figure |
| WK-004 `hosted_agent_resident` | a `sven rc --hosted --sandbox DIR` host with a sandbox of its own, resident |
| WK-005 `hosted_agent_turn` | such a host answering messages the server sends it |
| WK-007 `agent_web_research` | no host; headless mock-model turns of the capacity fixture `wk-007-web-research`: three `web_fetch` calls served by a stub web, notes committed |
| WK-008 `agent_iris_mcp` | no host; such turns of `wk-008-iris-mcp`: two knowledge tools of an isolated iris called over MCP |
| WK-009 `agent_documents` | no host; such turns of `wk-009-documents`: three documents read and searched, a summary committed |
| WK-010 `agent_subagents` | no host; such turns of `wk-010-subagents`: four sub-agents delegated at once, each writing its part |

**Sign-ins** (WK-003, WK-004, WK-005). `CAPACITY_LOGINS` holds one YAML file
per instance; the first N of its `*.yaml` and `*.yml` files in name order are
`i-0`, `i-1`, ... and fewer than N is refused before anything starts. For
WK-003 a file is what `sven rc --login-file` reads (`server:` and a
single-use `start_credential:`). For WK-004 and WK-005 it is the sign-in the
server writes to a hosted host's standard input (`server`, `control_url`,
`openai_base_url`, `token`, `workspace_id`, `workspace_name`, `account`).
Each must name `CAPACITY_SERVER`. A file's content is never printed. WK-007
.. WK-010 need neither a server nor sign-ins; the result's `server` is then
`null`.

**Agent profiles** (WK-007 .. WK-010). `CAPACITY_TASK` (`--task`) is a bench
capacity fixture, laid out as a bench task (`instruction.md`,
`mock-responses.yaml`, `workspace.toml` and its `workspace/` tree); the
default is the profile's own in the sibling bench checkout
(`CAPACITY_BENCH`, `../bench`). Every turn runs in a fresh copy of the
fixture's workspace, as its own `sven --headless --model mock` with the
fixture's script, and leaves in that copy (its `artifact_dir`) the files the
script writes and `tool-results.txt`: one line per scripted tool call of the
turn, its sub-agents' included, `<tool call id> ok` or `<tool call id>
error`, sorted. The calls are those the mock model's request log shows
answered (the log is shared by the turn's sub-agent processes); an `error` is
what the run's own standard error reported. Bench verifies the files by
digest.

- WK-007 serves the fixture's `pages/` for the host of its `web.toml`
  (`research.capacity.invalid`) from an in-process stub on loopback that
  acts as the HTTP proxy of every turn (`--egress-proxy`), and allows that
  host alone (`--allow-host`): `web_fetch` reaches the pinned pages, answers
  404 for any other path, and nothing else, the internet included.
- WK-008 gives each turn an MCP server named `iris` (`--iris-mcp`, the
  isolated iris' MCP endpoint, with the API key in `--iris-key-file` as a
  bearer token). sven names an MCP server's tool `<server>-<tool>`, so the
  script calls `iris-knowledge_search` and `iris-knowledge_context`. The key
  is written to a private configuration file in the work directory for the
  run and removed when it ends; it is never printed. Without both options
  the run is refused (status 2) with a message naming them
  (`CAPACITY_IRIS_MCP`, `CAPACITY_IRIS_KEY_FILE` for `make`).
- WK-009 reads and searches the fixture's `documents/`.
- WK-010's parent delegates four `task` calls in one round; the children are
  `sven` processes that read the same script.

**Result.** Schema 1: `profile`, `operation`, `server`, `instances`, `seconds`,
`arrival_rate_per_minute` and `turns_per_instance` (each only when asked for),
`started_at`/`ended_at` (RFC 3339), one `instance_results` entry per instance
and `totals`. An instance is `held` (connected and alive the whole duration),
`refused` (the server answered 403, 409 or 429 and said why: `reason` is
`HTTP <status>: <its sentence>`; a host says so on standard error as
`[sven:refused] <status>: <reason>`) or `failed` (it exited, crashed or did not
connect; `reason` has the host's last words). Every accepted turn is listed
once with a unique `turn_id` (`i-<n>-t<k>`), `completed` or `failed`; for WK-003
its `artifact_dir` is its own copy of the task's repository. `process_tree` is
the instance's host (none for an agent profile) plus its running turns, sampled once a second and at the
hold's start and end: `cpu_seconds` and `cpu_fraction_mean` are lower bounds
(a turn that starts and ends between two samples is not seen; a command a
sampled process ran and reaped in between is), `memory_bytes_max` is the
largest resident sum. Its `at_exit` is exact where the samples are not: as
the host and each turn end, the kernel's accounting of that process and of
every descendant it reaped is read (Linux, through a pidfd, before the tool
reaps it), and `cpu_seconds` adds them up (the trees are disjoint, so no
process counts twice), `largest_process_memory_bytes` is the peak resident
set of the largest single process of any of them, and `processes` how many
ended; `available: false` with a `reason` when one could not be read
(`unsupported_platform` elsewhere, `nothing_ended` when none did). An agent
profile's turns last well under a sample, so for them `at_exit` is the
figure that counts. The hold
begins when every instance has connected (an agent profile's is ready at
once), was refused or failed. `server` is `null` for a profile that connects
to none.

**Exit status** of `sven-capacity-clients`: 0 the result was written (whatever
the instances did), 1 the tool failed outside the workload or was interrupted
(SIGINT, SIGTERM: every process it started is stopped, no result is written),
2 refused before anything started. `make` reports any failed recipe as 2.

**Never a company server.** Hosts under `swedishembedded.com`,
`swedishembedded.net`, `agentsven.com`, `vemulator.com` and `home.arpa` are
refused; infrastructure's capacity driver holds the real guard.

**WK-005 against a live server.** A hosted host takes a turn only from the
server it is signed in to, as a command on its command stream when a person
writes in a conversation, and answers it with the server's own model API.
So each turn is a message sent through the server's own chat interface, as
its web application sends it: `CAPACITY_CONVERSATIONS` (`--conversations`)
holds one JSON file per instance, named as its sign-in (`i-00000.yaml`,
`i-00000.json`), with `chat_url` (on `CAPACITY_SERVER`), `conversation_id`
(a conversation of the person's that runs on their hosted environment),
`model` and `cookie` (the person's session; never printed). Each turn sends
the task's instruction (`CAPACITY_TASK`) as a new message there, follows the
answer until the server says it is done, and keeps the answer's text as the
turn's artifact (`answer.txt` in `<work>/answers/<turn id>/`). The server must
also answer with a mock model that follows the task's `mock-responses.yaml`.
A hosted agent has no shell or file tool, so the script's shell call is
refused in its sandbox and the answer is the script's after-tool reply;
bench's WK-005 verifies that answer by digest. The server's isolated test
deployment provides all of it and runs this tool against itself. Without
`CAPACITY_CONVERSATIONS` the live tool refuses WK-005 and says what is
needed.

**Self-test.** `SELF_TEST=1` runs every profile with the real `sven`
(two or three instances each) against a scripted server on loopback, the
tool's own stub web and a scripted MCP server on loopback, all offline: shape
and counts of every result, a refused instance, two closed-loop WK-003 turns
per instance with the pinned `hello.sh` digest, two open-loop WK-005 turns
per instance sent by the scripted server's person, two WK-005 turns per
instance through the chat interface (`--conversations`: the scripted server
serves `POST /api/chat/messages` and the conversation read, and cuts one
answer's stream short so the tool reads it from the conversation), two turns
per instance of each agent profile whose artifacts, `tool-results.txt`
included, are compared byte for byte with the fixture's `expected/`, the
MCP calls and key the scripted server saw, the guard and the refusals, and
that SIGTERM leaves no process behind. The profiles with turns hold until
every instance has run its turns; WK-004 holds one second, which no assertion
depends on. It waits for what the server and the tool report, never for a
clock, so a machine many times slower passes it too. The open loop's schedule
is tested on tokio's paused clock (`crates/capacity/src/pacing.rs`).

## Compatibility

Every field and capability here is additive. An older server ignores the
capability, answers the presence route with 404 (the client stops for the
run) and ignores event types and batch fields it does not know. An older sven
never calls the route and never says the capability; the server counts its
computer as a client whose people it cannot see.
