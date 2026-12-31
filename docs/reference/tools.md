<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# Tools and approvals

Tools are what an agent calls to act: read and change files, run commands, search,
delegate, ask you a question. This page lists every tool sven can offer, what
each one needs, and exactly when a call runs without asking you. Agent modes
and approval are explained in [Agents and modes](../concepts/agents.md); the
configuration keys are in [Configuration](configuration.md).

## Which tools a session has

A session gets one of four built-in tool sets, chosen when it starts and fixed
for its lifetime:

| Tool set | When | Contents |
|----------|------|----------|
| coding | the default (every mode except `research`, when the project has no GDB configuration) | the file, search, shell, web, memory, skill, system, todo, `task` and `ask_question` tools |
| full | the project root holds GDB configuration (see [Debugging](../guides/debugging.md#when-the-gdb-tool-is-offered)) | coding, plus `context` and `gdb` |
| research | `--mode research` | read-only subset: no `write_file`, `edit_file`, `shell` or `attach_file`; `system` cannot manage MCP servers; `task` delegates only to read-only children |
| sub-agent | a `task` child process | coding without `task` and `ask_question`; no `context` or `gdb`; `system` cannot manage MCP servers |

Tools are added to or removed from the set by:

- **MCP servers** (`mcp_servers` in the configuration): each server's tools are
  added as `<server>-<tool>`. They are gated under network access, are never
  core tools, and can be hot-swapped while the session runs.
- **`tools.disabled`**: names listed there are removed last, so a disabled tool
  is neither offered nor run, whoever registered it.
- **`--no-tools`**: sends no tool definitions and refuses any call.
- **Cargo features** at build time: `media` (`attach_file`, images in
  `read_file`), `asr` (audio transcription), `gdb` (Unix only), `memory`
  (`semantic_memory`), `android` (the `android` tool and the `ui-test` mode).
  The default build has all of them.

## Tool reference

"Mode" is the `Tool::modes` list: the agent modes whose tool listing contains
the tool. The reactive machines behind `agent`, `plan`, `research` and `chat`
all request the `agent` listing; plan and research are kept read-only by the
kernel permission policy (and, for research, by the smaller tool set), not by
hiding definitions. A harness agent step names its tools explicitly. "Disclosure" is `core`
for the tools always sent in full under deferred disclosure and `deferred` for
the rest ([Core and deferred disclosure](#core-and-deferred-disclosure)).

| Tool | Gated as | Mode | Disclosure |
|------|----------|------|------------|
| [`read_file`](#read_file) | read | all | core |
| [`find_file`](#find_file) | read | all | deferred |
| [`grep`](#grep) | read | all | core |
| [`write_file`](#write_file) | write | `agent` | core |
| [`edit_file`](#edit_file) | write | `agent` | core |
| [`harness_read`](#harness_read) | read | all | deferred |
| [`harness_edit`](#harness_edit) | write | `agent` | deferred |
| [`shell`](#shell) | shell | all | core |
| [`jobs`](#jobs) | shell | all | deferred |
| [`todo`](#todo) | read | all | core |
| [`loop`](#loop) | per action | all | deferred |
| [`tools`](#tools) | read | all | core |
| [`attach_file`](#attach_file) | read | all | deferred |
| [`document_convert`](#document_convert) | write | `agent` | deferred |
| [`web_fetch`](#web_fetch) | network | all | deferred |
| [`web_search`](#web_search) | network | all | deferred |
| [`http_request`](#http_request) | network | `agent` | deferred |
| [`models`](#models) | network | all | deferred |
| [`model_schema`](#model_schema) | network | all | deferred |
| [`run_model`](#run_model) | write | `agent` | deferred |
| [`join_videos`](#join_videos) | write | `agent` | deferred |
| [`task`](#task) | read | `agent` | deferred |
| [`memory`](#memory) | read or write, per action | all | deferred |
| [`semantic_memory`](#semantic_memory) | read or write, per action | all | deferred |
| [`skill`](#skill) | read | all | deferred |
| [`system`](#system) | per action | all | deferred |
| [`ask_question`](#ask_question) | read | all | deferred |
| [`connector_find`](#connector_find) | network | `agent`, `plan` | deferred |
| [`connector_auth`](#connector_auth) | network | `agent` | deferred |
| [`context`](#context) | read or network, per action | `agent`; all three with expansion or recall | deferred |
| [`gdb`](#gdb) | shell | `agent` | deferred |
| [`android`](#android) | device | all | deferred |

"Gated as" is the kernel capability a call is checked under (see
[Approval](#approval)); "per action" means the `action` argument decides it, and
an unknown or missing action is held to the tool's widest capability. Every
`path` argument of the file tools resolves through the session's path scope: a
confined embedding refuses anything outside its root.

### `read_file`

Read a file or a line range of it. Images (png, jpg, gif, webp, bmp, tiff) come
back as an image in builds with the `media` feature.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | File path |
| `offset` | First line, 1-indexed (default 1) |
| `limit` | Maximum lines (default 200) |

A page ends at 64 KB or at `limit` lines, whichever comes first, at a line
boundary (a line longer than a page is a page of its own, never cut). A page
that is part of the file says which lines it shows, of how many, and
`use offset=N to continue`.

### `find_file`

Find files by name glob under a directory, recursively; names only. A pattern
containing `/` matches the path relative to `root`; one without it matches the
file name anywhere below. Skips `.git`, `target`, `node_modules` and `.cargo`.

| Parameter | Description |
|-----------|-------------|
| `pattern` | Glob such as `*.rs`; omit to list everything |
| `root` | Directory to search (default: working directory) |
| `case_insensitive` | Default `false` |
| `max_results` | Default 100; a reply of up to 64 KB is given whole. When more matched, the reply says how many are shown and gives the call that shows more (`max_results=N`) |
| `timeout_secs` | Seconds before the search stops (default 10) |

When nothing matches, the reply is `(no matches)` followed by two bracketed
lines: the searched directory's top-level entries (directories end in `/`) and
the files within three levels of it, nearest first, at most 40 names each with
a count of the rest. Hidden entries, `.git`, `target`, `node_modules`, `.cargo`,
`__pycache__` and `.venv` are not listed. A search of a single file adds
nothing.

### `grep`

Search file contents by regular expression (Rust `regex` syntax, as ripgrep).
The search runs inside sven on ripgrep's own libraries, so it needs no program
installed and behaves the same on every host: it skips what `.gitignore` and
`.ignore` files exclude (in a git checkout or not) and hidden paths, and stops
reading a file at its first NUL byte (a binary file is skipped, not scanned).
A path named explicitly is searched even when ignored or hidden. Files are
reported in name order, paths as the agent names them.

| Parameter | Description |
|-----------|-------------|
| `pattern` (required) | Regular expression |
| `path` | File or directory (default: working directory) |
| `include` | File-name glob filter |
| `whole_project` | Skip `.git`, `target`, `node_modules`, `dist`, `__pycache__` and `*.lock` (default `false`) |
| `case_sensitive` | Default `true` |
| `limit` | Maximum matches (default 100); the rest are counted, and the reply gives the call (`limit=N`) that shows them all |
| `output_mode` | `content` (default, `file:line:col:text` per match, `file-line-text` per context line), `files_with_matches` or `count` |
| `context_lines` | Lines around each match in `content` mode (default 0) |

An empty result says what was searched (`(no matches) [12 files searched, 1
binary file skipped; ignored and hidden paths are not searched]`) and carries
the same directory hint as `find_file`. A call the watchdog or a cancelled turn
ends stops its search within one read.

### `write_file`

Write a whole file, creating missing parent directories. Overwrites unless
`append` is true.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | File path |
| `text` (required) | Content to write |
| `append` | Append instead of overwriting (default `false`) |

### `edit_file`

Edit an existing file by applying unified diff hunks. An `@@` line starts each
hunk; a diff with no `@@` line is one hunk. A body line with none of the ` `,
`-`, `+` prefixes is read as context, verbatim. Context lines must match the
file. A hunk is located by an exact
match, then by a match that differs only in one common indentation offset, then
by a fuzzy match in which every line must resemble the file line it lands on
(a typo passes; a missing context line does not, because the hunk would line up
a line late). The offset found is applied to the added lines; an offset of one
column is taken for context lines that lack their leading space and is not
applied, and a hunk whose lines disagree on the offset is refused. A hunk that
matches several places is applied at the one nearest the `@@` line number, and
refused when the `@@` line has none. An edit
that leaves the file unchanged is an error, not a success.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | File path |
| `diff` (required) | Unified diff |

### `harness_read`

Read a harness workflow document, whole or the part at a key path (the paths
`harness_edit` takes). The answer is `revision_digest: <digest>`, then the
part as YAML. The digest is the revision's bundle digest when it compiles,
else a digest of the document's text. Given a journal, a third YAML document
follows: the run's id, how it ended (`ended`, once it has) and `tasks`, each
task's state (`running`, `waiting_for_person`, `completed`, `failed`) from the journal alone; steps
of the workflow's own success checks are under `$success`.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | The harness document file (its directory is the package its imports are read from) |
| `key` | A key path such as `tasks.implement.verify`; omit for the whole document |
| `journal` | A conversation's journal directory (`<journal root>/<conversation>`), to show where a run stands |
| `run` | With `journal`: the run's id; omit for the run started last |

### `harness_edit`

Change a harness workflow document by an ordered list of operations in one
call, validated by the compiler as a whole ([Editing a
workflow](harnesses.md#editing-a-workflow)). The file is written only when the
result compiles; the answer is JSON with `written: true`, the tasks `added`,
`removed`, `changed` (definition digest) and `renamed`, the top-level keys
changed, and the new `revision_digest` and `plan_digest`. A refusal is
`{"refused": "invalid", "errors": [{op, path, message}...]}` naming every
operation that could not apply (or the compiler's error with the task or gate
it names), or `{"refused": "stale", "current": <digest>}` when `base_digest`
is not the file's revision; nothing is written either way.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | The harness document file |
| `ops` (required) | `{op: set, path, value}`, `{op: remove, path}`, `{op: insert, task, before\|after\|into}`, `{op: move, task, before\|after\|into}`, `{op: rename, task, to}` |
| `base_digest` | Refuse unless the file is still this revision |

### `shell`

Run a shell command and return stdout and stderr, interleaved in arrival order:
`bash -c` on Unix, `cmd /C` on Windows. Commands are non-interactive: stdin is
`/dev/null` (a read gets end of file at once) and `CI=1`,
`GIT_TERMINAL_PROMPT=0`, `PAGER=cat`, `GIT_PAGER=cat`, `GIT_EDITOR=true` and
`NO_COLOR=1` are set. A command runs in its own session, so a timeout, or the
turn being cancelled, kills and reaps the whole process group. This is also how
files are deleted and directories listed.

Output is read as it arrives and its whole text is kept in a per-session output
buffer (at most 16 MiB per command; later bytes are drained and counted, not
kept). The result is bounded: 80 lines by default (the first 20 and the last 60),
at most 1,000; 8 KiB by default (64 KiB when `max_lines` asks for more than the
default); a line over 2 KiB is cut. It always ends with a footer:

```
[output truncated]
Lines: 8,420 total, 80 shown, 8,340 omitted | Bytes: 384,220 captured
Exit: 0 | Duration: 18.4s | Buffer: buf_0042
The whole output is kept under buf_0042: read or search it with task(action="grep", handle="buf_0042", pattern="error|FAILED") or task(action="read", handle="buf_0042", start_line=21, end_line=220). To get only what you need, the command can be piped through grep, head or tail, or redirected to a file and searched there.
```

When nothing was cut the result is the output and one `Exit: N | Duration: Ts`
line. The conversation's journal keeps the whole output of a command that wrote
more than is shown, whatever its length, while the disk has room
([`journal`](configuration.md#journal)); it is in the record and its export, not
in the result. Past the buffer's quota the footer reports bytes observed against
retained, and the end of the output is still shown. Sub-agents have no `task`
tool, so their results carry no buffer advice. Exit 1 with no output at all
("no match", "false") is not an error; any other non-zero code, and exit 1 with
output, is.

| Parameter | Description |
|-----------|-------------|
| `shell_command` (required) | The command line |
| `workdir` | Working directory; must stay inside the path scope (default: the scope root or the working directory) |
| `timeout_secs` | Seconds before the command is killed; `0` is no limit. Default `tools.timeout_secs`, which is no limit unless configured: a command runs until it ends or the person stops it. A configured `tools.max_timeout_secs` caps it (none by default). A command that runs out of time is killed, the output it wrote before is kept, and the result names the limit |
| `max_lines` | Lines to show (default 80, at most 1000) |
| `output_mode` | `auto` (default: first 25%, last 75%), `head`, `tail` or `head_tail` (half each) |
| `background` | Run it as a background job of the session and return at once with the job's number and its output buffer. Offered where the session keeps a job table (every full session) |

The path scope sets where a command starts, not what it may touch. A command
matching `tools.deny_patterns` is refused and never runs.

A background command runs until it ends, it is stopped with `jobs`, or the
session ends; its output goes to its buffer as it arrives, so `task` reads it
while it runs. At most 8 run at once; the 32 most recent ended jobs are kept.
When one ends, a session driven by `sven rc` tells the server (the
`job_ended` event, [Remote control](../guides/remote-control.md)), which starts
a turn on it, so the agent hears of it without waiting.

### `jobs`

The session's background commands (`shell` with `background`).

| `action` | Does |
|----------|------|
| `list` | Every job: its number, whether it runs or how it ended, its buffer and command |
| `status` | One job (`id`) with the last 40 lines of its output |
| `wait` | Waits for job `id` to end, for `timeout_secs` at most (default: until it ends), then shows it as `status` does. It returns at once when the person writes to the session, saying so; the job runs on |
| `stop` | Kills job `id` and every process it started |

### `todo`

The session's task list; it lives in the session only.

| Parameter | Description |
|-----------|-------------|
| `action` | `read` (default), `add`, `update` or `set` (replaces the whole list; an empty list clears it) |
| `todos` | Items for `add`, `update` and `set`: `{id, content, status}`, status one of `pending`, `in_progress`, `completed`, `cancelled` |

### `loop`

The conversation's loop: a plan of steps with checks that runs in this
conversation ([Loops in a conversation](../guides/loops-in-a-conversation.md)).
The tool is in every session, except where `tools.only` leaves it out, `tools.disabled`
names it, or the compact profile keeps a fixed tool set. A session that has no loop
host of its own (a terminal or an SDK session without one) answers `find`, `read` of
a saved loop and `report` and `fill` at the run's desk, and says why for the rest. The
schema is in the strict subset: every property is required and can be `null`, so a
model served with strict tool schemas cannot send a call that does not fit. Give the
arguments an action does not use as `null`. A refusal names the argument and what to
write instead.

| `action` | Arguments | Does |
|----------|-----------|------|
| `find` | `query` | Saved loops and templates that match, from the project's `.agents/loops/` (when the project has an `.agents` directory) and the person's `.sven/loops/`, and the built-in templates `each-item` and `plan-build-check` |
| `read` | `name`, `step`, `as_yaml` | The conversation's plan, a saved loop by `name`, one `step`, or with `as_yaml` the one harness document that `sven harness compile` accepts, with every filled value written as the default of its input |
| `write` | `from` or `document`, `fields`, `replace` | Makes the plan from a saved loop or template (`from`) or from a compact YAML or JSON `document`. The tool adds `api_version`, `agent.context: conversation` and a bound on model turns; every field needs a `type` and a `description`; at most 200 steps. `fields` fills inputs at once. A plan that does not compile is refused and nothing changes. `replace` is needed to write over a plan that exists |
| `edit` | `ops` | Operations that name steps: `add` (with `after`, `before` or `into`), `change`, `move`, `remove`; `with` is the YAML of the step, or of the keys to set. An edit that does not compile changes nothing. A step that started cannot change; add one after it |
| `fill` | `name`, `value`, `source`, `where` | Gives a field of the plan its value, with where it was found. `source` is `model` or `command`. A list a for-each has begun on cannot be filled |
| `report` | `status`, `evidence`, `obstacle`, `needs` | The verdict on the step a loop prompt asked for: `done` with the `evidence`, or `blocked` with the `obstacle` (and what it `needs`). Valid only in the turn of a loop prompt |
| `control` | `do`, `step`, `item` | `start` (the held plan), `pause`, `resume` or `rerun` of `step`. A turn that a loop prompt started can only `pause`; the other actions are for a turn the person started, and `rerun` there is held for their approval |
| `save` | `name`, `as_new`, `template`, `keep_literals` | Saves the plan as a new revision of a loop, or as a new loop with `as_new`. With `template` every filled value is dropped, and the save is refused, naming the literal and its step, while a step still holds one (`keep_literals` keeps them). A template never takes the name of the loop it came from |

A step the person wrote, a step that was in the saved loop or template, and every
command step and check is protected: a turn that a loop prompt started cannot change
it, and a turn the person started needs their approval to remove or weaken it.
Gated as: `save` writes a file; `rerun`, and an `edit` that needs the person's
approval, are held as a command is; every other call is read-only.

### `tools`

Present only under deferred disclosure. Finds and loads the tools whose
definitions a request does not carry; see [Tool disclosure](../internals/tool-disclosure.md).

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `search`, `load`, `list` or `help` |
| `query` | `search`: what you need, in plain words |
| `names` | `load`, `help`: tool names (at most 16 to load, 3 definitions shown for help) |
| `category` | `search`, `list`: `read`, `write`, `delete`, `shell`, `network`, `git`, `verify`, `device`, `agent` or `mcp` |
| `offset` | `list`: first entry (25 per page) |

### `attach_file`

Attach an image or audio file to the conversation. Needs the `media` feature.
Images are `png`, `jpg`/`jpeg`, `gif`, `webp`, `bmp` and `tiff`; audio is `wav`.
Audio goes to the model when it accepts audio; otherwise it is transcribed to
text through a speech-to-text model served over D-Bus (`tools.asr`, build
feature `asr`, Linux), and refused without that.

| Parameter | Description |
|-----------|-------------|
| `path` (required) | Image or audio file: a path, or a handle (`mcp-file://files/<id>`) of a file of the sven service's conversation, which is fetched into `.sven/files/` first |
| `note` | Note recorded with the attachment |
| `force_transcribe` | Audio: transcribe even when the model accepts audio (offered only in builds with `asr` on Linux) |

### `document_locate`

Search a PDF without reading it: the outline (chapters and sections, each with
the pages it covers) and the native text layer. Returns titles, page ranges,
per-page match counts and short snippets, never page text. Read-only. For text
files use `grep` or the shell; this tool is for PDFs, which they cannot search.
See [Converting one chapter](../guides/document-conversion.md#converting-one-chapter).

| Parameter | Description |
|-----------|-------------|
| `source` (required) | PDF: a path, or a file handle of the conversation (`mcp-file://files/<id>`) in a session of the sven service |
| `query` | what to find; omit to list the outline |
| `syntax` | `literal` (default), `regex` (Rust `regex`; `(?-i)` for case-sensitive), or `fzf` (extended search: `abc` fuzzy, `'abc` exact, `^abc` prefix, `abc$` suffix, `!abc` excludes, `a \| b` either, `\ ` a literal space; terms must all match one line; ranked best first) |
| `pages` | search only these pages, e.g. `600-700` or `1-5,9` |
| `depth` | outline levels listed (default 2 without a query, all with one) |
| `limit` | entries per list, 1-1000 (default 30) |
| `offset` | entries to skip, from a previous `next_offset` |
| `context` | snippet characters each side of a match, 0-1000 (default 60) |

Matching ignores case and treats line breaks as spaces. An unknown parameter,
an out-of-range value, an unparsable regex, or a query that matches the empty
string or only excludes is refused with the reason. Pages without a usable
text layer are listed in a `warning`: their text was not searched.

### `document_convert`

Convert a PDF, or a picture of one page, to a Markdown file with an OCR
model; the result is a control record, never the text. See [Converting PDFs to Markdown](../guides/document-conversion.md).

| Parameter | Description |
|-----------|-------------|
| `source` (required) | PDF, or picture of one page (PNG, JPEG, WebP, GIF, BMP): a path, or a file handle of the conversation (`mcp-file://files/<id>`) in a session of the sven service |
| `destination` | Markdown file to write, default the source's name with `.md`; a manifest is written beside it |
| `model` | OCR model: a spec, an `ocr.models` alias or a loose name ("deepseek ocr v2"); default `ocr.model` |
| `pages` | 1-based selection such as `1-5,9` |
| `ocr` | `auto` (native text where good, default), `always`, `never` |
| `confirmed` | The person agreed: convert although more pages need OCR than `ocr.confirm_above_pages` (20) |

More pages to OCR than `ocr.confirm_above_pages` are paid requests the person
agrees to first: without `confirmed` the tool answers `needs_confirmation` with
the page counts and sends nothing to the model.

In a conversation of the sven service (`sven rc`, hosted) the Markdown is also
a file of the conversation: the record's `file` is its handle, the person sees
it in the chat, and `run_model` passes it on by that handle.

### `web_fetch`

Fetch an http(s) URL and return it as readable text (HTML becomes markdown, JSON
is pretty-printed). Up to three redirects, 30 s timeout, no authentication, no
private-address filter. With a [`network`](configuration.md#network) section
it reaches only the allowed hosts; a refusal names the host.

| Parameter | Description |
|-----------|-------------|
| `url` (required) | http or https URL |
| `max_chars` | Size of one part, in bytes of the text (default `tools.web.fetch_max_chars`, 20000; at most 100000) |
| `offset` | Byte to start at, to read a long page part by part (default 0; a part never splits a character). A part that is not the last ends with `web_fetch(url=..., offset=N)`, the call that gives the next part |

### `http_request`

Send one HTTP(S) request with a chosen method, headers and body, and read the
answer: for APIs (a pub/sub topic, a paste service, a JSON-RPC peer) where
`web_fetch`, which only reads pages, is not enough. Returns the status line,
every response header and the body. Any HTTP status is an answer; only a
failure to get one (refused destination, unreachable host, timeout) is an
error. The answer is read as a stream and abandoned at `max_bytes`, so a huge
or endless body is never downloaded. Redirects (at most three) go through the
same [`network`](configuration.md#network) policy as the first request.
`agent` mode only, because a POST changes the world; the call and its result
are in the trajectory like any tool call.

| Parameter | Description |
|-----------|-------------|
| `url` (required) | http or https URL |
| `method` | `GET` (default), `HEAD`, `POST`, `PUT`, `PATCH` or `DELETE` |
| `headers` | Object of request headers (at most 32). `Host`, `Content-Length`, `Transfer-Encoding`, `Connection` and `Upgrade` belong to the transport and are refused |
| `body` | Request body text, at most 1 MiB |
| `max_bytes` | Response bytes to read, default 65536, at most 4 MiB. A longer body is cut there, and the reply says so and gives the `max_bytes` to ask for (a request that is safe to repeat only: this tool does not repeat one) |
| `timeout_secs` | Default 30, at most 120 |

`tools.web.public_only` applies to it as to `web_fetch`.

### `web_search`

Search the web. Where the search runs (`tools.web.search.provider`, default
`auto`):

- **The sven service**, when one is known: the server `sven rc` signed in to
  (hosted conversations and connected computers), else a `providers.sven`
  entry with a `base_url` and a key, else the server `sven auth login`
  signed in to. sven sends the query to `<base_url>/search`
  with that key; the service searches and bills the account the key belongs
  to, and a refusal (no credit, a revoked key) comes back as its message.
- **Brave Search** otherwise, with `tools.web.search.api_key`. `provider: brave` keeps Brave even when
  a sven service is known.

With neither, the call returns an error saying how to configure one.

| Parameter | Description |
|-----------|-------------|
| `query` (required) | Search query |
| `count` | Results, 1 to 10 (default 5) |

### `models`

Lists the models `run_model` can run, as the provider in `tools.media.provider`
lists them (default: the sven service, signed in or configured; a local brain
or any OpenRouter-compatible server with a `providers.<name>` entry works the
same way for video), one line each: its id, what it reads and makes (text,
image, audio, speech, video), the operation it is run as, its voices and its
prices. Offered in sven's own sessions while that provider has a key, and in
hosted sessions; a harness run or an embedding host gets it only with an API
and key of its own (`sven harness run --media-endpoint`), never from this machine's sign-in.

| Parameter | Description |
|-----------|-------------|
| `output` | What the model makes: `text`, `image`, `speech`, `audio`, `video`, `transcription` |
| `input` | What the model must read: `text`, `image`, `audio`, `file`, `video` |
| `query` | Words that must all appear in its id or name (e.g. `nano banana`) |

### `model_schema`

Everything needed to run one model: the operations it is run as, the
parameters each takes with their allowed values (enums and ranges, as the
provider lists them), how many reference images it takes, its voices and its
prices. For a video model, also the lengths and resolutions it renders and the
edits and actions it offers.

| Parameter | Description |
|-----------|-------------|
| `model` (required) | A model id from `models` |

### `run_model`

Runs one model once and answers its text and the files it made. Inputs and
outputs are files by handle ([media artifacts](../internals/media-artifacts.md)):

- In a conversation of the sven service (`sven rc`, hosted) what a model makes
  stays there: it is shown to the person and answered as a handle
  (`mcp-file://files/<id>`), and the next call reads it by that handle, so an
  image is edited or passed to a vision model without anyone reading its bytes.
- Elsewhere what it makes is saved under `tools.media.dir` (default
  `.sven/media`) and answered as a path.
- With a provider of its own (`tools.media.provider` naming a
  `providers.<name>` entry, e.g. a bring-your-own OpenRouter key) chat, image
  and speech are asked of its own `/chat/completions`, `/images` and
  `/audio/speech`, and inputs are paths. Speech is asked for as raw PCM
  unless `params.format` names another container (every speech provider,
  a local brain among them, writes PCM) and saved as a WAV at the rate the
  provider names in `X-Sample-Rate` (24 kHz when it names none); a WAV or
  MP3 answer is saved as it came. A sound in `inputs`, with
  `reference_transcript` when the model reads one, is the voice to speak
  in; `voice`, `instructions` and `seed` in `params` go to the provider as
  they are.

A generated raster image is also put in front of the session's own model when
that model takes images; speech, music and video are not. Each call is its
own invocation, charged once even when a resumed turn asks it again; asking
again in another call is another picture.

| Parameter | Description |
|-----------|-------------|
| `model` (required) | A model id from `models` |
| `operation` (required) | `chat` (text, also from images and, for a model that reads them, recordings), `image`, `speech` or `video`, as `model_schema` says; any other is refused before anything is sent |
| `prompt` (required) | What to make, ask or say |
| `inputs` | Files it reads: handles from the conversation or an earlier call, or paths in the working directory (sent inline, at most 15 MiB each) |
| `params` | The operation's parameters by name, as `model_schema` lists them (e.g. `aspect_ratio`, `resolution`, `voice`, `format`) |
| `output` | Also save the first file at this path in the working directory, under the extension of what was made when the path's own names another type (MP3 speech asked for at `line.wav` is saved as `line.mp3`); the answer says the path, which `inputs` then takes. A path outside the working directory is refused before the model runs |
| `name` | A short name for what it makes; the file's extension is added |
| `keep_as` | `chat` only: `markdown`, `json` or `text` keeps the answer as a file (a page's OCR, extracted fields) and answers its handle or path instead of its text, so the text never passes through the session's own model unless the agent reads it. JSON is kept as JSON only when it parses, otherwise as text with a note |

A `chat` answer cut off at the model's output limit says so, so the agent can
ask for less at once rather than trust a truncated page.

**Models that may keep data.** On the sven service, a model served only by
providers that may keep what they are sent runs only once the person allows
sharing data with it (Settings, Models); `models` marks such a model "may keep
data: the user must allow it before it runs". A call to one they have not
allowed is refused, its error naming `data_sharing_not_allowed`. In the
terminal the person is asked there and then: **Allow once** runs this call,
**Always allow this model** allows it from now on, **Deny** refuses it, and an
allowed call is run again at once. In a conversation of the sven service the
conversation asks the person instead. A session nobody answers (headless, a
sub-agent, a harness run) asks nobody and waits for nothing: the refusal is
the tool's answer. Where the person's organisation forbids sharing, the
error names `data_sharing_forbidden` and nobody is asked.

**Video** is a durable job written to a file. Its `params` are the video
API's: `duration` (seconds), `resolution`, `aspect_ratio`, `generate_audio`,
`seed` (another seed is another take), `size` (`WIDTHxHEIGHT`), `references`
(a list of `{path, kind}`, kind `image`, `video` or `audio`, named in the prompt
by order within their kind: `<Picture 1>`, `<Video 1>`, `<Audio 1>`; paths in
`inputs` become references too), `action` (e.g. `ref2va`), `edit` with
`input_video` (`extend`, `upscale`, ...) and `params` (the action's or edit's
own). The same video request (model, arguments, and the content of every input
clip and reference) answers the clip already made, in this session or a later
one, and is never paid for twice; a request the provider failed is asked again
once more under a new name. It asks for approval under `--approval manual`, as
every write does: a model run is paid for. `sven media generate` makes the
same video request from the command line, for scripts and harness checks.

### `join_videos`

Joins MP4 clips of the working directory, in the order given, into one file,
answering the film's length, frames and size. The clips are copied as they
are, never re-encoded, so they must be encoded alike (one model at one size);
one that is not is refused by name. Each clip's sound is cut or padded to its
picture, so a film of many shots never drifts out of sync. Clips with and
without sound join only as pictures (`video_only`). Fragmented MP4 is refused.
`sven media join` does the same from the command line.

| Parameter | Description |
|-----------|-------------|
| `clips` (required) | The clips, in the order they play |
| `output` (required) | The file to write, in the working directory; written whole or not at all |
| `video_only` | Leave the sound out |

### `set_subagent_policy`

Sets the session's sub-agent policy when the person says which models
sub-agents may use, which model a mode or persona uses, or how many run at
once: `models` (the only allowed ones; `null` for any), `mode_models` (mode or
persona name to model; `null` removes one), `max_parallel` (a number, `0` for
no sub-agents, or `"unlimited"`; 8 unless the person says otherwise) or
`reset`. Only the person's own turns may run it; it answers with the policy
in force. See [Sub-agent policy](../concepts/delegation.md#sub-agent-policy).

### `task`

Delegate to a sub-agent. `spawn` (the default) runs the sub-agent to completion
and returns its final answer; the call blocks, so several calls run several
sub-agents. The other actions inspect a finished sub-agent's output buffer or
list the discovered subagent personas. A sub-agent runs as its own process with
the sub-agent tool set, cannot spawn further sub-agents, and is held to the
parent's permissions and approval mode. See [Delegation](../concepts/delegation.md).

| Parameter | Description |
|-----------|-------------|
| `action` | `spawn` (default), `status`, `read`, `grep`, `agents`; `ledger` with addressable context |
| `prompt` | `spawn`: complete, self-contained task (required for `spawn`) |
| `description` | `spawn`: short label shown in the TUI |
| `mode` | `spawn`: `research`, `plan`, `agent` (default) or the name of a discovered subagent persona |
| `workdir` | `spawn`: working directory, inside the session's scope |
| `model` | `spawn`: model override, held to the person's sub-agent policy (see `set_subagent_policy`) |
| `isolation` | `spawn`: `none` (default: a writing child works in the parent's tree) or `worktree` (a writing child works in its own git worktree and its change is merged into the parent's tree when it succeeds; refused for read-only children and outside a git repository). See [Isolated writing children](../concepts/delegation.md#isolated-writing-children) |
| `inputs` | `spawn`: files the sub-agent works on, handles (`mcp-file://files/...`) or paths in the working directory. Each is named in its first message so it can pass it on to a model, and each image (at most 3 MiB) is attached for it to see. In a conversation of the sven service the sub-agent's own model runs belong to that conversation, and the files they make are relayed with its result. A session held to an allow list (a hosted one) holds its sub-agents to the same list without `task`, the same web and location limits and its own endpoints and key, handed to the child on its stdin (`sven acp serve --parent-terms-stdin`), never through a file or the environment; a hosted child runs inside the host's own confinement |
| `handle` | `status`, `read`, `grep`: output buffer handle from a spawn (required) |
| `start_line`, `end_line` | `read`: line range (default 1 to 50) |
| `pattern`, `context_lines`, `limit` | `grep`: regex (required), context (default 2), maximum matches (default 50) |
| `evidence`, `evidence_visibility`, `deliverable`, `paths` | `spawn`, only with addressable context (`context.assembly.mode` other than `off`): chunk ids to brief the child with, how much of them to show, the answer shape wanted, and the files it works on |

In a read-only session the children are held to read-only modes.

### `memory`

Key-value notes that persist across sessions, plus read access to the project's
knowledge documents (`.sven/knowledge/`). Notes live in `memory.json` in sven's
config directory unless `tools.memory.memory_file` says otherwise.

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `set`, `get`, `delete`, `list`, `search_knowledge`, `list_knowledge` |
| `key`, `value` | `set` takes both; `get` and `delete` take `key` |
| `query` | `search_knowledge`: keywords |

`set` and `delete` are write calls; the other actions are read calls. In `plan`
and `research` the kernel refuses the write actions.

### `semantic_memory`

Facts, notes and contacts in the persistent SQLite memory store, recalled by
words. Present in builds with the `memory` feature when the store opens.

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `remember`, `recall`, `forget`, `list`, `get` |
| `content`, `tags`, `entity`, `source` | `remember`: text, tags, who or what it is about, where it came from |
| `query` | `recall`: words to search for |
| `limit` | `recall` (default 10), `list` (default 20) |
| `tag_filter` | `list`: only memories with exactly this tag or entity |
| `id` | `forget`, `get`: memory id (opaque text) |

`remember` and `forget` are write calls; `recall`, `list` and `get` are read calls.
See [Memory](../concepts/memory.md).

### `skill`

Load, list or search skills, the task-specific instructions bundled with a
project. See [Skills](../guides/skills.md).

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `load`, `list` or `search` |
| `name` | `load`: the skill's command, for example `sven/plan` |
| `regex` | `list`: filter on command, name or description; empty lists all |
| `query` | `search`: what the task needs, in plain words (up to 8 results) |

### `system`

Session controls. `switch_mode` moves to `research`, `plan` or `agent`, only
within the authority of the mode the session started in (a read-only session
cannot switch to a mode that can write). The MCP actions are refused in research
and sub-agent sessions, and in any session whose current mode is not `agent`.

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `switch_mode`, `switch_model`, `add_mcp_server`, `remove_mcp_server` |
| `mode` | `switch_mode`: `research`, `plan` or `agent` |
| `model` | `switch_model`: fuzzy model name |
| `name` | MCP actions: server name, which becomes the tool prefix |
| `command`, `args`, `env` | `add_mcp_server` (stdio): executable, arguments, environment |
| `url` | `add_mcp_server` (http): server URL |

The MCP actions write the nearest `.sven/config.yaml`. As calls, `switch_mode`
and `switch_model` are read calls, `remove_mcp_server` is a write call and
`add_mcp_server` is a shell call, because it starts a command.

### `ask_question`

Ask you one to three multiple-choice questions and wait for the answers; "Other"
is always appended. Offered where the session can route a question: the
interactive TUI answers it, an embedding host may park it or answer it at once
with a "no user available" reply, and a session assembled without a question
channel does not have the tool.

| Parameter | Description |
|-----------|-------------|
| `questions` (required) | 1 to 3 items of `{prompt, options (at least 2), allow_multiple}` |

### `connector_find`

Look up MCP connectors by name, host or https address and say whether each is
connected. Read-only: nothing is connected and nobody is asked. Offered in a
session signed in to an account (it has the `connectors` server), which looks
the service up by name, and otherwise in a session that may manage MCP servers
(not confined, and `system` not removed by `tools.only` or `tools.disabled`),
which connects by address: a bare name finds only a server already configured.
The account's own `connector_find` and `connector_auth` tools are hidden from
the model: these are the tools it sees. An account whose server does not offer
them yet answers that it cannot connect from a conversation.

| Parameter | Description |
|-----------|-------------|
| `query` (required) | A name, a host or an https address, 1 to 200 characters |

The answer is `{"connectors": [...]}`, at most 8, each with `reference`, `name`,
`url`, `source`, `sign_in` (`kind` and, for OAuth, `host`), `status`
(`connected`, `available` or `unavailable`, with `tool_prefix` or `why`).

### `connector_auth`

Ask you to connect one MCP connector, then see it through. The question is the
consent: it is always put to you (no approval mode, auto-accept or sub-agent
answers it) with the server's host first, where the sign-in happens and where
the server will be written, and the two answers `accept` and `decline`. Nothing
is added, registered or opened before you accept; a declined or failed attempt
leaves no configuration entry, server or credential. In a signed-in session
the question carries a page of your account's server (never a service's own
page; sven refuses one on another origin) that you open to connect, and the
account keeps the credential; sven then asks the account until you have
decided, for at most ten minutes. With nobody to ask
(headless, `sven acp serve`, a parked session) the call ends at once with
`authentication_required`. The agent is told to call it only when you asked for
the connection.

| Parameter | Description |
|-----------|-------------|
| `connector` (required) | A `reference` from `connector_find`, or an https address |

The answer is `{"state", "name", "tool_prefix", "tools", "message"}` with state
`connected`, `declined`, `expired` or `unavailable`. The new server's tools are
deferred: the answer names their prefix so the agent can load them. A server
connected from this machine is written to the user configuration file with the
default tool policy (each of its tools asks), never `allow`, and only https
addresses on the public internet are connected.

### `context`

Memory-mapped analysis of content too large for the prompt. Full profile only
(see above), except that a session with addressable context or a conversation
journal offers a `context` tool that carries only the actions that give evidence
back (`expand`; `recall` and `journal`), so a shortened tool result or an id a
compaction listed is never a dead end.
See [Large content](../guides/large-content.md) and
[Context tools](../internals/rlm-context-tools.md).

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `open`, `read`, `grep`, `query`, `reduce`; `expand` with addressable context; `recall` and `journal` with a conversation journal |
| `path` | `open`: file or directory |
| `include_pattern`, `recursive` | `open`, directories: file-name wildcard filter, recurse (default `true`); accepted though not listed in the definition |
| `handle` | `read`, `grep`, `query`, `reduce`: handle from `open` or `query` |
| `start_line`, `end_line`, `file` | `read`: line range; `file` picks one file of a directory handle |
| `pattern`, `context_lines`, `limit` | `grep`: regex, context lines (default 2), maximum matches (default 50) |
| `prompt` | `query`, `reduce`: analysis or synthesis prompt |
| `ranges`, `chunk_lines`, `max_parallel` | `query`: explicit line ranges, lines per chunk, concurrent sub-queries |
| `chunk`, `first_line`, `last_line` | `expand`: chunk id (`c-` and 16 hex digits) and optional line range |
| `id` | `recall`: an entry id (`<conversation>#<n>`), a call id, a chunk id or a SHA-256; the answer is the output as it was kept, or why it is not there ([Recall](../internals/journal.md#recall-by-id)) |
| `offset` | `recall`: the byte to read a long output from. An output over 64 KB comes in parts that say "bytes a-b of N" and end with the exact call for the next (`offset=b`); the last says it is the end |
| `kind`, `thread`, `tool`, `run`, `step`, `errors`, `after`, `limit` | `journal`: exact filters on the conversation's entries, failures only, entries after a number, at most `limit` lines (default 50) |

`open`, `read`, `grep`, `expand`, `recall` and `journal` are read calls. `query` and `reduce` send
content to the session's model and are network calls.

### `gdb`

Drive a GDB session against embedded hardware. Offered in the full tool set, on
Unix, in builds with the `gdb` feature. See [Debugging](../guides/debugging.md).

| Parameter | Description |
|-----------|-------------|
| `action` (required) | `start_server`, `connect`, `command`, `interrupt`, `wait_stopped`, `status`, `stop` |
| `server_command`, `force` | `start_server`: server command line (discovered from the project when omitted); kill whatever listens on the port first |
| `host`, `port`, `executable`, `gdb_path` | `connect`: server host (default `localhost`), port (inferred from `start_server`, else 2331), ELF for symbols, GDB binary (default `tools.gdb.gdb_path`) |
| `command` | `command`: the GDB command |
| `timeout_secs` | `command`, `interrupt`, `wait_stopped`: override the timeout |

### `android`

Control one attached Android device over ADB: `display_info`, `screenshot`, `tap`,
`swipe`, `type_text`, `key_event`, `go_home`, `launch_app`, `force_stop`,
`list_packages`, `current_app`, `wait`, `find_element`, `ui_signature` and
`screen_is_secure`. It is added only to sessions in the `ui-test` mode, in builds
with the `android` feature; `SVEN_ANDROID_SERIAL` pins the device when more than
one is attached, and the `serial` argument overrides it per call. It is gated as
device control, which no other mode grants.

## Core and deferred disclosure

`tools.disclosure.mode` is `deferred` for a program that reads the configuration
file and does not set it. A request then carries the full definitions of the
core tools and of the tools the model has loaded, and one summary line per other
tool in the description of the `tools` tool. The core tools are `edit_file`, `grep`,
`read_file`, `shell`, `skill`, `todo`, `write_file` and `tools`. The model loads the rest
with `tools` (`action: load`). `--tool-disclosure full` (or `mode: full`) sends
every definition with every request. Loading changes only what the model is
shown; a loaded tool is gated exactly as before. See
[Tool disclosure](../internals/tool-disclosure.md).

## Approval

Two things decide whether a call runs: the **mode**, which says what the
session may do at all, and the **approval mode**, which says whether an allowed
call is put to you first. Approval never widens a mode.

### What each mode allows

The kernel checks every call against the capability it is gated under:

| Mode | Allowed capabilities |
|------|----------------------|
| `agent` | read, write, shell, network, git |
| `plan`, `research` | read, shell, network, git (never write) |
| `ui-test` | device control for the `android` tool |

### `--approval auto`

In a terminal, `agent.approval` of the configuration says how sven works, and sven
asks for it at its first start. `auto` is what every run without a person uses. Every call
the mode allows runs without asking you, shell commands and file writes
included. Two things still apply:

- A shell command matching `tools.deny_patterns` is refused and never runs. The
  defaults are `rm -rf /*` and `dd if=*`. The same patterns refuse a `gdb` server
  command and the shell side of a GDB `shell`, `!` or `pipe` command, and they apply in
  `sven mcp serve`, in sub-agents and under manual approval.
- A call the mode does not allow fails without reaching the tool (for example
  `write_file` in `plan` or `research`).

### `--approval manual`

With `--approval manual` every call whose capability is not read-only is shown
to you with its tool and arguments and runs only after you answer `yes`. Read
calls (`read_file`, `grep`, `find_file`, `todo`, `skill`, `tools`, `task`, the
read actions of `memory`, `semantic_memory` and `context`) and sub-agent spawns
are not asked about; write, shell, network, git and device calls are,
including `web_fetch`, `web_search`, `write_file`, `edit_file`, `gdb`, and the
`query` and `reduce` actions of `context`. A sub-agent's calls come to the same prompt.
Manual approval needs the interactive TUI; sven refuses to start it headless, in
a pipe, as a subcommand or as a team member. Key bindings and the prompt are in
[Agents and modes](../concepts/agents.md#approval).

One exception: a `shell` command that matches `tools.auto_approve_patterns`, and
matches no deny pattern, runs without asking. The defaults are:

```yaml
tools:
  auto_approve_patterns: ["cat *", "ls *", "find *", "rg *", "grep *"]
  deny_patterns: ["rm -rf /*", "dd if=*"]
```

Patterns are globs (`*` any run of characters, `?` one character) matched against
the whole command text as written. A command that contains `;`, `|`, `&`, `<`, `>`,
a backtick, `$(` or a line break never matches an auto-approve pattern, so
`ls *` does not approve `ls; rm -rf ~`. Patterns are a convenience, not a security
boundary: confine what an agent may do with `--mode`, `tools.disabled` and a
sandbox. Setting either list replaces its defaults.

### Other surfaces

Over ACP and `sven mcp serve` a host-side permission requester can answer each
call. A tool then carries a default policy: `shell`, `write_file`, `edit_file`,
`task`, `gdb` and `android` ask; the rest run. `sven mcp serve` offers
`edit_file`, `find_file`, `grep`, `read_file`, `read_lints`, `shell`, `web_fetch`,
`web_search` and `write_file` (narrow it with `--tools`). `read_lints` (linter
diagnostics for files or directories, with `paths` and `workdir`) exists on that
surface only. `sven tool list` and `sven tool call <TOOL>` run the built-in tools
directly, without a model: the tools an agent session is offered, except those
that act on the session's own state (its mode, sub-agents, background jobs,
loaded context, or the person answering it). Their `shell` runs no background
commands.

## Tool definition size

Every definition is sent on every request, so their size is pinned by a test.
See [Tool definitions](../internals/tool-definitions.md).
