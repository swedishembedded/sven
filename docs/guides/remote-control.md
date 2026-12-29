<!--
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

SPDX-License-Identifier: Apache-2.0
-->

# Remote control

Remote control lets a web application, or any other client of a
remote-control server, start agent sessions that run **on your machine**:
in your checkout, with your tools, under your permission policy. You watch
and steer them from the server's interface. The machine only ever connects
out; nothing on it listens for connections.

## Sign in once

```bash
sven auth login
```

That signs in to the hosted sven service, `https://sven.swedishembedded.com`;
`--server https://example.com` signs in to another server instead. sven opens
your browser at the server's sign-in page (and always prints the link too);
sign in if asked and approve the connection. The browser then returns to a
port sven listens on for this one sign-in on this machine (`127.0.0.1`, a
port the system picks, closed afterwards), sven redeems the one-time code it
brought, checks the key the server issued and says `Authentication
successful`. This is the OAuth authorization code grant with PKCE over a
loopback redirect (RFC 7636, RFC 8252): the key never passes through the
browser or your clipboard, and the code is worthless to anyone but this
terminal, which alone knows the secret it was bound to. sven waits five
minutes; Ctrl-C cancels. If the connection is denied or the code is refused,
run `sven auth login` again.

On a remote or headless machine (over SSH, with `--no-browser`, or when no
browser opens) sven prints a link instead:

```text
Open this link in a browser signed in to https://sven.swedishembedded.com:

https://sven.swedishembedded.com/connect/sven/authorize?response_type=code&...

Then paste the code it shows here and press Enter:
```

Open the link on any machine, approve, and paste the code the page shows.

A server that predates this sign-in (its discovery document names no
`authorization_endpoint` and `token_endpoint`) gets the older device grant
(RFC 8628): sven prints an address and a short code to type there, and waits
while you approve. A server that offers neither must be updated first.

`--server` without a scheme means `http://` for this machine
(`--server localhost:3000`) and `https://` for any other. `--name` sets what
the server calls this machine; the host name by default.

Plain `http://` is accepted only for this machine (`localhost`, `127.x.x.x`,
`::1`); any other server must be `https://`, since the token and every
conversation would otherwise cross the network in the clear. The server's
discovery document must also name its control API, model API,
sign-in (authorization, token and code-page, or device) and MCP endpoints on the server's own origin (scheme, host and port);
sven refuses to sign in when one points elsewhere, so the token and model key
cannot be sent to a third party.

The sign-in is stored in `~/.config/sven/remote.yaml` (mode 0600).
`sven auth list` shows it; `sven auth logout` forgets it. Removing the
connection on the server revokes the token.

### Connected accounts

When the server offers connected accounts (accounts such as GitHub that you
connect once on the server, under Settings > Connectors), every sven session
on this machine gets the ones you allowed on it as the MCP server
`connectors`: the TUI, headless runs, `sven acp` and `sven rc`, hosted hosts
included. On the server each account lists your computers; switch this one
on there, and its tools appear (a running TUI picks them up at once). Their tools are named
`connectors-<service>_<account>__<tool>`. sven trades this machine's key at
the server for a token that lasts minutes and reaches them with that, so the
key itself never goes to the endpoint; the accounts' own sign-ins stay on the
server. A tool you allowed on the server runs without asking; for any other
the conversation asks you first ([details](../reference/mcp.md#connected-accounts)).
A call the server still needs your approval for says where to give it; approve
it there and ask again. `sven mcp list` shows whether `connectors` connects.
`mcp_servers.connectors` in your configuration replaces it, and
`connectors: {enabled: false}` turns it off.

An agent can ask you to connect an account from a conversation (the
`connector_find` and `connector_auth` tools): the question comes with the page
of the server to decide on, the same question as any other with the one
address in it, and answering it `accept` or `decline` is all `sven rc`
passes on. Nothing is connected until you decide on the server's own page.

## Take sessions

```bash
cd ~/src/project
sven rc
```

`sven rc` connects and shows up on the server as connected. Every
conversation started there for this machine becomes a session here, working
in the directory `sven rc` started in (`--working-dir DIR` for another).
This machine runs each session's tool calls and file edits, and only this
machine: every other place the conversation is open - the server's
interface, `sven rc attach` - watches it and sends messages to it.

`sven rc` shows up as connected before it has done its local housekeeping:
removing what it kept for conversations unused for 30 days, and reading the
slash commands it offers, happen beside the attachment. It starts to set up a
conversation's session as soon as it hears of the conversation, so the tool
servers and the project's context are loaded when the first message comes. The
first message waits for that setup. With tools disclosed on request (the
default of a hosted host) it does not wait for the tool servers: only the
`tools` tool waits for them. If the setup fails, the answer to the first
message says why, and the next message tries again.

`sven rc` stays connected: when the connection drops, or goes silent for a
minute (the server sends a keepalive every 15 seconds), it reconnects on its
own and picks up from the last command it took.

`sven rc` itself takes no input. Like `watch`, it shows what its sessions
do: one line per message, tool call and finished answer. To write to a
conversation, attach to it (below). Ctrl-C stops `sven rc`, any answer
in progress and every background command its sessions run, with everything
those commands started.

One `sven rc` runs every conversation of its directory at once, each a
session of its own with its own history, model, mode and tool approvals,
as if each were a separate `sven`.

A conversation has no mode to choose: its turns run as an agent's, and `sven rc`
no longer lists `mode` among its capabilities or offers `/mode`. A `mode` an
older server still sends on `new_session` or `send_input` is ignored.

A goal may have no turn limit (`/goal --turns unlimited ...`, or `"max_turns":
"unlimited"` in a goal command); the host reports it as `max_turns: null` in
`GoalUpdated`. `sven rc` says it takes this when it attaches
(`x-sven-capabilities: goal-unlimited`); a server offers "unlimited" only to a
host that says so, since an older host refuses the word.

While `sven rc` serves a person's own computer (not `--hosted`, and not started
from a `--login-file`, whose container the server's runner already measures) it
reports the machine's load, so a conversation's panel shows CPU, memory and
storage as it does for a server's own environments. `sven rc` says it does when
it attaches (`x-sven-capabilities: usage-report`); a host that does not report
never says so. Five seconds after attaching (the interval its first CPU figure
is measured over), and then every 30 seconds, it posts to `{control_url}/environment/usage` with the
same `environment` and `run` query parameters and bearer key as its other
environment requests:

```json
{"cpu_millicores": 1500, "cpu_capacity_millicores": 8000,
 "memory_bytes": 3221225472, "memory_capacity_bytes": 17179869184,
 "disk_used_bytes": 42949672960, "disk_capacity_bytes": 536870912000}
```

`cpu_millicores` is the whole machine's CPU in use, 1000 for one core busy,
averaged since the previous report (the first, since the host attached); `cpu_capacity_millicores` is the online cores times 1000. The memory
figures are `MemTotal` less `MemAvailable`, and `MemTotal`; the storage figures
are the used and total size of the filesystem of the folder `sven rc` serves
(`statvfs`). Only Linux reports (it reads `/proc/stat`, `/proc/meminfo` and
`statvfs`, all inside the kernel confinement below); other systems report
nothing. One request is in flight at a time. A server that answers 404 or 405
(one without the endpoint) ends the reporting for that run, noted once in the
log; any other failure is tried again at the next report, never sooner.
Reporting stops when the host stops, and never delays its other work.

A server may also read the folder `sven rc` serves, to show a person its files
and changes (`read_workspace`, answered by a `workspace_read` event with the
request's `request_id`; `x-sven-capabilities: workspace-read`). The `read` is
one of `{"kind":"list","path":"src"}` (`""` is the folder; directories first,
`.git` left out, at most 1000 entries), `{"kind":"file","path":"src/main.rs"}`
(at most 256 KiB; no `text` for a binary file) or `{"kind":"diff","base":"main"}`
(`git diff` of the working tree against `base`, `HEAD` when omitted, at most
512 KiB). Files git does not track yet are not in the diff; its `untracked`
lists them (not the ignored ones, at most 1000), and is left out when there
are none. Each answer says
`truncated` when it was cut. Paths are relative and `/`-separated; an absolute
path, a `..`, a symlink that leads out of the folder, any `.git` directory, or
anything that is not a regular file (a FIFO, a device) is answered
`{"kind":"refused","message":...}`, as is anything that cannot be read. The
repository is not trusted: the diff runs none of the filters, hooks, external
diff programs or attribute files it configures, so a diff may differ from the
one `git diff` prints in a terminal for files that a filter would rewrite.

A server may open an interactive terminal on the host, a shell in the folder
`sven rc` serves, to show a person in the browser. It is on unless you start
`sven rc --no-terminal` (a hosted host never offers it; `--terminal`, which
turned it on before 8.1.0, is still accepted), and a host that offers it says
`terminal` among its capabilities (`x-sven-capabilities`). **Anyone who can use
your sven account in the browser then gets a shell in that folder with your
rights**, held to the host's confinement like the agent's own commands; start
`sven rc --no-terminal` on a machine or folder you would not hand them. The shell is your account's login shell (the passwd entry's, else `/bin/sh`;
on Windows `%COMSPEC%` or `cmd.exe`) with `TERM=xterm-256color`. On Linux and
macOS it starts with a cleared environment (`TERM`, `PATH`, `LANG`, `HOME`,
`USER`, `LOGNAME`, `SHELL` only; your login profile restores the rest), so the
keys and tokens in the environment of `sven rc` do not reach it. On Windows
the environment is inherited. The server sends
`{"type":"terminal_open","terminal_id":"t1","cols":80,"rows":24}`,
`terminal_input` (`data` is base64 of the typed bytes, at most 64 KiB),
`terminal_resize` and `terminal_close`; the host answers with
`terminal_output` events (`seq` 1, 2, 3, ... without gaps, `data` base64 of at
most 16 KiB, output within 20 ms coalesced) and one `terminal_exited` per
terminal it was asked to open: `code` is the exit status or `null`, and
`reason` says why when the host refused or closed it itself (`terminals are off
on this host`, `too many terminals are open`, `closed after 30 minutes without
input`, `closed by the server`). At most 4 terminals are open at once, one with
no input for 30 minutes is closed, sizes are clamped to 1..=500, and every
shell is killed when the host stops. Input for an unknown terminal or that is
not valid base64 is ignored. If the server stops taking events, the host stops
reading the terminal rather than dropping its output.

A server may show a person the web server running on the host's machine (a dev
server such as `npm run dev` on port 5173) in a preview page, by relaying each
HTTP request of the browser to the host. This is on only with
`sven rc --preview` (a hosted host never offers it), and a host that offers it
says `preview` among its capabilities. **While the flag is on, anyone who can
use your sven account in the browser can make HTTP requests to any web server
on this machine's loopback (`127.0.0.1`), whatever folder the host serves.**
The server sends
`{"type":"proxy_http","request_id":"p1","port":5173,"method":"GET","path":"/assets/app.js?v=1","headers":[["accept","*/*"]],"body":"<base64>"}`
(`body` is optional) and the host answers with
`{"type":"http_response","request_id":"p1","status":200,"headers":[["content-type","text/html"]],"body":"<base64>","truncated":false}`
or, when it made no request or got no answer,
`{"type":"http_response","request_id":"p1","error":"nothing is listening on port 5173"}`
(other errors: `previews are off on this host`, `too many preview requests at
once`, `the server did not answer in 30 s`, `not a port`, `not a path`, `method
not allowed`, and the size errors below). The request goes only to
`http://127.0.0.1:<port><path>` (port 1-65535; `GET`, `HEAD`, `POST`, `PUT`,
`PATCH`, `DELETE` or `OPTIONS`; a path that starts with `/`, at most 8000
characters, without spaces or control characters), with `host` set to
`127.0.0.1:<port>`, `accept-encoding: identity`, and no hop-by-hop headers.
Redirects are returned as they are, not followed. At most 1 MiB of request body,
100 headers of at most 8 KiB each, 4 MiB of response body (a longer one is cut
and says `truncated`), 30 seconds for the whole exchange and 16 requests in
flight on one host. WebSockets are not relayed, so a dev server's hot reload does
not push changes: reload the page.

A message that starts with `/` is a slash command, run as the terminal runs
it: a custom command sends its instructions, and the mode and model ones
change the session; `/clear` starts the conversation over and `/compact`
summarises it to free context (the server receives `ContextCompacted` with
the `summary`, or a notice when there was nothing to compact or a turn was
running, and then the end of the answer). `/goal` sets and steers a standing
goal ([Goals](goals.md)): its turns are one answer, every change reaches the
server as `GoalUpdated`, and the goal is kept with the conversation. `sven rc` tells the server which commands it can run
(when it connects and when asked), so the server's interface can offer
them as you type.

Every message a session takes is one answer, ended once, by `TurnComplete`
or, when you stop it, `Aborted`. A server names the answer it shows for a
message (`answer_id` on `send_input`), and every event `sven rc` sends for
that answer carries the name back, so an answer you stopped never ends or
fills the next one, however late its last events arrive. A message sent
right after a stop waits until the stopped turn has ended (ten seconds at
most); one sent while an answer is still running is refused with a note,
since the session would not see it, unless the server sends it to steer
(`steer` on `send_input`). The running turn then takes it at its next safe
point (after the tool calls in flight, before the model's next step), ends
the answer it was writing there (`Steered`) and goes on as the steering
message's answer; one it did not take before it ended is answered next.
`sven rc` says it steers when it attaches (`x-sven-capabilities: steer`); a
server sends no steering message to a host that does not.

Every event of an answer also names its place in it: `part`, the reply it
belongs to (one per model request, from 0, ended by `ReplyFiled`), and, for
a text or reasoning delta, `offset`, the position of its first character in
that reply's text or reasoning, in Unicode scalar values. A client places
each word exactly, ignores a word it already has, and sees a gap when a word
arrives past the end of what it holds ([Interaction
model](../internals/interaction-model.md)). `sven rc` says so when it
attaches (`stream-identity`); `sven attach` and `--events` get the same
fields from a served run's socket.

A host that says `journal-versions` writes the journal entries that record
editing, rerun, retry and removal of messages (`version_started`,
`entries_withdrawn`: [the journal](../internals/journal.md)), and a server
appends them to its journal only when the host says so.

A host that says `journal-facts` keeps what a server adds to a person's
message (`by`, `files`, `mentions`) and takes the entries `approval_details`
and `conversation_moved` when the server appends them; a server sends them
to no other host ([ADR 0014](../adr/0014-journal-facts-of-a-server.md)).

A server may say which model the person prefers for reading scanned pages
(`ocr_model` on `send_input`). From that turn on, `document_convert` reads
with it whenever the call names no model, ahead of `ocr.model` in the
configuration; a message without the field leaves the choice as it was, and
a blank one clears it. Any file of the session can be shared with the person
as a download (`share_file`).

A server may also name the connected apps the person mentioned in a message
(`mentioned_connectors` on `send_input`: each one's `name`, `account` and
`tool_prefix`, the start of its tools' names as the server offers them, such
as `notes_main__`; one that does not end in `__` is not a whole account's
and is ignored). At that turn the tools of the `connectors` server that
start with a prefix are loaded into the session, once, as if the person had
loaded them, so the agent calls them without a `tools` search: after the ones
it loaded itself, 32 prefixes in a message at most. An app is loaded whole
while its definitions (name, description and parameter schema as sent) fit
96 KiB; an app beyond that is filled with the tools that best match the
person's message first, then by name, and the rest stay one `tools` search
away. The ones nobody named stay deferred, a later message that names none takes
nothing away, and a tool the server adds under the prefix afterwards is
loaded only when a message names the app again. For that
turn only, the message the model reads ends with a short note naming the apps
and, for each, the session's skills whose directory starts with its prefix,
best match for the person's message first (at most 8 apps and 3 skills each,
the rest counted, one plain bounded line apiece with the exact
`skill(action="load", name=…)` call, the service's words kept as data). The
note also says that a plain lookup needs no skill: the agent calls the app's
tools directly. The person's own text is not changed. An older host ignores the field.

A shell command the agent runs in the background (`shell` with `background`,
[Tools](../reference/tools.md#shell)) leaves the conversation free while it
runs; it ends with the session. While one runs the person can go on
writing: the agent hears them at its next step, and an agent waiting on the
command (`jobs` with `wait`) stops waiting at once, the command running on.
A conversation nobody has written to for a while is let go to free what it
holds, but never while one of its background commands runs, since that
would end the command unseen. When it ends, `sven rc` sends `job_ended`
(`session_id` and `text`, the notice the agent should read: which job, how it
ended, after how long, and its output buffer), so the server can start a turn
on it as it would for a `notify` it sent. A server that does not know the
event ignores it, and the agent can still ask with `jobs`.

A conversation can be shared with people who may also write into it. A
message one of them sent is answered on the owner's computer, so the server
marks it (`ask_every_tool` on `send_input`): its turn puts every tool call to
the server for approval, a file read or a sub-agent's call included, whatever
the tool's own policy, and only the owner approves it there. A request for
approval (`tool_needs_approval`) names the answer whose turn asks
(`answer_id`), so the server judges it by that turn and never by whichever it
is answering when the request arrives. Such a message never steers a turn of
the owner's, nor the owner's a turn of theirs: it waits and is answered as a
turn of its own. `sven rc` says it honours this when it attaches
(`x-sven-capabilities: ask-every-tool`); a server sends no such message to a
host that does not.

A server also tells a session things that are not the person speaking - a job
finished, a file arrived - with `notify` (`session_id`, `event: {"kind":
"job.finished", "text": "..."}`, and `start_turn`). `kind` is the server's own
word (1 to 64 characters of `a-z`, `0-9`, `.`, `_`, `-`) and `text` at most
16 KiB; sven gives no kind a meaning. The agent reads the notice as a message
whose first line says it was sent by the system running the session, not by
the person; it is never a system message, so the agent's instructions stay as
they were. Every client of the conversation gets it as a `notice` session
event (`{"Notice":{"kind":...,"text":...}}`), not as a message of the
person, and traces and transcripts keep it apart from what the person said.
No turn starts unless `start_turn` is true; then the session answers the
notice like a message, ending with `TurnComplete`. With it the server may name
the answer it began for that turn (`answer_id`, as on `send_input`): the
turn's events and tool approval requests carry it, so the server judges them
as that answer's, and a conversation set to approve its owner's tool runs
approves them. A notice that arrives
while a turn runs is held (up to 16) and told when it ends, and one for a
conversation not open yet is kept with it.

A server may also relay a message from another of your own sessions as a
notice with `origin: "peer"`. The agent reads it as a message whose first line
says another agent session of the same person sent it, that it is not you
speaking and that it grants nothing: the session's own approval rules decide
what it does, as for any turn. A turn such a message starts is not yours, so
the agent cannot change the session's goal in it. Headless output shows it as
`[sven:peer] <kind>: <text>`.

Files you attach to a message at the server (`attachments` on
`send_input`: each file's `uri`, `name`, `mimeType` and `size`) are fetched
from it with MCP's `files/authorizeDownload`, checked against their digest,
into `.sven/attachments/<file id>/` in the working directory, and the
message tells the agent where each one is. A file that cannot be fetched is
named in the message as such, so the agent can tell you. Every tool call and
file request a session makes to the server names its conversation in
`_meta["sven/session"]`, so the server hands out, and takes uploads for,
that conversation alone, and knows which conversation a call is made in.

Each session calls models through the server, with the token, so the
server's model list and its billing apply.

Each session's conversation, tool calls included, is kept after every
finished tool call and every finished answer in
`~/.local/share/sven/remote/sessions/` (mode 0600; the platform's data
directory elsewhere). After `sven rc` restarts, a session continues from
there rather than from the server's text-only copy.

A command from the server that this `sven` cannot read (for example one
from a newer server) is logged and skipped, and acknowledged so the server
does not resend it; the commands after it still arrive.

If `sven rc` stopped in the middle of an answer, the work it did is kept.
A tool call that was cut off is never run again on its own: the agent is
told it was interrupted and may or may not have taken effect. Retrying the
answer at the server continues it from where it stopped instead of starting
over.

### Moving a conversation

A server can move a conversation from one place to another (hosted, a computer
running `sven rc`, a cloud environment), at the person's word or after the
agent offered it. The new place's host is sent the conversation with
`new_session` and `replace_history`, and says `replace-history` among its
capabilities (`x-sven-capabilities`) when it replaces what it kept for the
session; a server moves a conversation only to a host that says so.

What comes along: the conversation's last turns as text (tool calls and
results, sub-agents and anything beyond the bounds the server sends are not
in it, only what the agent wrote about them), the model, and the
conversation's files, which the server attaches to the first turn. What stays
behind: anything only on the old place's disk, and the goal. The host drops
the goal it kept for the session when it replaces the history, so a
conversation that returns to a place it was once at does not bring back the
goal it left there. The new place reads the whole conversation again, so the
first answer there can take longer and cost more.

The host of a person's own computer also says `presence`: the full-screen UI
and the editors on that computer report the presence of the person at them
themselves ([Presence and telemetry](../reference/telemetry.md)).

### The language of the replies

A server that hands the host a conversation can state the language of its
replies: `new_session` carries `reply_language`, a BCP 47 tag such as `sv`. The
host then adds one fixed instruction in English to the system prompt of that
conversation: the person uses the product in that language, the replies are
written in it unless the person asks for another language in the conversation,
and code, commands, identifiers, quotations and existing files keep their own
language. The language name comes from a small table in sven (today `sv`,
Swedish); a tag that is not in it, is malformed or is English adds nothing, and
no text of the request reaches the prompt. It holds for hosted conversations
and for those on a person's computer, whose built-in prompt and project
context stay as they are.

The server sends the field with every `new_session` of the conversation and
never changes it; the host keeps the first it hears, so a restarted, resumed
or moved conversation keeps the same prompt. The host says `reply-language`
among its capabilities (`x-sven-capabilities`), and a server sends the field
only to a host that does; an older host ignores it and answers as before.
Turns a conversation's loop takes run in the conversation and follow it.
Sub-agents the agent starts do not get the instruction. Sessions started in a
terminal get none.

### From an editor

An editor runs the host itself with `sven rc --acp`: the same host, whose
standard input and output speak the Agent Client Protocol to the editor. The
editor lists the folder's conversations, starts new ones and writes to them,
and sees every turn, also those written in the server's interface; the
server's interface sees the editor's. On Linux and macOS closing the editor
does not stop the host: its conversations go on, and the next window joins
it; the editor's Stop command ends it. See
[ACP](../reference/acp.md#host-front-sven-rc---acp).

## What the server can reach

The server chooses the tool calls and relays the approvals, so an approval
the server answers is not a safeguard of this machine. These limits are
enforced here, by default, whatever the server approves:

- **Files.** The kernel holds the whole host, and everything it starts, to
  the working directory (see [the kernel confinement](#the-kernel-confinement)
  below). Each conversation keeps its temporary files in a scratch directory
  of its own, `<cache dir>/sven/scratch/<conversation>` (`~/.cache` on
  Linux), private to you, named in the agent's prompt and set as the shell's
  `TMPDIR`, rather than in the shared `/tmp`. It stays while the conversation
  does, across restarts, and is removed when the conversation is.
- **Web.** `web_fetch` reaches only the public internet, never this
  machine, your LAN or a cloud metadata service (`tools.web.public_only`).
- **GDB.** The `gdb` tool runs only commands that debug the target:
  breakpoints, stepping, `info`, `print`, `x`, `set var`, a bare `load` and
  `monitor` reset, run-control, register and memory commands. Everything
  else is refused, including commands that run a program (`shell`, `run`,
  `target remote | ...`) or name a file on this machine (`file`, `dump`,
  `set logging`), as are a debug server command or gdb path the model
  spells out (`tools.gdb.allow_host_commands: false`). A server it discovers
  and the configured `gdb_path` still work.
`sven rc --wide-access` lifts the web and GDB limits for a session you trust
the server with entirely.

### The kernel confinement

Before it starts any thread, `sven rc` confines its whole process with Linux
Landlock: the host, its file tools, and every process it starts (the shell's
commands, the server's terminals, MCP servers, gdb, sub-agents). It says so
when it starts (`Confined to <dir> ...`). What it may reach:

| Reach | What |
|-------|------|
| Read, write, create, run | The working directory, and each directory named with `--allow-path DIR` |
| Read and run | Each directory named with `--allow-read DIR`; `/usr`, `/bin`, `/sbin`, `/lib*`, `/etc`, `/opt`, `/nix`, `/snap`, `/proc`, `/sys`; sven's own program; the `skills` and `commands` folders of `~/.agents`, `~/.claude`, `~/.codex`, `~/.cursor` and `~/.sven` |
| Read and run, never write | Your toolchains: `~/.cargo/bin`, `~/.rustup`, `~/.local/bin`, `~/.local/lib`, `~/.nvm`, `~/.pyenv`, `~/.volta`, `~/go/bin`, `~/.gitconfig`, `~/.config/git` |
| Read and write | Your package caches: `~/.cargo/registry`, `~/.cargo/git`, `~/.npm`, `~/.cache/pip`, `~/.cache/uv`, `~/.cache/yarn`, `~/.cache/go-build`, `~/go/pkg/mod`, `~/.cache/ccache`; the terminal devices; what the host keeps: its kept sessions, `<cache dir>/sven` (scratch and its private temporary directory, which is its `TMPDIR`), the folder host's socket directory, and this project's audit log |

Everything else is refused, by the kernel: your home directory, `~/.ssh`,
sven's sign-in and stored keys, other projects, the shared `/tmp` and
`/dev/shm`. Signals to, and abstract unix sockets of, processes outside the
host are refused too. The directories you name are taken from the command
line only, never from a configuration file, which the sessions themselves
could write.

What it does not do: judge network connections (Landlock judges a port, not
an address; the limits above govern the network), hide the command lines of
your other processes (`/proc` is readable; their environment and memory are
not), or keep a command from a unix socket whose path it knows (an
`ssh-agent`). The package caches are shared with your other projects. The
sign-in is read before the confinement and kept in memory: a folder host
started before you signed in takes the sign-in its editor makes in memory,
without saving it, and does not notice a later `sven auth login` until it
starts again. Stored provider keys, MCP sign-ins and the cross-project memory
file are out of its reach; its sessions use the server's models. See
[ADR 0008](../adr/0008-confined-folder-host.md) for why.

The confinement needs Landlock ABI 6 (Linux 6.12 or newer) enforced in full.
On an older kernel, with Landlock disabled, or on macOS and Windows, `sven rc`
does not start and says why. There, or when the work needs more than the
table gives, run it in a container with only the project mounted and pass
`--unconfined`, or pass `--unconfined` knowingly: the server's sessions then
reach everything you can, and the host says so when it starts.

You decide which tools the server may use. The configuration `sven rc`
reads (`--config`, or the files described in the
[configuration reference](../reference/configuration.md)) takes
`tools.only`, an allow list of tool names (every other tool is removed), or
`tools.disabled`, a deny list. For a read-only machine:

```yaml
tools:
  only: [read_file, find_file, grep, web_search, web_fetch, skill]
```

## Signing in from a start credential

```bash
sven rc --login-file /run/sven/login.yaml
```

A host that nobody can sit down at, such as a container the server started
for you, cannot approve a device code. The server gives it a single-use start
credential instead, in a file:

```yaml
server: https://sven.example.com
start_credential: <opaque string>
```

The file is YAML with exactly these two fields (anything else is an error)
and at most 64 KiB. `sven rc` reads it once at startup and leaves it alone,
so it can sit on a read-only volume. `--login-file` cannot be combined with
`--hosted`; the host is an ordinary `sven rc` with the same tools and the
same limits as one signed in with `sven auth login`.

The exchange: sven fetches the server's discovery document and refuses to go
on unless its control and model URLs are on the server's own origin, as at
sign-in. It then sends the credential once, as a bearer token, to the
server's `/start` and receives this host's token, workspace and account. If
the server refuses the credential (invalid, already used or expired) `sven
rc` exits and says so; start the host again with a new credential. Network
errors and 5xx answers are retried with a growing pause for up to about two
minutes before it gives up.

Nothing is written to disk. The token lives in the process's memory only:
`sven rc --login-file` does not create or change the sign-in `sven auth
login` keeps, and the credential is never logged. The host stops cleanly on
Ctrl-C and, on Unix, on SIGTERM, the signal a container runtime sends first.

## Hosted

```bash
sven rc --hosted --sandbox /srv/hosted/<account>/<conversation>
```

A server that answers conversations nobody's machine runs starts `sven rc
--hosted` for them, one per conversation, each with a sandbox directory of
its own that it never shares. Two walls keep a hosted host to itself:

- **Its tools.** Its sessions have only tools that never run anything on
  the machine the host runs on: web search, web fetch, finding skills,
  running models at its server (`models`, `model_schema`, `run_model`),
  asking the person to connect an account (`connector_find`,
  `connector_auth`: the person decides on a page of the server, nothing
  runs here),
  sub-agents held to the same list, and reading documents
  (`document_locate`, `document_convert`). It is an allow list: any other
  tool, including one added to sven later, is never offered. MCP servers in
  its configuration are ignored: none is started or called. A document is
  parsed and rendered only in a worker process of its own (`ocr.isolate`,
  always on here): this binary again, with nothing it may write, no TCP at
  all, an empty environment and hard memory and CPU limits it sets on
  itself, every request under a deadline after which the worker is killed
  and replaced. Only page images, text and the outline come back; only the
  host talks to the OCR model.
- **Each conversation's files.** A host in a sandbox serves all of its
  person's conversations from one working directory, so each conversation
  works in a directory of its own below it (`work/.sven/conversations/<id>`;
  a container serves one conversation and is not split): its
  attachments are saved there, its tools' paths are held there, and it is
  removed when the conversation is archived or deleted. Another
  conversation's files are reached only by handle, which the server checks
  belong to the conversation asking.
- **The kernel.** Before it starts anything, the host confines itself with
  Linux Landlock to its sandbox: it can read, write and create only inside
  that directory, plus read what any program needs to run and reach the
  network (TLS roots, name resolution, time zones, system libraries), and
  so can every process it starts. Another account's sandbox, home
  directories and the rest of the machine are refused by the kernel. The
  host does not start unless the kernel enforces all of it, and on other
  systems a hosted host does not start at all. The same confinement
  refuses every TCP bind and every TCP connect except to the ports the
  host needs (the web's, name resolution's, its server's, and those of
  the file stores the server's transfers go to, `transfer_origins` in the
  sign-in), and refuses
  signals to, and abstract unix sockets of, processes outside the host.
  Landlock judges a connection by its port, not its address: keeping the
  machine's own and private addresses out is the next wall's work, and the
  server's own firewall around the host's network. That needs Landlock
  ABI 6 (Linux 6.12 or newer); an older kernel makes the host refuse to
  start.

- **The network.** `web_fetch` reaches only the public internet: never the
  server itself, its private networks or a cloud metadata service, checked
  on the addresses a name resolves to and on every redirect
  (`tools.web.public_only`, which any `sven` can set).
- **Its configuration.** A hosted host reads only the file `--config`
  names, never the system, user, workspace or project files it would
  otherwise find from its home and working directory, which are where a
  tenant's own files are.
- **The key.** The server writes the sign-in to the host's standard input,
  read before the confinement; it is never in a file.

Everything it keeps is in the sandbox: its kept sessions (`sessions/`) and
where its sessions work (`work/`, one directory per conversation).

Only one `sven rc` serves a directory (or a hosted account) at a time. A
second is refused while the first is connected. A host checks in every 15 s
(and at once when it takes a message); one silent for 45 s counts as gone,
its directory can be taken by the next `sven rc`, and if it comes back after
another took its place, the server refuses it and it stops.

Starting `sven rc` again in the same directory of the same machine
reconnects every conversation that ran there, even after `sven auth login`
signed the machine in again.

### In a sandbox container

```bash
sven rc --hosted --container --state /var/lib/sven --egress-socket /run/egress/egress.sock
```

A server that runs each conversation in a container of its own starts the
host there instead. The container is the boundary, so its sessions get a
shell and the file tools as well. They work in `/workspace` (the
conversation's own files) and can use `/artifacts` (the account's shared
files); the host keeps its sessions under `--state`. The sign-in is read from
standard input, as above. The container has no network: the host listens
on its loopback and passes every connection to `--egress-socket`, the
server's proxy, and points its own clients and every command it runs at
that listener (`HTTP_PROXY`/`HTTPS_PROXY`). The server decides what the
proxy reaches.
MCP servers in its configuration are ignored here too.

## Read a conversation

```sh
sven rc show 6f1c...e2            # the conversation as the server keeps it
sven rc show 6f1c...e2 --follow   # and what is added, from anywhere, until Ctrl-C
```

`sven rc show` prints each finished message of a conversation that runs on
this machine - written here, in a browser, or in another terminal - and a
note while the agent is answering. It keeps a replica of the conversation's
shared document and asks the server only for what the replica lacks, so
following a long conversation costs a few bytes a second. It only reads.

```sh
sven rc attach 6f1c...e2          # read it live and write to it
sven rc attach 6f1c...e2 --tui    # the same, in the full-screen UI
```

`sven rc attach` shows the conversation the same way and sends each line
you type as its next message, through the server, exactly as if it were
typed in the server's interface: it is stored there, answered on the
machine the conversation runs on, and appears in every attached terminal
and browser. A line typed while an answer is being written is refused with
a note; send it again when the answer is done. Ctrl-C or end of input
detaches; the conversation goes on.

With `--tui` the conversation opens in the full-screen UI as if it ran
here: the answer streams in with its tool calls, and a message sent from a
browser or another terminal appears as yours. Nothing runs on this machine
and nothing is saved to its session history; the model, tools and
permissions are the ones of the machine the conversation runs on, and the
status bar shows that model. A tool call waiting for permission is asked
about here as in a local session; answer it here or wherever else the
conversation is open, and the first answer counts (the other question is
withdrawn).

## Exporting your conversations

```bash
sven rc export                               # what there is to export
sven rc export --all --out ~/sven-export     # all of yours
sven rc export 6f1c...e2 --out ~/sven-export # one
```

`sven rc export` saves your own conversations in the account you signed in to,
whichever computer or hosted place they ran on, as execution directories:

| File | What it holds |
|---|---|
| `<id>/threads/<thread>/trajectory.json` | the conversation as an ATIF trajectory: what the model saw and did, with its system prompt and tools; a branch, a delegated agent (`agent-<handle>`) and a step of a loop that takes its turns in a context of its own (`step-<run>-<step>[-<item>]`) each have their own directory, and images lie beside it |
| `<id>/runs/<run>/trajectory.json` | the record a loop run's host kept, whole. A run whose steps took their turns on nested threads has none: those turns are in the threads' directories, and the run's directory holds only what is not a turn |
| `<id>/runs/<run>/summary.json`, `feedback.json`, `audit.jsonl` | how its gates ended, what a person decided about it, its audit log |
| `export.json` | what was exported, and every gap |

Exporting your work allows training **your own** models on it: each trajectory
carries that permission (`extra.sven.usage_record`, scope `tenant_only`, terms
`self-export-1/<id>`) and where it is from (`extra.sven.origin`). The model was
reached through the server, so there are no sampled token ids or
log-probabilities. What the record lacks is under `extra.sven.origin.gaps`, each
with its `kind`, the `step` it is of and, for a missing content, its `part`: a
missing `output` is the whole text of a tool result of which the model saw what
the step shows, and every other part is something the model saw. The whole
output of a long command is in the document (`raw_output`); `tool_output_cut`
says that part of one is not, because the disk of the computer it ran on was
low. An export copies long outputs from file to file, so its memory does not
grow with them.

Run the command again to go on after an interruption or to take in what is
new: a conversation is replaced as a whole, and the same conversation gives the
same bytes. The files are readable by you only, and can hold secrets a tool
printed; deleting a conversation on the server does not delete its export. One
directory holds one person's export.

The server answers with `GET <control>/export/conversations` and, below it,
`/<id>/journal`, `/<id>/runs` and `/<id>/payloads/<sha256>`, to the key of a
person's own client only (`sven_control::export`).

## The conversation's journal

Each conversation's journal (`docs/internals/journal.md`) is numbered on the
machine it runs on and kept with the server (capability `journal`), so the
server holds the same one record:

- **Before it numbers a conversation** in a run, the host reads the entries
  the server holds after the last one both share
  (`GET <control>/journal?conversation=<id>&after=<n>`, at most 10 s) and
  goes on from them. A server it cannot reach does not hold the session up:
  it numbers on and catches up later.
- **The server's facts** (a person's message, an approval decided in the
  browser) arrive as `journal_append` and are appended as the server wrote
  them, once each, in the order received. A person's message the server
  relayed this way is not recorded a second time when the session takes
  it, nor the session's own note of an approval the server decided.
- **Uploads** (`POST <control>/journal`) carry what the server lacks, read
  from the journal file itself: nothing is dropped while the server is
  away, and what was not confirmed is sent again, after a restart too. A
  turn's entries go before the event that ends the turn; a journal the
  server does not take within 15 s waits, and the events go on.
- **Each entry names its answer** (`answer_id`), the one the server opened
  for the input whose turn wrote it.
- **When the two differ** (the server answers `conflict`, or numbered the
  conversation while the host could not reach it), the host rebases onto
  the server's entries: theirs keep their numbers, its own follow after
  them, and the journal as it was is kept beside it. A fact the server will
  never take (`not_decided`) is left out; both are flagged in the journal.
  `gap` sends again from the server's head. A refusal this release does not
  know, or a conversation that now runs elsewhere, ends that conversation's
  upload for the run; a server without journals ends it for every
  conversation. The journal always stays on the machine.
- **What an entry names by digest** (a text over 16 KiB, an image, a run's
  record) follows its entry, whole whatever its size and without holding a
  turn's end up: `PUT <control>/journal/payloads/<sha256>`, or for more than
  16 MiB parts of at most that (`.../parts/<offset>?total=<bytes>`), each
  answered with how much the server holds (`{"received": <bytes>}`), which is
  where the next part starts. What the server cannot take now is sent later,
  after a restart too, and so is what an earlier release of the host never
  sent; what it refuses, or a server too old for parts, leaves it whole on the
  machine until the host's next run.

Losing the server never stops a turn or a run.

## Diagnostic reports

A host started with `diagnostics.mode: automatic` says `diagnostics` among its
capabilities and sends each conversation's bug report to the server
(`GET`/`PUT <control>/conversations/<id>/diagnostic-report`). It reads the
server's setting first and analyses nothing while it is `off` or the server
answers `404 feature_off`. The request, its retry and refusal rules are in
[diagnostic reports](diagnostics.md).

## Loops

A host that says `loops` runs a conversation's loop (a harness document,
`docs/reference/harnesses.md`) on the server's `loop_command`s:

| Action | Does | Names in `against` |
|---|---|---|
| `start` | compiles `revision` (a document, or a package with `document` and `imports`) and starts a run of it on `inputs`, journaled on `thread` (`main` unless named); refused unless it compiles and, when `digest` is sent, its revision digest is `digest` (a sender that cannot compute it leaves it out and reads the one the host computed in the outcome's `state.revision_digest`), or while a run has not ended | nothing it must |
| `pause` | suspends the run where it next rests, keeping its checkpoint (recorded as `run_ended` `stopped`, reason `paused`); the step it interrupted runs again from its start on resume | `run` |
| `resume` | continues a paused run from its checkpoint, under the same run id | `run` |
| `cancel` | ends the run as cancelled | `run` |
| `edit` | applies the edit operations of `harness_edit` (`ops`) to the revision the host holds. An edit that changes or removes a task the run has started (running or completed) is refused, with the path of each (`tasks.<name>: ...`); a task runs, and is refused as running, until the run went past it, its checks included. Any other edit supersedes a run that has not ended: it stops at its next safe boundary (the task in flight finishes) and ends `superseded`, and a run of the new revision continues it ([Supersede and continuation](../reference/harnesses.md#checkpoints-recordings-and-replay)) | `revision_digest` |
| `steer` | hands `text` to the step execution's next model turn | `run`, `step`, `attempt` |
| `answer_gate` | a person's verdict at the person gate `gate` the run waits at: `verdict` `accept`, `reject` (with `findings`) or `block`, `by` who answered, `comments` on the gate's subject (each `text`, optional `path` and `lines`) and `subject`, the version judged; refused for a gate the run does not wait at, and for a `subject` other than the one the gate now reviews | `run` |
| `goal` | a person's control of the running step's goal: `control` `change` (with `objective`), `clear` or `met` (the step completes and the loop goes on), recorded as the decision of `by`; the goal is that of the task the running step execution (`step` as `step_started` names it) belongs to | `run`, `step`, `attempt` |
| `resolve` | a person's decision (`decision`: `done`, `redo` or `skip`; `by` optional) on the task `task`, which the run waits at because it declares `effect: external` and was interrupted, so whether its effect happened is not known, or because a step of a conversation loop rests Blocked; the task is never run again until this arrives; `step` is the step the run waits at (the `uncertain` and `blocked` events name it), so a decision never lands on another task of the same name | `run`, `step` |

A host that also says `conversation-loops` holds a loop in the conversation and takes these:

| Action | Does | Names in `against` |
|---|---|---|
| `open` | holds `revision` (its text; `digest` as for `start`) as the conversation's loop, Ready, and files it as an accepted revision with who made it; `source` names the saved loop or template it came from, whose steps are then protected; refused while a run has not ended | nothing |
| `start` with no `revision` | starts the plan that is held, on the values given to its inputs before the start | `revision_digest` |
| `fill` | a person gives the input `field` the `value` before the start (`source` is `person` unless named); checked against the field's declaration | `revision_digest` |
| `rerun` | runs the step `step` again as a new attempt; the earlier attempts stay in the record. The run that rests (Blocked, paused or ended) is continued by a run that carries every step it completed except this one; with `with_stale` the steps that read its results run again too, without it they are carried and the pane marks them stale. A step with `effect: external` runs again only with `confirm`; refused while a goal is active, for a step that does not exist and for one item of a for-each | `run` (the last one when it ended) |
| `keep_stale` | leaves the stale step `step` as it is ("Leave it"): its stale mark goes and comes back only when a step it reads runs again. Recorded as the accepted command's `result` (`{"kept_stale": step}`), which the pane reads from the journal; refused for a step the plan does not have | `revision_digest` |
| `stop_step` | a person's "Stop here" (UNB-3): ends the turn in flight of the running step `step` (the task's name), which then rests Blocked with the reason "stopped by you"; the loop does not pause and waits for `resolve` (Try again, Mark done, Skip). One effect for a request id. Refused when no run is running, when the loop rests Blocked already, when `step` is not the one taking a turn of the conversation (a step that runs a command has none) and when `against.run` is not the current run | `run` |
| `retry` | a new attempt of the step execution and attempt `against` names, with the history kept: it runs as `rerun` does (the steps that read its results are carried and marked stale). Taken only when that attempt is the step's latest and has ended (done, failed, skipped) or rests Blocked, and the run has not ended; refused, with the reason, for an attempt that is not the latest, a step that is still running or has no attempt, a run that has ended, a step with `effect: external` (only `rerun` with `confirm` runs it) and one item of a for-each. A host says `loop-retry` among its capabilities when it takes it; a client offers the action only then | `run`, `step`, `attempt` (`item` of a repeated step) |
| `close` | removes the loop from the conversation; refused while a run has not ended | `revision_digest` |
| `save` | a person keeps the held plan in the host's library with the checks of the `loop` tool's `save`: `name` (the plan's source, or its own name with `as_new`), `template` (no filled value is kept, and a step that still holds one as a literal refuses the save and names it, unless `keep_literals`); a new revision of an existing name, earlier ones stay. The accepted entry's `result` is `{"saved": "<where>"}` | `revision_digest` |
| `library` | lists the saved loops and templates the conversation may read, for `query` (name or description; all when absent). The accepted entry's `result` is `{"loops": [{name, description, origin, inputs: [{name, description, type}]}]}`, at most 200: never conversation data | nothing |

A host without the capability refuses these as unknown actions and records the refusal; a client then shows the plan read-only ("Update sven on this computer to run loops here."). The same actions go over ACP in `sven/loop/command`.

Every command carries a `request_id`: one the conversation's journal holds
an outcome for has no second effect, after a restart too. A command whose
`against` names a run, revision, step execution, attempt or item (of a
repeated step) that is not the current one is refused. Each outcome is a journal entry, `command_accepted`
(with a `result` for `save` and `library`)
or `command_refused` (with its reason), and both carry `state`: the run, the
revision digest, the step execution, attempt and item as the command left them,
so a refused sender knows what to make its command against. An action this
release does not know is refused the same way. The run's entries go to the
conversation's journal and its harness events to the event stream. A
session whose run has not ended (running or paused) is not released while
idle, and closing the conversation cancels the run. The run's tools are the
host's coding tools in the conversation's directory, with the host's
configuration and the session's model through the server.

A conversation needs no model for a loop whose plan takes no model turn
(`HarnessPlan::takes_model_turns`: command tasks, gates and `publish:` only):
the run completes with no model chosen and sends the model endpoint no
request. A message, or a loop step that asks a model, is refused while none
is chosen, with the reason ("no model is chosen for this conversation yet;
choose one to continue"); the conversation stays usable, and a model chosen
later is the one it continues with.

A revision that is a package (`resources`: any files of the package, such as
`skills/`, `bin/`, gates, libraries, profiles and an `mcp.yaml`) runs with
them: before each run the host writes them, read-only, to `.sven/package` in
the conversation's directory (replacing the previous package), copies the
skills to `.agents/skills`, puts `bin` first on the `PATH` of the commands the
run's tools and gates start, gives a loop that declares the input
`package_dir` the package's directory (replacing any value sent), and replaces
an input value that is exactly `{"package": "<path>"}` by the absolute path of
that entry of the package (the run does not start when the path leaves the
package or names nothing). The servers its `mcp.yaml` declares
([Harnesses](../reference/harnesses.md#toolkits-as-mcp-servers)) run beside the
host's own, each under its own Landlock domain (the workspace and a private tmp
for writing, its `read_only` directories, the package's `bin`, the `PATH` and
the system set for reading, no network, a clean environment); the run is
refused when the kernel cannot confine them, and fails before its first step
when one does not start and offer a tool within its `timeout_secs`. Package
files are read-only, not out of an agent's reach: the commands run as the
host's user inside the conversation's directory. A call whose provider reports
no cost counts against a loop's `execution.limits.cost_usd` at the host's
`cost.prices` entry for the conversation's model (`openai/<model>`); with none
declared such a call stops a run that has a cost ceiling.

At a run's end and at a pause the host keeps the run's records with the
server: its ATIF trajectory and the audit log of its episode, each kept whole
beside the conversation's journal and sent as every content an entry names
([above](#the-conversations-journal)) before the `run_ended` entry that names
it by digest (`trajectory`, `audit`). One the server cannot take then is sent
later. A record that could not be written on the machine is not named; an
`error` flag after the end says why. (An entry with `cut` is from a release
that kept the first 16 MiB only.)

A host keeps each loop's revision and, while a run has not ended, the run's
latest checkpoint (`<session id>.loop.json` beside the kept conversation,
written at every step boundary the run reaches). A host that restarts
resumes those runs on its own, under the same run ids, from the last
checkpoint and the journal: a step that was running starts again from its
start, a finished task is not run again, a paused run stays paused, a run
that waited for a person or for a decision on an uncertain task waits again,
and a run that was superseded gets its continuation. A task with an outside
effect that the restart interrupted becomes uncertain (it waits for
`resolve`). A run that was killed before its first step starts again on its
inputs. Losing the host's disk loses these runs; the journal keeps what they
did.

An editor attached to the host with `sven rc --acp` sends the same commands
and reads the same journal (`sven/loop/command`, `sven/journal/read`,
[ACP](../reference/acp.md#loops-and-the-journal)); the host carries them out
with the same code and records their outcomes in the same journal.

### Artifact versions

A host says `artifact-versions` (`x-sven-capabilities`) when its loop runs keep
their files as versions on the server. The files of a `publish` step are
declared under the conversation's files (`POST files?origin=shared`) with
`path` (the workspace-relative path, the key of the file's versions) and
`producer` (`run`, `step`, `attempt`: how often the run started that step),
uploaded, and completed (`POST files/{file}/complete`). The step goes on only
once the server answers the `version` after it verified the bytes, and the
host refuses an answer whose digest is not the file's. A refusal, or bytes the
store did not take, ends the run as `publish_failed` (the journal flags it)
and records no file. The server records the `artifact_published` entry
itself; it reaches the host through the journal path, and the host writes none
of its own for that file. Publishing the same bytes at the same path again
answers the existing version.

A run's `artifact` input `{id, digest}` is resolved with `GET
artifacts/{version}`: the host downloads the answer's `download` into the
conversation's `.artifacts/<version>/` and refuses bytes that do not hash to
the digest the server named, and a version whose digest is not the input's.
Each step's `step_started` and `attempt_ended` entries name the versions it
read (`artifacts_used`).

A server without versions (a `404` with no `code` for the version, or a
completion that names no version) is not asked again in the run: the host then
publishes nothing as a version, writes its own `artifact_published` (with no
`version`), and refuses an `artifact` input that needs the server.

## Tool approvals

A tool whose policy is to ask before it runs asks the person at the server:
the call waits until it is approved or denied there, and a call nobody
answers within ten minutes is denied. The terminal prints which tool is
waiting.

A loop step's agent asks the same way: its `tool_needs_approval` names the
loop's `run` (and no `answer_id`, since a run is in no answer), the server
answers it with `approve_tool` or `deny_tool` as it answers a turn's, and the
question and its answer are `approval_asked` and `approval_answered` entries
on the run's thread. A denied call does not run and the step goes on with the
denial. The gates and commands the loop's revision declares were accepted
with it and ask nobody. Every call of a run stays within its capability
ceiling, whatever the server answers.

The server alone answers: `sven rc` takes no input, so there is no local
approval step, and a server that approves every request (as the hosted
service's default does) approves everything the tool list allows. Treat the
approval as a convenience and rely on the limits in
[What the server can reach](#what-the-server-can-reach): the confined
defaults and your `tools.only` / `tools.disabled` allow list, which the
server cannot change.
