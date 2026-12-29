# ACP - Agent Client Protocol integration

Sven implements the [Agent Client Protocol (ACP)](https://agentclientprotocol.org) so that ACP-aware editors (JetBrains, Zed, VS Code with the ACP extension, etc.) can drive it directly over a stdio JSON-RPC 2.0 transport without any additional daemon or relay.

## Architecture

The server runs in-process, as a single stdio JSON-RPC 2.0 endpoint:

```mermaid
flowchart TD
    IDE["ACP client\n(IDE plugin)\ninitialize / new_session / prompt\ncancel"]

    IDE <-->|"stdio\nJSON-RPC 2.0"| LOCAL

    subgraph local ["sven acp serve"]
        LOCAL["SvenAcpAgent\n─────────────────\nKernelAgentSession\n(HSM kernel via RuntimeBuilder)\nToolRegistry / sven-tool-registry\nsven-model provider\ntokio LocalSet"]
    end
```

### `sven acp serve`

The process reads the sven configuration (`~/.config/sven/config.yaml`), opens a fresh kernel session per ACP session through the shared `sven_frontend::SessionController` (which assembles it with `sven_bootstrap::RuntimeBuilder` and wraps it in a `KernelAgentSession`), and drives it directly. A mode change, or a model the agent switched to, rebuilds the session through the controller with the conversation and the MCP servers carried over.  Notifications (text deltas, tool calls, plan updates, mode changes, usage) are streamed back to the client as `session/update` notifications.

## Running

```sh
# Start the ACP agent server (blocks until the IDE disconnects)
sven acp serve
```

The same server is built as the standalone binary `sven-acp` (`sven-acp serve`,
same flags). `-v` and `-vv` raise the log level; logs go to stderr because
stdout is the transport.

`--model MODEL` (bare name or `provider/model`; also read from `SVEN_MODEL`) and
`--provider PROVIDER` (also `SVEN_PROVIDER`) override the configured model. The
flags below bound the server, each only lowering what the configuration
allows; the `task` tool passes its sub-agent's budgets through them:

| Flag | Effect |
|------|--------|
| `--max-tool-rounds N` | `agent.max_tool_rounds` becomes at most `N` |
| `--max-completion-tokens N` | `agent.max_completion_tokens` becomes at most `N`: every completion of the process together (see [Run budget](configuration.md#run-budget)) |
| `--max-turns N` | `agent.max_turns` becomes at most `N` completions of the process |
| `--max-output-tokens TOKENS` | the model's output-token cap becomes at most `TOKENS` |
| `--wall-clock-secs SECS` | the server, and every session in it, stops after `SECS` seconds |
| `--disable-tool NAME` | the sessions never offer nor run `NAME` (repeatable; adds to `tools.disabled`) |
| `--permission-timeout-secs SECS` | a tool call waits `SECS` for the client's permission answer before it is denied (default 60, at least 1) |
| `--approval auto\|manual` | whose policy decides which calls go to the client (see below; default `auto`) |
| `--command-patterns JSON` | replaces `tools.deny_patterns` and `tools.auto_approve_patterns` with `{"deny": [...], "auto_approve": [...]}` |
| `--evidence-store DIR` | opens the chunk store of the delegating session, read-only (see [delegation](../concepts/delegation.md#sharing-the-store)); only `<root>/.sven/context/<session id>` is accepted |

Under `--approval auto` (the default) the agent's own gate asks nobody, and
a tool whose policy is `Ask` (`shell`, `write_file`, `edit_file`, MCP tools,
...) is put to the client with `session/request_permission` - the client's
choice whether to ask its user. Under `--approval manual` every call that is
not read-only is put to the client instead. Every request names the
capability the call exercises in its `_meta` (`"sven.capability":
"WriteFile"`, ...). Either way a call is denied if no answer arrives within the permission
timeout, so a client that never answers never stalls the session. The `task`
tool starts its sub-agents with the parent's approval mode and command
patterns, so a manual parent sees every call of its sub-agent that is not
read-only.

A session is an agent session and offers no modes (`session/set_mode` accepts only `agent`, see below). A model the agent switches to (`system` switch_model) takes effect
from the session's next turn.

ACP carries no question from the agent to the client, so an explicit question
is answered at once: "No user is available to
answer this question. Proceed on your best judgement and state the assumption
you made."

Each prompt response reports the tokens the turn used (`usage`: input,
output, total), so a client that pays for the agent can charge them.
When a run budget is in force (`agent.max_completion_tokens`,
`agent.max_turns`, or the flags above), the response's `_meta` also carries
`sven.run_budget_spent`: the completion tokens and completions (`turns`) the
turn took of it. A turn that ends because the budget refused its next
completion is no error: it stops with `max_tokens` (the token bound) or
`max_turn_requests` (the completion bound).

A session offers no modes. `session/set_mode` is served for editors of the
previous release, for one major: `agent` succeeds and changes nothing (every
session is an agent session); `plan` and `research` are refused with
`invalid_params`, because a mode cannot change once the session is open and
accepting one would let the editor believe tools are restricted when they are
not; any other word is refused naming the modes. A client
that must hold a session to fewer tools names its mode when it opens it:
`session/new` with `_meta: {"sven.session_mode": "research" | "plan" |
"agent"}` builds the session in that mode, and the response's `_meta` echoes
`sven.session_mode` with the mode it was built in. Any other word is refused
(`invalid_params`). sven's own `task` tool opens every sub-agent this way and
stops one that does not echo the mode it asked for, so a sub-agent never has
more tools than its parent allowed.

## Host front: `sven rc --acp`

`sven acp serve` runs sessions of its own, in memory, for the one client
that started it. `sven rc --acp` is the other way round: the process is an
ordinary `sven rc` host, connected to its remote-control server, and ACP on
standard input and output is how the program that started it (an editor)
supervises it and takes part in its conversations. The conversations live at
the server and are open in its interface at the same time; the host answers
every turn, whichever side wrote it. The host's own lines go to standard
error.

On Linux and macOS the host outlives its clients. `sven rc --acp` connects to
the host running for the folder, through a socket in a directory only this
user may enter (`<temp>/sven-hosts-<uid>/`, the socket `0600`), and relays
its standard input and output to it; when there is none it starts one
(`sven rc --serve-local`, detached, its lines in a log beside the socket)
and connects. Every client of the folder (two editor windows, a reloaded
window) shares that host and its conversations; each may lend it tools
(below), withdrawn when that client goes. The host keeps working with no
client connected, until a client sends `sven/host/stop` or its server lets it
go; a host that was never signed in ends a few seconds after its last client.
`sven/host/stop` also ends a host that is not signed in: it stops listening at
once and ends when its clients have the answer. A confined host cannot read a
sign-in saved after it started, so a client that signed in with `sven auth
login` stops it, and the next `sven rc --acp` starts a host that reads it.
On Windows the host lives as long as the connection.

| ACP | What the host does |
|-----|--------------------|
| `initialize` | Advertises `loadSession` and `sessionCapabilities.list`; `_meta["sven.capabilities"]` lists the host capabilities a client gates its controls on (`conversation-loops`: the loop actions of a conversation's own loop, never a version number); `_meta["sven.host"]` is the host's state: `{"state": "signed_out"}`, or `connected` with the server, the host's name, account, environment and working directory. Without a sign-in it offers the auth method `sven` |
| `authenticate` (`sven`) | Signs in as `sven auth login` does, saves the sign-in, and starts the host. The client is the person's browser and keyboard: `sven/auth/open` `{url, paste}` asks it to open the sign-in page, `sven/auth/message` `{text}` carries the sign-in's lines, and with `_meta: {"paste": true}` (a browser that cannot reach this machine, as from a container or over SSH) the page shows a code that sven asks for with the request `sven/auth/code`, answered `{code}`. `_meta.server` signs in to another server. The verifier, the code exchange and the key stay in sven. Before it, the session methods answer `auth_required` |
| `session/new` | Starts a conversation at the server on this host's environment, with an id the host chose, and opens its session |
| `session/list` | The conversations of this host's environment at the server, latest first, paged (`cursor`); `_meta["sven.conversation"]` carries `model`, `running`, `waitingForApproval`, `autoApprove` (when the server says) and `archived`; `_meta["sven.archive"]` is `active` (the default), `all` or `archived` and says which conversations are listed |
| `session/load` | Replays the conversation as the server holds it (its shared document) as `user_message_chunk`, `agent_message_chunk`, `agent_thought_chunk` and `tool_call` updates, and reports it from then on |
| `session/prompt` | Posts the text (text blocks, embedded text resources as `<file uri=...>`, links to anything but a local file as `@uri`) to the server as the person's message, with a request id so a retry starts nothing twice; pictures (at most 20 MiB each) and `file://` links are uploaded to the conversation first and go with the message as its attachments. The server orders the message with messages from anywhere else and asks the host to answer. Resolves when that turn ends, after every event of the turn has been sent: `end_turn`, or `cancelled` |
| `available_commands_update` (to the client) | The slash commands the host's sessions run, for every open conversation, when a conversation is opened |
| `session/cancel` | Stops the turn this client started (`cancel_session` with its answer id) |
| `session/request_permission` (to the client) | A call waiting for a decision; the answer goes to the server, so every place the conversation is open shows it. A decision made elsewhere first is announced with `sven/permission_resolved` |

The host's state changes are told with `sven/status` (the same object as
`sven.host`; `stopped` when the host ends).

A turn started elsewhere in a conversation the client opened arrives as
updates outside any prompt: first the person's message as
`user_message_chunk`, then the answer. The client's own message is never
echoed back, also when the host takes it before the server has answered the
post. A conversation that appears from elsewhere is announced with
`sven/sessions_changed`; list again to see it.

A client that draws sven's events itself says so in `initialize`:
`_meta: {"sven.events": true}`. Every event of an open session then comes
whole, as `sven/session_event` `{sessionId, answerId, event}` (the
`SessionEvent` JSON the host uploads to its server), instead of as ACP
updates; a turn from elsewhere starts with `sven/user_message` `{sessionId,
text, answerId}`; the host's other news (goals, slash commands, call
descriptions, background jobs) comes as `sven/host_event`; a loaded
conversation's messages come whole as `sven/history` `{sessionId, messages}`
before its updates. A client that fell behind gets `sven/resync`
`{missed}` and reloads what it shows. The extension request `sven/models`
answers the server's model catalogue as its own interface presents it;
`sven/set_model` `{sessionId, model}` names the model the session's next
messages go with, which the server keeps as the conversation's model, as
when the person picks it in its own interface.
`sven/conversation/steer` `{sessionId, text, requestId?}` (answered
`{requestId}`) sends the text into the turn that runs in the conversation, as
the person's steering message, whichever surface started the turn, so long as
the client has the conversation open (loaded or created): the server hands it
to the host, the turn takes it at its next safe point and records it as a
message of the conversation. `requestId` names the steer so a retry steers
once; the front makes one when the client names none, and returns it. With no
turn running the request is an error, and a server that does not steer
refuses it as a message to a busy conversation.
The `initialize` response lists the extension
requests the front answers, by wire name, in `_meta["sven.extensions"]`
(`_sven/conversation/steer`, `_sven/conversation/archive` and `_sven/conversation/unarchive`, the two attach requests and the loop and journal
requests below).
`sven/attach/choices` `{q}` answers what can be attached from the signed-in
server for the text, as the terminal's attachment picker lists it:
`{choices: [{group, title, detail, reference}], knowledgeAway}`.
`sven/attach/content` `{reference}` answers an item's content,
`{name, data}` with the bytes in base64, for a client to attach when it sends
its message. Without a sign-in both are refused as "authentication required".
`sven/cancel_tool` stops one call, as for `sven acp serve`.

An agent's question (its `ask_question` tool) is put to whoever has the
conversation open: the host sends it as the `Question` session event (each
question with its options, `Which board? (options: nRF52 / STM32)`), and the
first answer from anywhere is the one: `sven/question/answer` `{sessionId,
id, answer}` from a client, or the server's `answer_question` command. A
`QuestionAnswer` event says what was answered. A question nobody answers
within ten minutes gets the agent the answer it gets with nobody there, so a
turn never waits for good.

A question may carry a page to open: the `Question` event then has a `link`
`{url}` beside `id` and `questions` (the field is absent on any other
question, which is told exactly as before). It is how the agent asks you to
connect an account (the page is your server's own, never a service's). Show the
whole address, open it only when the person accepts, and answer the question
with `accept` or `decline`. A client that does not know `link` still shows the
question as text, its two options and the address in it, and works.

What a person does to a conversation besides writing to it goes to the
server, done as from its own interface: `sven/conversation/update`
`{sessionId, title?, autoApprove?}`, `sven/conversation/delete`
`{sessionId}`, `sven/conversation/archive` and `sven/conversation/unarchive`
`{sessionId}` (out of the default list and kept, and back in it; the state is the
server's, a session that only lives here has none), `sven/conversation/regenerate` `{sessionId}` and
`sven/conversation/edit` `{sessionId, messageId, text}` (each answering the
new turn's `{answerId}`; its events follow, its message is not echoed back),
`sven/conversation/cost` `{sessionId}` (`{chargedMicroUsd}`, a decimal
string), and `sven/files/read` `{sessionId, fileId}` (`{mediaType, data}`,
base64, at most 25 MiB). `session/list` searches titles with `_meta:
{"sven.q": "..."}`.

A client lends the host's sessions its own tools while it is connected:
`sven/environment/tools` `{name, server, preload}` adds `server` (an
`mcp_servers` entry, such as an editor's loopback MCP server with its bearer
token) under `name`, its tools being `<name>-<tool>`, and offers the tools
`preload` names in full from the first request; without `server` it
withdraws them, and they are withdrawn when the client disconnects. A session
opened afterwards has them; every idle session is let go when they change, so
its next message opens it with the tools there are now; a turn that runs
keeps what it had. A server the configuration names under the same name wins.

Dictation runs in sven, as in the terminal UI: `sven/voice/start`
`{model?, language?, livePreview?}` opens the microphone of the machine
sven runs on and transcribes each phrase at the host's server with its key
(the model defaults to the one the terminal UI uses), `sven/voice/stop`
stops listening and still transcribes what was heard, and `sven/voice/cancel`
drops it. What it hears comes as `sven/voice/event` `{kind}`: `level`
`{level}`, `partial` `{seq, text}`, `final` `{seq, text}` (in order),
`error` `{message}` (no microphone, for one) and `stopped` `{reason}`. The
client puts the text into the person's draft; nothing is sent on its own. A
sven built without the `voice` feature refuses `sven/voice/start`.

### Loops and the journal

A conversation's loop and its journal are reached as through the server's
loop commands (`loop_command`, [remote control](../guides/remote-control.md)):
the host carries out a command from a client with the same code, once per
request id, only against the state it was made against, and records its
outcome in the conversation's journal. Each request is listed in
`_meta["sven.extensions"]`.

| Request | Params | Answer |
|---------|--------|--------|
| `sven/loop/command` | exactly `loop_command` without `type`: `{session_id, request_id, against: {run?, revision_digest?, step?, attempt?, item?}, action, ...}`, `action` one of `start` (`revision`, `digest?`, `inputs?`, `thread?`), `open` (`revision`, `digest?`, `source?`), `start` with no `revision`, `fill` (`field`, `value`), `rerun` (`step`, `with_stale?`, `confirm?`), `keep_stale` (`step`), `stop_step` (`step`; a person's "Stop here": the running step rests Blocked as "stopped by you"), `retry` (no fields; for a host that offers `loop-retry`), `close`, `save` (`name?`, `as_new?`, `template?`, `keep_literals?`) and `library` (`query?`), all for a host that offers `conversation-loops`), `pause`, `resume`, `cancel`, `edit` (`ops`), `steer` (`text`), `answer_gate` (`gate`, `verdict`, `findings?`, `by?`, `comments?`, `subject?`), `goal` (`control`: `change` with `objective`, `clear` or `met`; `by?`) or `resolve` (`task`, `decision`: `done`, `redo` or `skip`; `by?`) | `{outcome: "accepted" \| "refused", reason?, state, result?, entry}`: `state` is the state the command left (accepted) or the state as it is (refused, what a stale command should have been made against); `result` answers `keep_stale` (`{kept_stale}`), `save` (`{saved}`) and `library` (`{loops: [{name, description, origin, inputs}]}`); `entry` is the outcome's journal entry id |
| `sven/loop/plan_view` | `{sessionId}` | `{revisionDigest, view}`: the plan view (`sven-plan-view/1`, [harnesses](harnesses.md)) of the revision the loop holds, both `null` when it holds none |
| `sven/journal/read` | `{sessionId, after?, thread?, kinds?, limit?}` | `{entries, head, more}`: the entries numbered after `after` (default 0) of that thread and those kinds (all when absent), at most `limit` (at most 500), as written; `head` is the number of the journal's last entry, `more` says more matching entries follow |
| `sven/journal/entry` | `{id}` (`<conversation>#<seq>`) | `{entry}`, `null` when there is none |

A request id the journal already holds an outcome for is answered with that
outcome and has no second effect, whichever client or the server sent it
first. A command the host never journals an outcome for (it cannot write the
journal) is an error after two minutes; its outcome, if any, is in the
journal later. A malformed request (no request id, a session or entry id that
is not one) is `invalid_params`.

Once a client has read a conversation's journal, it is told each entry
numbered after the `head` of that read with the notification
`sven/journal/appended` `{sessionId, entries}`, in order and once, as the
host writes them: a loop's entries at each step, a turn's when it ends, a
command's outcome at once. Every attached client is told the same entries.
Entries are kept by number: one may be both in a read and in a notification.
A client that got `sven/resync` is told what it missed. Draw a loop from
`sven/loop/plan_view` and the entries; prefer them to the `sven.harness`
thought lines of the [event mapping](#event-mapping), which stay for clients
of `sven acp serve`.

An action the host does not know is refused and recorded.

## IDE configuration

### VS Code (ACP extension)

Add to `.vscode/settings.json` or user settings:

```json
{
  "acp.agents": [
    {
      "id": "sven",
      "name": "Sven",
      "command": "sven",
      "args": ["acp", "serve"],
      "env": {}
    }
  ]
}
```

### JetBrains IDEs (AI Assistant / ACP plugin)

Open **Settings → Tools → ACP Agents** and add a new entry:

| Field       | Value                                   |
|-------------|------------------------------------------|
| Name        | Sven                                     |
| Command     | `sven`                                   |
| Arguments   | `acp serve`                              |
| Environment | *(empty)*                                |

### Zed

Add to `~/.config/zed/settings.json`:

```json
{
  "agent_servers": {
    "sven": {
      "type": "custom",
      "command": "sven",
      "args": ["acp", "serve"]
    }
  }
}
```

## Session modes

None are offered. A session always runs as an agent: `new_session` and
`load_session` answer without `modes`, `session/set_mode` accepts only `agent`
(a no-op, kept for editors of the previous release; `plan`, `research` and any
other word are refused), and no `CurrentModeUpdate` is sent, so a client shows no mode
picker. A mode picked in the terminal (`--mode research`, `plan` or `agent`)
does not reach an editor.

## Event mapping

The bridge layer in `crates/acp/src/bridge.rs` translates sven's internal `AgentEvent` stream into ACP `SessionUpdate` notifications:

| `sven_machines::AgentEvent`      | ACP `SessionUpdate`             |
|----------------------------------|---------------------------------|
| `TextDelta(s)`                   | `AgentMessageChunk`             |
| `ThinkingDelta(s)`               | `AgentThoughtChunk`             |
| `ToolCallStarted(tc)`            | `ToolCall` (status: InProgress) |
| `ToolCallFinished { ... }`         | `ToolCall` (status: Completed/Failed) |
| `TodoUpdate(todos)`              | `Plan`                          |
| `ModeChanged(mode)`              | none (editors are offered no modes) |
| `Error(msg)`                     | `AgentMessageChunk` (prefixed `[error]`) |
| `ToolProgress` / `ModelWaiting { ... }` | `Plan` (empty heartbeat; resets the client's inactivity timer) |
| `ServedModelChanged { ... }` / `Warning(msg)` | `AgentThoughtChunk` (`[sven] ...`, a warning prefixed `warning:`; a notice, not answer text) |
| `TokenUsage { ... }`             | `UsageUpdate` (the request's prompt size against the context window, its ledger under `_meta`; or the reported cost in USD when the provider gives one) |
| `Harness { run_id, event }`      | `AgentThoughtChunk` (`[sven] harness: ...`, one line per step, gate verdict, verification and the run's end; `_meta["sven.harness"]` is `{run_id, event}` with the event as sven serializes it) |
| `TurnComplete` / `Aborted`       | *(no notification; closes prompt response)* |

`TextComplete` and `ThinkingComplete` carry nothing the deltas did not. Events not listed above (e.g. `ContextCompacted`, collab and sub-agent events) are not sent; they carry no information that ACP clients currently consume.

## Stopping one call

Besides `session/cancel`, which stops the whole turn, the server takes one extension notification, `_sven/cancel_tool`, with params `{"sessionId": "...", "toolCallId": "..."}`. It stops that one call of the session's running turn, by the `toolCallId` its `ToolCall` notification carried: the call is reported `Failed`, saying the person stopped it, and the turn goes on to its next reply. A call that already ended, or an unknown session, changes nothing.

sven sends it itself when it runs another sven as a sub-agent: each of the child's calls can be stopped from the parent, the terminal or the web, as the parent's own are.

## Trace context

A client that traces its requests puts the W3C Trace Context in the `_meta`
object of `session/prompt`: `"traceparent"` (`00-<trace id>-<span id>-<flags>`)
and optionally `"tracestate"`. Both are plain `_meta` keys; no standard field
or message changes, and a client or agent that does not know them ignores
them.

The prompt is then a turn of that trace: sven records it as a child span, and
each request it makes to the model server inside the turn is a child span
again, sent as the `traceparent` (and `tracestate`) header of the HTTP request
(the OpenAI-compatible, Anthropic, Google and Cohere drivers; not Bedrock or
brain over D-Bus). A prompt without a context, or with one that is not valid
(a malformed or all-zero `traceparent`), is served exactly as before and starts
a trace of its own. A `tracestate` longer than 512 bytes, or holding anything
but printable ASCII, is dropped; the trace is kept. The context identifies, it
never authorizes.

When the `task` tool starts a sub-agent inside a traced turn, the run is a
`sub_agent` stage of the turn, and the sub-agent's `session/prompt` carries a
child of the turn's context in its `_meta["traceparent"]` (and
`_meta["tracestate"]`), exactly as a client would send it: the sub-agent's turn,
and the model requests it makes, join the same trace. Outside a traced turn the
sub-agent is started without them.

Each finished stage of a turn (`turn`, `model_request`, `sub_agent` and the stages of opening a session and building a request, listed in `docs/reference/telemetry.md`) is one `tracing` event
on the `sven::trace` target with the fields `trace_id`, `span_id`,
`parent_span_id`, `stage`, `start_unix_ms`, `duration_ms` and `outcome`
(`ok`, `error`, `cancelled`), and one entry in the session's bounded record
log (256 records, the dropped ones counted). Records hold identifiers, times
and these fixed names only: never a prompt, a path or other content.

## Concurrency model

The ACP trait requires `?Send` futures, so the entire server runs inside a `tokio::task::LocalSet`.  Session state is held in a `RefCell<HashMap<...>>` (safe because `LocalSet` is single-threaded).  Each session's `AgentEvent` receiver is wrapped in a `tokio::sync::Mutex` so two prompts cannot drain the same session concurrently, and cancellation is implemented via a `oneshot` channel stored inside the session entry.

Notifications flow through a `mpsc::UnboundedSender<ConnMessage>` that is shared between the agent task and the I/O forwarding task.  The I/O task calls `AgentSideConnection::session_notification` (from the `acp::Client` trait) and sends an acknowledgement back to the agent task before processing the next event.
