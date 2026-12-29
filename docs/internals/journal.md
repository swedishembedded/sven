<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements solutions for keeping one durable record of an
agent conversation that every view is rebuilt from, for its clients. If your
team needs expertise in event-sourced agent records then you can procure our
services by sending an email to info@swedishembedded.com.
-->

# The conversation journal

The journal is the one canonical, append-only record of a conversation. The
chat, a run's progress, the files and an export are computed from it; none of
them is a second record. The crate is `sven-journal` (foundation tier).

## An entry

Each line of a journal is one entry:

```json
{"conversation":"0b5f3c2e-...","thread":"main","seq":3,
 "writer":{"kind":"host","id":"<host run id>"},"at_ms":1766000000000,
 "body":{"kind":"tool_call","call_id":"call-1","tool":"shell",
         "arguments":{"form":"inline","text":"{\"command\":\"ls\"}"}}}
```

| Field | Meaning |
|---|---|
| `conversation` | The conversation's id: 1 to 128 ASCII letters, digits, `-`, `_`, `.` |
| `thread` | `main`, or the thread a `thread_forked` or `thread_opened` entry opened |
| `seq` | The entry's number in the conversation, from 1, with no gap |
| `writer` | `kind` `host` (the process that runs turns and runs) or `server`, and its `id` (a host's run id is fresh each time it starts) |
| `at_ms` | When it was written, milliseconds since the Unix epoch (UTC) |
| `answer_id` | Optional: the answer the entry belongs to (the id a server gave the input whose turn wrote it). Written only when set; a release before it writes none, and a reader that predates it ignores it |
| `body` | What happened; its kind in `kind` |

An entry never changes once it is written; a correction is a new entry. Its id
is `<conversation>#<seq>` (`EntryId`), and `Journal::get` finds it by that id.
Recall builds on these ids.

### Kinds

| Kind | Key fields |
|---|---|
| `message` | `role` (`user`, `assistant`, `note`, `host`, `peer`), `content`, `reasoning`, `attachments` (images and sounds), `origin` (where it came from when it is not a person's words: a loop's prompt names its `run`, `step`, `item`, `attempt`, `turn` and `prompt` kind, and is a `host` message with no authority of the person) |
| `tool_call` | `call_id`, `tool`, `arguments` (the argument text as the model wrote it) |
| `tool_result` | `call_id`, `tool`, `is_error`, `output` (the tool's own), `shown` (what the model was shown, where it differs), `images` (those it returned, as a message's attachments), `artifacts` (file handles), `cut` (the tool cut its output before sven got it: `total_bytes`, `kept_bytes`, and where the `rest` was), `file` (the version of the file it read: `path`, `sha256`, `bytes`, `modified_ms`); `entities`, the typed objects the result names (`sven_vocab::entity`, bounded), written only when there are some |
| `command_output` | `call_id`, `tool`, `output`, `cut`: what a command wrote whose call has no result that holds it (it ran in the background, or was cut off); written when the command ended ([below](#the-whole-output-of-a-command)) |
| `approval_asked`, `approval_answered` | `call_id`, `tool`, `capability`; `approved`, `by` |
| `question_asked`, `question_answered` | `id`, `questions`, `link`; `answer` |
| `goal_set`, `goal_changed`, `goal_met`, `goal_given_up`, `goal_cleared` | the whole `goal` as it stands; `note`; `reason` (given up); `goal_id` (cleared). The goal of a loop step's agent is journaled with the same kinds (from the run's `goal` harness events); its `goal_met` also names the `run` and `step`, and `by`, the person, when a person marked it met (absent when its check or the agent's report did) |
| `loop_revision_accepted` | `loop_id`, `revision`, `digest`; `previous_digest`, `source` (the saved loop or template the plan was written from; its steps are protected) and `source_digest` (the digest of the source's revision it was written from or saved as: the plan differs from its source when its own digest is another), `by` (`person`, `model_in_person_turn`, `model_in_loop_turn`), `operations` (in words), `bundle` (a content: the revision's bundle, kept by digest) and `outline` (the plan as a pane lists it: each step's kind, title, grey line, the fields it reads and sets, the steps it reads from; and the fields), so a surface needs no compiler |
| `loop_filled` | `field`, `value` (a content), `source` (`person`, `model`, `command`, `default`), `found_at` (the model's one line of where it found it), `run`, `step` |
| `loop_verdict` | `run`, `step`, `item`, `attempt`, `status` (`done`, `blocked`), `evidence`, `obstacle`, `needs` |
| `run_started` | `run`, `plan_digest`, `bundle_digest`, `input_digest` |
| `run_continued` | `run`, `from_run`, `carried` (`task`, `digest` of each task carried over): the run continues a superseded run of an earlier revision; written after its `run_started` |
| `step_started` | `run`, `step`, `primitive`, `item`, `attempt`, `environment` (`id`, `working_dir`), `repositories`, `artifacts_used` |
| `attempt_ended` | `run`, `step`, `outcome` (`completed`, `failed`, `retried`, `skipped`), `item`, `call_id`, `duration_ms`, `reason`, `repositories`, `artifacts_used` |
| `gate_verdict` | `run`, `step`, `passed`, `gate`, `exit_code` |
| `run_progress` | `run`, `event`: any other harness event, as `HarnessEvent` spells it; an event of a later release reads as `HarnessEvent::Unknown`, so the entry stays readable |
| `request_context` | what the thread's requests are sent with beside its messages, whole: `model` (the one asked for), `system` (the system messages, a list of contents) and `tools` (a content: the JSON array of `{name, description, parameters}` offered, in order). It is about the request of the reply before it and every later one until the next such entry: written after the first reply, and again after a reply whose request was sent with something else; a delegated agent's thread has none |
| `context_transition` | `segment` (the one that opens), `cause` (`compaction` with its strategy, token counts and `round`, the tool round of the turn it happened in, written only when not 0, or `rewrite` of `system`, `tools` or `history`), `summary`, `refs` (entry ids) |

A compaction is a `context_transition` that closes its segment and opens the
next (CTX-2). The journal completes it as it is written: `segment` is one
past the highest the thread has seen (segments are numbered from 1; a
rewrite's number is the one its request gave), and `refs` names the
messages and tool results of the thread since its last compaction, which
stay in the journal. Its `summary` is the notes the next segment starts
from, which end with the recall index (below).
| `artifact_published` | `run`, `step`, `path`, `digest`, `version` |
| `command_accepted`, `command_refused` | `request_id`, `command`, `reason`; `state` for a loop command (`run`, `revision_digest`, `step`, `attempt`, `item` as the command left them); `result` for a loop command that answers with data (`save`: where it was kept; `library`: the saved loops) |
| `diagnostic_flag` | `flag` (`error`, `events_dropped`, `refused`, `reported`), `detail`, `refs` |
| `reviewed` | `path`, `sha256` (when known): the person marked a file the conversation changed as reviewed, recorded by the surface they used (`SessionController::mark_reviewed`); a note, not a decision |
| `run_ended` | `run`, `conclusion` (`completed`, `failed`, `cancelled`, `superseded`, `stopped`), `outcome`, `reason`; `trajectory`, `audit` (additive: the run's records a server keeps as stored payloads, each `digest` and `bytes`; `cut`, with `total_bytes` and `kept_bytes`, only in entries of releases that cut a long record) |
| `thread_forked` | `thread`, `from_thread`, `after` (the last parent entry the thread keeps) |
| `thread_opened` | `thread`, `parent`, `what` (`agent` or `step`), `opened_by` (a short title: the subagent's task description, or the step with its item), and, additive, `run`, `step`, `item`, `attempt` for a step, `call` (the parent's tool call) for a subagent. It is the first entry of a nested thread, written on that thread. It names no state: a reader takes it from the step's `attempt_ended` or the call's `tool_result`. An older reader skips the entry and still reads the thread |
| `settings_changed` | `model` and `mode` as they stand after the change; `by`, the person, when a person changed them |
| `turn_ended` | `stopped` (written only when true: the answer was stopped before it ended), `partial`, the words a stopped answer had written that no filed reply holds, and `context` (`used`, `window`: how full the model's context window was after the turn, when a request reported it; ADR 0014); its `answer_id` names the answer that ended |
| `approval_details` | `call_id`, `connector` (`service`, `account`, `tool`, `asks`) and `data_sharing` (`model`, `allowed`: `once` or `always`), both optional: what a server knows of a call that waits for approval or was decided; a later entry replaces the fields it names (ADR 0014) |
| `conversation_moved` | `from` (absent when the conversation had no place), `to`, `initiator` (`person` or `agent`) and `goal_cleared` (written only when true): a line of the transcript that a server writes when it moves a conversation (ADR 0014) |
| `version_started` | `from_entry` (the entry the new version replaces from: the person's message being edited, or the first entry of the answer being replaced; an entry id of this conversation, earlier than this entry) and `cause` (`edit`, `regenerate`, `retry`; a later cause reads as `unknown`). The edited text is the next `message` entry. See [ADR 0013](../adr/0013-journal-versions.md) |
| `entries_withdrawn` | `from_entry` and `to_entry`: the entries between them, both included, are no longer part of the conversation a person reads; they stay in the journal. Both are entry ids of this conversation, earlier than this entry, and `from_entry` is not after `to_entry`. See [ADR 0013](../adr/0013-journal-versions.md) |

A journal never rewrites or deletes. Editing a message, asking for an answer
again, retrying a failed one and removing messages are the two kinds above:
`version_started` ends the previous version of the conversation at
`from_entry` and the next `message` entry begins the new one;
`entries_withdrawn` hides a range. The journal refuses to write either when it
names an entry of another conversation, an entry that is not before it, or a
range that runs backwards. A host says it writes them with the capability
`journal-versions`; a reader that does not know them skips them and shows
every message ([the interaction model](interaction-model.md) folds them).

A server adds facts that a host does not know with three optional fields of
`message` (`by`, an opaque reference to a co-writer of a shared conversation
that the server resolves for display and never an address or a name; `files`,
the names of the files the person attached; `mentions`, what the message
names) and the kinds `approval_details` and `conversation_moved` ([ADR
0014](../adr/0014-journal-facts-of-a-server.md)). A host says it keeps them
with the capability `journal-facts`; a server sends them to no other host.

The artifact versions a step read as inputs (`artifacts_used`, additive, empty
when none) name the run's `input`, the `version` id and the `digest` the run
checked; a step used an input when one of its templates reads `inputs.<name>`.
An `artifact_published` that a server records (capability `artifact-versions`,
writer `server`) carries the `version` it numbered and the lowercase hex
SHA-256 as `digest`; the host does not write its own for a file the server
published, and writes one with no `version` only when it has no such server.

A repository a step used (`repositories`) names its `path`, its `access`
(`read` or `write`) and its `commit_before` and `commit_after`, for
coordinating conversations that work in one environment. A harness run fills
them from its workspace: the git repository holding it and each repository
in a directory directly inside it (`sven_workspace::workspace_repositories`,
two bounded git commands each). `step_started` lists them with
`commit_before` (`access` `read`: the step's workspace holds them);
`attempt_ended` gives both commits, and `write` when the attempt changed the
commit or anything `git status` reports (a repository that appeared during
the attempt is `write` too), `read` otherwise. The repositories are read on
the journal's barrier, before the step's work starts. A workspace git cannot
read (git is missing, it does not answer in time) is recorded once per run
as an `error` flag, and the run goes on with `repositories` empty.
`environment` is filled when the writer was told where it runs.

A kind this release does not know reads as `Body::Unknown` and is skipped by
every view: a later release adds kinds without breaking an older reader. The
same holds for a `role`, `outcome`, `conclusion`, `flag` or writer `kind` it
does not know.

### Content

Text is `{"form":"inline","text":...}` up to 16 KiB (`INLINE_LIMIT`). Longer
text is stored once by content and the entry holds
`{"form":"stored","digest":<sha256 hex>,"bytes":N}`, the same address the
evidence store (`sven-chunks`) keeps a payload under. A published file is
`{"form":"artifact","id":...,"version":...}`, kept by whoever stores
artifacts. A message's `attachments` (an image or a sound, as its data URL)
are always stored, whatever their size, so a message of an image alone is an
entry with empty `content` and one stored attachment. `Journal::content`
reads stored text back and checks its digest; it says when the content is not
available instead of guessing.

## Derived from the event stream

There is one event type, `SessionEvent`. `EventFold` is a pure fold from it to
entry bodies, so the journal is the record of that stream's completed parts:

| Event | Entry |
|---|---|
| `ReplyFiled` | an assistant `message` (text and reasoning, when either is there) and a `tool_call` per call, with the argument text exactly as streamed |
| `ResultShown` then `ToolCallFinished` | one `tool_result` |
| `UserMessage`, `Steered` | a user `message` |
| `NoteFiled`, `Notice` | a `note`, `host` or `peer` `message` |
| `Question`, `QuestionAnswer` | `question_asked`, `question_answered` |
| `GoalUpdated` | a goal kind, classified against the goal before it |
| `ContextCompacted`, `ContextRewritten` | `context_transition` |
| `Error`, `EventsDropped` | `diagnostic_flag` |
| `ModelChanged`, `ModeChanged` | `settings_changed`, with both settings as they stand |
| `TurnComplete`, `Aborted` | `turn_ended` (an aborted turn's partial text in `partial`) |
| the events of a run's kernel session while a step with a context of its own takes its turns (`agent`, `predict`, `delegate` steps) | on the thread of that step execution, `step-<run>-<step>[-<item>]` (shortened with a digest past 96 characters), opened by a `thread_opened` (`what: step`) written before its first entry; its repair and retry turns continue it, and a subagent of the step's agent is a child of that thread. The thread `main` holds none of them; the run's own entries (`step_started`, `attempt_ended`, `gate_verdict`, `run_ended`) stay where the run writes. A journal written before this wrote the turns on `main`, and still reads |
| `Harness` | `run_started`, `run_continued`, `step_started`, `attempt_ended`, `gate_verdict`, `artifact_published`, `run_ended` (a `superseded` harness event is a `run_ended` with conclusion `superseded`), or `run_progress` (a carried or uncertain task, a person's decision on it, among others) |
| `SubagentStarted`, `SubagentEvent` | on the delegated agent's own thread `agent-<handle>`: a `thread_opened` (`what: agent`) naming the writer's thread as parent, its prompt as a user `message`, its words as an assistant `message` when it calls a tool or ends, each `tool_call` and `tool_result`, and a failure as an `error` flag |

Deltas, `TextComplete`, `ToolCallStarted` (the reply carries the call),
progress, token usage (but for what a request says changed of its prompt), sampling records, waiting notices, the context budget
and the kernel's transition trace are live stream only and are never entries
(`EventFold::is_live_only`).

## Who writes it

- **A session.** `SessionOptions::journal` (`sven-frontend`) gives a session
  its journal. The `SessionController`, which every surface opens its session
  through, then records each message the person posts (`post`, `submit`,
  `submit_parts`: the message's words and its images and sounds) before the
  turn that answers it, and passes every event of every build of the session
  (the first and each rebuild after a mode or model change) through the fold
  on its way to the surface: an entry is written before the surface sees its
  event. Appends run off the async workers; a failed append is logged and the
  session goes on.
- **An edited conversation.** `resubmit` (edit and resubmit, regenerate,
  branch from an earlier message) is given the conversation the next turn
  sees. When it does not continue the conversation so far, the controller
  writes a `version_started` on the journal's current thread, and the turn
  goes on there; the thread is not forked, so every view that folds it sees
  the new version. The entry names the entry the new version replaces: the person's message that was edited (`edit`), or sent again as it
was or whose answer was taken back (`regenerate`; for an answer, the first
entry of that answer). Nothing is written when the journal does not
hold what the history does. The terminal's removal of messages writes no
`entries_withdrawn` yet: a surface that names the entries of the messages it
removes writes them.
- **Questions and approvals.** The controller records every question and
  approval its session puts to whoever answers, as it passes between the
  kernel and that answerer: the kernel's gates (a question the agent asks, an
  approval under manual approval), the questions a terminal's tools ask, and
  each tool whose policy asks first (through the session's permission
  requester). Each is recorded when asked (`question_asked`;
  `approval_asked` with the call's tool and capability, a kernel approval's
  id standing for its call) and when answered, before the answer reaches the
  kernel. A session nobody is at records its answers as by `unattended`.
- **Commands.** `sven rc` records each loop command's outcome with the
  state it left (`docs/guides/remote-control.md`, "Loops"), and what it does
  with each message the server sends, under the answer id the server gave it: `command_accepted`, or
  `command_refused` with the reason (a message over the size limit, a
  compaction asked while a turn runs). A command refused before the
  session's actor runs (a host with no room for another conversation) has no
  journal to go to.
- **The terminal, headless runs and editor sessions.** Each keeps its
  conversations' journals under `<data dir>/sven/sessions/journal/`, named by
  the session id, written as the process's host run
  (`sven_frontend::journal::host_writer`). The terminal launches each
  session's agent task with its session id (`SessionLaunch::conversation`),
  so the journal follows the session the person switches to; `sven` run
  headless names it by the session it records (the one it resumes, the
  trajectory file's stem, or a fresh id); an ACP session by its session id. A
  journal another process already writes (the same session open twice) is
  not opened: that session runs without one, and says so in the log.
- **`sven rc`.** Each hosted session records into
  `<data dir>/sven/remote/sessions/journal/<session id>/`, written as the
  host's run, and keeps it with the server (`docs/guides/remote-control.md`,
  "The conversation's journal"): it reads the server's entries before it
  numbers the conversation, appends the server's facts as written, and
  uploads its entries, each naming its answer, before it reports a turn's
  end. Beside the journal, `uploaded` names the highest number known to be
  the same at the server. The journal goes with the session when its
  conversation is closed, and is pruned with it when unused.
- **A harness run.** `HarnessRun::with_journal` (`sven-sdk`, which re-exports
  the crate as `sven_sdk::journal`) records the run as it goes. Its start is
  on disk before the run is kicked. Its progress (steps started, attempts
  ended, gate verdicts, publications, its end) is its trace, journaled on the
  kernel's dispatch barrier: the transition that records a step holds its
  effects until the step's entries are `fsync`ed, and the barrier that hands a
  host its item checkpoint or publication runs after it. So the work after a
  step never starts before its record is kept, a checkpoint never covers an
  entry the journal lacks, and a run killed at any moment keeps every entry
  its last checkpoint covers. Trace records are journaled once each, by their
  index in the trace: a run resumed from its checkpoint with the same
  conversation's journal starts after the records the checkpoint carried,
  writes a second `run_started` (the resume) and continues, repeating none of
  them. Work a kill cut off after the last checkpoint stays in the journal as
  it was written, and the resume records doing it again. The kernel
  session's messages and tool calls, and the run's other events, are
  appended in the order the run publishes them by one writer task; all are
  written by the time `execute` returns. Events the run's observation stream
  lost are recorded as an `events_dropped` flag at the gap. A host that
  keeps the run's records (`HarnessRun::hold_run_end`) gets the run's end
  instead of the journal (`take_run_end`), with its trajectory and audit
  log (`records`), and writes the end itself once it has kept them, naming
  them in it; `sven rc` does so.

## The local store

```text
<root>/<conversation>/journal.jsonl      one entry per line
<root>/<conversation>/payloads/<sha256>  stored content
<root>/<conversation>/spool/             outputs of commands still running
```

An append writes its batch in one write and `fsync`s it before it returns; a
payload is written durably before the entry that refers to it. An open
journal holds an exclusive lock on its file, so one process numbers a
conversation's entries. A crash in the middle of a write leaves a torn last
line, which the next open cuts away; a damaged line before the last is an
error, never skipped.

### Why its payloads are not the evidence store's

A session with context assembly on also keeps raw evidence by content, in
`sven-chunks`. The journal keeps its own `payloads/` beside it rather than
sharing that store, because the two make different promises:

- The evidence store exists only while context assembly is on, and the
  journal must keep every completed part whatever assembles the context
  (CTX-1). A harness run, `sven rc` and a headless run write journals where
  no session's evidence store is open.
- The evidence store lives in the project's working tree
  (`.sven/context/<store id>/`, a fresh id for each session not resumed); a
  conversation's journal lives with the session store and outlives the
  working tree, which a host may lay out and throw away for each run.
- An evidence payload is written atomically but not flushed, and trusted
  only once its digest has been checked, and one over 8 MiB is refused. A
  journal payload is `fsync`ed before the entry that names it is written,
  and no size is refused.

Both name content by the full SHA-256 of its bytes, so a payload has one
address in either: once the evidence store is durable and kept per
conversation, the journal's payloads can move into it with no entry changed.

## Gaps are said, not hidden (CTX-1)

The journal keeps every completed part whether context assembly is on or
not. What it cannot keep is said in the entry: a tool that cuts its own
output before sven gets it attaches the cut to its result
(`sven_vocab::ResultRecord`, carried by `SessionEvent::ResultShown`), and
the `tool_result` keeps it. `shell` shows part of a long output, but the
journal keeps all of it, so its `cut` says only what the disk had no room for
([below](#the-whole-output-of-a-command)); `read_file` attaches the version of the file it read, even when it
shows only part of it (the rest is in that version of the file). A
tool result is never cut on its way to the model: `output` is the tool's
whole output and `shown` what the model was given of it (the same, apart
from the `error: ` frame of a failure, and from the message that takes a
result's place when it is too large for the model's window at all, which says
how large it was and asks for less). A delegated
agent's results are kept as its updates carry them.

## The whole output of a command

A `shell` result that left part of the output out is recorded with everything
the command wrote as `output`, and what the model was shown as `shown`. (A
result that left nothing out is the text and its exit line, once.) No output
has a limit of its own. What the model sees does not depend on any of this.

**One command is one record.** A command that returned its result, also one
that failed or ran out of time, has its output in its `tool_result`. One that
has no result to hold it gets a `command_output` entry when it ends, naming its
call: a command cut off with its turn or by the person (what sven had read of
it), and a background command (`background: true`, whose result only says that
it started), also when `jobs` stopped it or the session ended. What `jobs` and
`task` show of it on the way are results of their own calls. A process that is
killed records nothing of the commands it was running.

**On its way** (`sven_journal::CommandOutputs`), the first 16 KiB wait in
memory; a longer output goes to a file in `spool/`, written by a thread of its
own, at most 4 MiB behind the command. The digest is computed from the file
when the command leaves the thread time. At the end the file is `fsync`ed and
renamed into `payloads/`. Nothing waits for that but the entry and the events
after it on their way to the surface: the model has its result already. Text
is what is kept: bytes that are not UTF-8 become U+FFFD, as everywhere else.

**The disk.** An output stops being kept when the file system of the journal
has less than `journal.min_free_disk_mb` (5120) available. That is asked before
the first byte is spooled, and again after 8 MiB or a second. What is there
stays; the rest is drained and counted, so the command goes on to its end, and
`cut` says `total_bytes`, `kept_bytes` and why. A write the disk refuses does
the same. The person is told once per open journal, with a warning. So a
command that never ends takes the disk down to that room and no further.

A running output holds a lock on its spool file. One that nobody holds was left
by a killed process, and goes when a journal is opened: that conversation's at
once, every other's under the same root in the background. Spools and payloads
have the permissions of the journal beside them, go with the conversation's
directory when it is deleted or pruned, and hold whatever the command printed,
secrets too, as every output in the journal does. A session without a journal
spools nothing.

A long output is never read whole for a view: recall gives it in parts of up
to 64 KB (`JournalReader::part_of`; a part never splits a character), each
saying which bytes of how many it holds and the call that gives the next, to
the end. A card shows `shown`, and an export copies the output from its file
into the document (`sven_session_store::LongOutputs`).

## Recall by id

Recall (SL-SPEC-002 CTX-3 to CTX-5) gives earlier content back by id, as it was kept.
`JournalReader` reads a conversation's journal without taking its lock, so
recall runs beside the writer and after it is gone. `Kept` says what became
of a content: its text as kept, `Removed` (a payload named by an entry is no
longer in the store; payloads are written before the entries that name them,
so only retention or a person removes one), `Damaged` (it no longer matches
its digest) or `Artifact` (kept by the artifact store). `find_digest` finds
the content with a full SHA-256, or the 16-digit prefix an evidence chunk id
`c-<16 hex>` is named by. `select` lists entries by exact filters (`Filter`:
kind, thread, tool, run, step, failures only, after a number); nothing is
ranked and nothing is searched by meaning.

A session with a journal gets the `context` tool's `recall` and `journal`
actions (`sven_tools_ctx::JournalRecall`; the full `context` tool carries
them, and a profile without it, or a session with no built-in tools at all,
gets a `context` tool of the actions that give evidence back). The agent steps
of a harness run given a journal (`HarnessRun::with_journal`) recall from it
too, read only: every step reads the whole conversation the run records into,
so a later step gets an earlier step's output by its id however often either
was compacted. A step that lists its `tools` names `context` to have it. `recall` takes one `id`:

| id | answer |
|---|---|
| `<conversation>#<seq>` | that entry of any thread of the conversation; a tool result with its output as kept |
| a call id | the result of that tool call, or what its command wrote when it has none; a call id two results share is answered with their entry ids |
| `c-<16 hex>` | the evidence store's chunk when the session has it, else the journal content with that digest |
| a SHA-256 | the stored content, or the artifact version published with that digest |

The tool is never run again. A recalled file read says whether the file is
unchanged, changed (`STALE`, with the digest it has now) or gone, comparing
digests through the session's path scope. A cut result says how much its tool
kept and where the rest was. What is not there is an error result that says
why: never captured (no such entry, call or id, or a call with no recorded
result), deleted by retention, damaged, kept by the artifact store, or an
entry of another conversation. `journal` lists matching entries one line
each (id, thread, kind, tool and call, failed, cut, size, the start of the
text), 50 at a time (`limit`, at most 500), with the `after` that lists the
next page; `run` and `step` list one step execution's entries.

Every thread of the conversation is readable: the conversation is the unit of
access. Nothing of another conversation is.

### The recall index

When a session recalls, every compaction ends its notes with an index made
from the messages it replaced (`sven_turn::recall_index`), so the ids are
exact whatever the notes say: each tool call by its call id, its tool and
whether it failed, and how to get any of them back. A later compaction reads
the earlier index back and continues it, so the first call of a long session
is still named after any number of compactions. It lists the first and last
25 failures and the newest 20 other calls, and counts the rest, which
`journal` lists. The compaction prompt also asks the model to copy the ids of
outputs it may need again.

## Kept with a server

A host that runs conversations for a server keeps their journals with it
(the upload is in `docs/guides/remote-control.md`). The crate gives it what
that needs, and nothing of the transport:

- **Answers.** `Journal::answering` names the answer a turn starts as, and
  every entry from there names it in `answer_id`, until the turn ends
  (`TurnComplete`, `Aborted`). `Journal::steering` names the answer of a
  message handed to the running turn: the entries from where the turn takes
  it (`Steered`) name that answer. `record_in_answer` names an answer
  explicitly (what the host did with one input). A thread of its own
  (`on_thread`, a run's) is in no answer.
- **The server's facts.** `Journal::append_facts` appends facts another
  writer decided (a person's message, an approval decided in the browser)
  exactly as written: writer, thread, time and body, no content moved out,
  so the server finds them unchanged. One already there (delivered again)
  is not appended twice. A person's message among them was relayed as input
  too: the session does not record it again (`person_message_relayed`,
  consulted where the controller records a message and where a turn takes a
  steering message), nor its own answer to an approval the server decided
  (`decided_elsewhere`).
- **Raw entries.** `RawEntry` and `read_raw` keep each body as written, so a
  kind this release does not know (the server's own, a later release's)
  goes back to the server unchanged; a typed `Entry` would read it as
  `Unknown`.
- **Adopting.** `Journal::adopt` appends entries the server numbered, as
  they are, only where they continue the numbering: a host reads the
  server's entries before it numbers a conversation and goes on from them.
- **Rebasing.** When the two diverged (the server numbered the
  conversation while the host could not reach it, or will never take one
  entry), `Journal::rebase` makes the server's entries the journal's, with
  their numbers, and renumbers the host's own entries the server lacks after
  them, in order; an entry the server already holds (the same thread, writer
  and body) is not written twice, every `<conversation>#<seq>` reference to
  a moved entry follows it, and one entry can be left out. The file is
  replaced whole, the new one locked before it is moved in, and the old one
  is kept beside it as `journal.<n>.diverged.jsonl`.

## Flags and the diagnostic thread

The journal marks what can show a defect of the system as `diagnostic_flag`
entries (`refs` name the entries they are about): a tool failure that is the
system's (`failure: system` on its `tool_result`), a session error, lost
events, a refused command, a harness run that failed for a system reason
(`SYSTEM_RUN_FAILURES`), a divergence from the server, and the person's
`/report`. A failure that is the task's (a compile error, a non-zero exit) or
an expected permission refusal is not flagged. While the conversation is idle
a fork may analyse the flags into one report (`docs/guides/diagnostics.md`);
its own turns go to the `diagnostics` thread, opened by a `thread_forked`
entry, and flags on that thread are never analysed.

## Views are projections

`chat(entries, thread)` gives the chat of a thread from the entries alone:
messages in order, each tool call with its result, each question with its
answer, and where the history was compacted. A forked thread reads its parent
up to the entry it was forked after, then its own entries; the parent is not
changed by the fork. `shown_entries(entries, thread)` is the entries `chat`
reads: the thread's entries without the conversation entries a later
`version_started` replaced (from its `from_entry` on) or an
`entries_withdrawn` names, as the interaction model folds them. The ATIF
trajectory of a conversation and `Journal::fork`'s count of entries to keep
use it too; a reader of every entry (recall, the raw export) does not.

What every surface draws (messages, runs, what waits for the person, the
actions offered) is the interaction model's projection of the entries and the
live frames: [Interaction model](interaction-model.md).

A thread is an ATIF trajectory too (`sven_session_store::journal_trajectory`):
its messages, reasoning, calls with what the model was shown and the tool's own
output, the person's approvals, each compaction with the notes the model went
on from, the system prompt and tools, and when each step was. It is built by
the function every other export uses. A fork's parent steps are marked as
copied context; the entries a loop run's agents wrote (by a host, while a run
is in progress, naming no answer) are left out, since the run has a trajectory
of its own. What was not recorded is absent, and what should be there and is
not is named as a gap.

## Beside the other records

The journal does not replace the records a session already keeps, yet:

- The ATIF trajectory (`sven-session-store`, and the SDK's
  `atif::persist::journal` capture of a run) is a training-grade capture,
  shaped as steps with per-request decoding facts. It is a different record,
  not a second copy of the conversation's events.
- A saved session's message list (the terminal's trajectory, `sven rc`'s
  `<session id>.json`) is what a session is reseeded from. Every message in it
  is in the journal too, so it can become a projection of the journal; until
  that is done, both are written.
