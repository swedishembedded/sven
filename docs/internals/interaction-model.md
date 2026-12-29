<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements one consistent view of agent work across
terminals, browsers and editors for its clients. If your team needs expertise
in event-sourced agent interfaces then you can procure our services by sending
an email to info@swedishembedded.com.
-->

# Interaction model

`sven-interaction` is the one interpretation of a conversation that every
surface draws ([ADR 0011](../adr/0011-one-interaction-model.md)). A surface
feeds a `Model` the journal entries and the live frames of a conversation,
draws the `Snapshot`, and asks the model what to show and what a person can
do. It derives none of that itself.

## Sources

| `Source` | Entries come from | Used by |
|---|---|---|
| `Record` | the service that keeps the journal; frames only show what is still in flight | a client of a conversation a server keeps |
| `Events` | the frames themselves, through the journal's own fold (`EventFold`) | a session that runs in this process |

`Model::sent` shows a message the person sent from this surface. With
`Events` it is the turn's message; with `Record` it shows at once and the
recorded message of the same answer replaces it.

## Frames and their place

A frame is one session event of the live stream (`Frame`), with three
optional fields that place it:

| Field | Meaning |
|---|---|
| `answer_id` | the answer the event belongs to |
| `part` | the reply of that answer, from 0: one reply per model request, ended by `ReplyFiled` |
| `offset` | for a text or reasoning delta, the position of its first character in that reply's text or reasoning, in Unicode scalar values |

A tool call is placed by its call id. `PartTracker` numbers frames by this
rule; a host stamps frames with it before they leave, and the model applies
it to a frame that arrives unstamped.

## The rules every surface follows

- An entry is applied once, by its sequence number; a repeated delivery
  changes nothing.
- A recorded reply replaces the streamed words of its reply; a later frame of
  a recorded reply, or of an answer that ended (`turn_ended`), changes
  nothing.
- A delta that overlaps words already held adds only what is new; one past
  the end means frames were lost, and the snapshot is marked `stale` until
  the surface reads the entries again (`Model::refreshed`).
- Messages are matched by their answer, never by their text: two equal
  messages of two answers stay two, and a person's message always comes
  before the answer it starts.
- A step execution is named by its run, step, item and attempt, never by the
  step's name alone.
- A lost connection (`Model::connection`) never makes work fail.

The test `tests/delivery.rs` delivers one conversation in five hundred
orders, with repeated batches, and requires the snapshot of an unbroken
delivery each time.

## What the model answers

| Function | Answers |
|---|---|
| `summary` | one short text for a status line or list row, and the state dimension by dimension: working, what waits for the person, the connection, the latest run's lifecycle and conclusion |
| `entities` | the typed objects to show as cards (what waits for the person, the goal, the agent's task list, runs, agents, artifacts), each with a title, a summary, a state word and at most three primary actions |
| `available_actions` | for a selection (the conversation, a message, a tool call, a run, a step execution, an item that waits), every action with whether it is available and, when not, why |
| `work_tree` | the runs with their steps (one row per step and item), the attempts when there were more than one, the gates and uncertain tasks waiting at a step, then the agents; each row with its kind, depth, label, state in words (`needs you` where the person is waited on), progress for a run (`2 of 5 steps done`), detail lines and the selection `available_actions` takes |
| `loop_pane` | the pane of the conversation's loop, none when it holds no plan: the header (name, state `ready`, `running`, `paused`, `blocked`, `completed` or `cancelled`, the step it stands at, one caption, the main control with whether it works), one row for each step (kind, grey line, state, attempt, `stale`, the step's verdict, a for-each's body once, its counts and its listed items, the row's actions), the values (each filled, with its source and the model's "where", or waiting, with who is expected to give it and whether it can still be changed) and the menu. The plan is the last `loop_revision_accepted`'s outline; a step's state comes from its executions and verdict; `stale` marks a completed step that reads from a step that ran again since, and the steps after it |
| `attention_detail` | what an item that waits for the person is, in a line (`approve shell`, `gate approve-plan`), and what the person needs to decide it (ATT-2): the call's capability, the questions, a gate's instructions, subject, deciding role and evidence, or an interrupted task's choices |
| `changed_files` | the files the conversation changed (the `path` of each `edit_file` and `write_file` call that succeeded), first changed first, with the calls that changed each and whether the person marked it reviewed (`reviewed` entry, or `Model::reviewed` from a surface fed events) since its last change; the lines added and removed are the workspace's to say |
| `resolve_destination` | where the composer's text goes: discussion, steering one step execution and attempt, a change of the plan, or, when the selected step ended, the reason and the valid choices |

A tool names typed objects beside its text with `ToolOutput::with_entities`
(`sven_vocab::entity`: kind, id, title, summary, state, a service's label,
fields, actions and a link, each bounded by a constant). The journal keeps
them in the call's `tool_result`, and `entities` shows each as a card
anchored to its message (`anchor`), with Open going to its link. A kind the
model knows (`loop`, `loop_run`, `artifact`, `result`, `repository`,
`code_changes`, `plan`) keeps its kind; any other is a `reference` card with
the label its service gave it, never dropped.

A loop's prompt is a `host` message with an `origin`; the snapshot keeps it
on the message so a surface draws it as a step line, not a bubble of the
person. `Capabilities::conversation_loops` says whether the host takes the
actions of a plan held in the conversation; without it the pane's controls
are offered as unavailable with "Update sven on this computer to run loops
here."

`Capabilities` says what the host and the service carry out; an action they
cannot carry out is offered as unavailable with its reason, for example
"This computer needs a newer version of sven to control a running loop".

## What a message holds

An answer's message holds, in the order they happened: each reply's
reasoning and text, its tool calls with their results, and the notes the
transcript shows besides them: `error` (a recoverable error the session
reported), `compaction` (tokens before and after, strategy, tool round, the
notes the conversation continues from), `todos` (the agent's task list as it
stood then) and `delegated` (work handed to another agent and how it ended).
A note keeps its place: words that arrive later go after it. An `error` that
only a live frame has shown is marked `live` (an error of an answer in
flight); the journal's entry for it clears the mark and adds no second part. A
text that begins with `transient: ` is a failed request that is asked again,
and stays in the part for the surface to keep or drop. Errors and
compactions come from the record as well as from live frames; the task list
and delegated work only from live frames, since the record does not keep
them. The terminal's transcript built from the model equals the one it
builds from events (`crates/tui/src/app/transcript.rs`, IM-10).

### Cards

Three more parts are cards, placed in the answer where they happened:

| Part | Holds | Changes in place |
|---|---|---|
| `approval` | `call_id`, `tool`, `capability`, `state` (`asked`, `approved`, `refused`), `by`, `connector`, `data_sharing` | the decision entry updates the card that asked, wherever it sits; a decision with no question in the record adds a decided card |
| `question` | `id`, `questions`, `link`, `state` (`asked`, `answered`), `answer` | the answer updates the card; a live question frame and its entry make one card, by `id` |
| `goal` | `event` (`set`, `changed`, `cleared`, `met`, `given_up`), the `goal` as it stood (none when cleared), `note` (the change's note, or why it was given up) | never: each change is a card of its own |

`attention` still lists what waits; the card is what the transcript shows. A
loop step's goal (`goal_met` with a run and step) is the step's, not a card.

### Ids and times

An edit, a regenerate or a retry from the terminal is a `version_started` on
the conversation's own thread followed by the new messages, so this model
shows the new version without any other thread being read.

A message the record holds names its first journal entry: `entry` (the
number) and `entry_id` (`<conversation>#<number>`, as `EntryId` spells it),
the ids a surface gives to edit, regenerate or fork from the message. The
snapshot's `conversation` is the conversation of the entries applied; a model
fed from frames alone knows neither. A person's message and an assistant
message each carry the entry that opened them; an answer's message carries its
first entry, not its last.

A tool call carries `started_ms` and `duration_ms`. From the record they are
the times of the call's entry (written when the reply was filed) and of its
result; from live frames they are the `at_ms` a host stamps on a frame
(`Frame::at_ms`), used only where no entry gave a time. A call with no time
has none; the model never guesses one. The call's title is
`description.title`.

### Versions and withdrawn entries

Editing, rerun, retry and removal are entries too ([ADR
0013](../adr/0013-journal-versions.md)), and the model folds them in the order
of their numbers, so every delivery order of the frames gives the same
snapshot.

- `version_started { from_entry, cause }` takes the messages whose first
  entry is `from_entry` or later out of the shown conversation: they are an
  earlier version. The next entry that begins a message begins the new
  version. A message that only a note or the end of a turn shows counts from
  the first entry that showed something of it.
- The message where the versions diverge lists them in `versions`:
  `{ entry, cause, chosen }` for each, oldest first, `entry` the first entry
  of the version, `cause` why it began (`edit`, `regenerate`, `retry`; absent
  for the version the conversation started with), and `chosen` true for the
  one shown, always the latest. A message no version replaced has no
  `versions`. A second edit at the same place adds to the same list; what an
  earlier version held, including its own versions, is not listed.
- `entries_withdrawn { from_entry, to_entry }` takes the messages whose first
  entry is in the range out of the shown conversation. The entries stay in the
  journal.
- A late live frame of a message taken out does not bring it back. A reference
  to another conversation changes nothing.

### What a server adds

A server that keeps the conversation records facts a host does not know ([ADR
0014](../adr/0014-journal-facts-of-a-server.md)), and the model folds them:

| Fact | In the snapshot |
|---|---|
| who wrote a person's message when it is not the owner (`message.by`, an opaque reference the server resolves) | `Message.author` |
| the names of the attached files and what the message names (`files`, `mentions`) | `Message.files`, `Message.mentions` |
| the mode when an answer began (`settings_changed`) | `Message.mode` of an assistant message |
| the connected service of a call, and the model that would get the person's data with what was allowed (`approval_details`) | `connector` and `data_sharing` of the approval card; a later entry replaces the fields it names |
| a move between places (`conversation_moved`) | a message of the role `note` with the part `moved` (`from`, `to`, `initiator`, `goal_cleared`, `at_ms`), never part of an answer |
| how full the context window was after a turn (`turn_ended.context`) | `Snapshot.context` (`used`, `window`), also from the requests of a session that runs in this process |

### Not recorded

The model shows only what the journal and the frames carry. Not recorded, so
not shown: a choice of another version than the latest, the usage of a message
from the record (usage comes from live frames only), the amount a person was
charged (money stays with the server that keeps the ledger), and the
breakdown of where a request's tokens went (a live frame carries it).

## Fixtures

`crates/interaction/fixtures/` holds one JSON file per case: a record
(entries, frames, the person's own messages, connection changes) and what
every surface must show for it. `tests/fixtures.rs` runs them natively and
also delivers every entry a second time; other clients run the same files
through the WebAssembly build: the package of `packages/loop` exposes the
model as `Conversation`, and `make test/loop` runs every fixture through it.
