# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

What is versioned: the `sven` command line (subcommands, flags, exit codes and headless output), the configuration files and their keys, the public API of the `sven-sdk` crate (including the types it re-exports), and the formats sven writes to disk and reads back (conversations, trajectories, saved agent state, memory databases). A change that removes or renames any of them, makes a stricter reading of an existing one, or adds a field to a public struct a host builds by hand is marked **BREAKING** and bumps the major version; a new capability bumps the minor version.

## [Unreleased]

### Security

- zbus 5.19.2 and zvariant 5.15.2: a message on D-Bus could cut sven off from it, use up its memory or end it (RUSTSEC-2026-0740,
  RUSTSEC-2026-0741). sven uses D-Bus to read keys from the keyring of a Linux desktop.
- **remote**, **sdk**, **bootstrap**: a hosted session's loops run no programs. A session whose tools leave out the
  shell (`ToolsConfig::runs_programs`) gets no command runner for a plan's command steps and checks or for a goal's
  check, and a hosted host no longer announces `loops`, `conversation-loops` or `loop-retry` and refuses a loop
  command with what to do. `HostOffers` gains `without_loops`.
- **remote**, **sdk**, **bootstrap**: a hosted session's loops run no programs. A session whose tools leave out the
  shell (`ToolsConfig::runs_programs`) gets no command runner for a plan's command steps and checks or for a goal's
  check, and a hosted host no longer announces `loops`, `conversation-loops` or `loop-retry` and refuses a loop
  command with what to do. `HostOffers` gains `without_loops`.

### Added

- **journal**, **control**, **interaction**: the journal records what a server decides about a conversation, all additive
  ([ADR 0014](docs/adr/0014-journal-facts-of-a-server.md)): a message's `by` (an opaque reference to its writer when it
  is not the owner), `files` (attached file names) and `mentions`; `approval_details` (the connected service of a call
  and the model that would get the person's data); `conversation_moved`; and `context` (`used`, `window`) on
  `turn_ended`, which the writer fills from the requests' token counts. Offered by the host capability `journal-facts`.
  The interaction model folds them into `Message.author`, `files`, `mentions` and `mode` (the mode in force when an
  answer began), the approval card's `connector` and `data_sharing`, the `moved` note and `Snapshot.context`, with
  shared fixtures run natively and through the package.
- **journal**, **control**: the journal records editing, rerun, retry and removal of messages with two append-only entry
  kinds, `version_started` (`from_entry`, `cause`: `edit`, `regenerate` or `retry`) and `entries_withdrawn`
  (`from_entry`, `to_entry`), offered by the host capability `journal-versions`
  ([ADR 0013](docs/adr/0013-journal-versions.md)). A journal refuses an entry that names an entry of another
  conversation, one that is not before it, or a range that runs backwards. A reader that does not know them skips them.
- **frontend**: an edit, a rerun or a regeneration of a message that forks the journal's thread now starts the new thread
  with a `version_started` entry naming the entry it replaces and why (`edit` or `regenerate`), so a reader of the
  journal alone sees what the new version replaced.
- **interaction**: the model folds `version_started` and `entries_withdrawn`: the shown conversation is the latest
  version, the message where versions diverge lists them (`Message.versions`: `entry`, `cause`, `chosen`), and a
  withdrawn range is not shown. All additive; `packages/loop` types follow, with shared fixtures for edit, regenerate,
  retry and withdrawal.
- **interaction**: a message names the journal entry that recorded it (`Message.entry_id`, `<conversation>#<seq>`, and
  `Snapshot.conversation`), and a tool call carries `started_ms` and `duration_ms`, from its entries or from the new
  optional `Frame.at_ms` a host stamps on live frames. All additive; `packages/loop` types follow.
- **interaction**: an error a live frame reports shows at once as an `error` part marked `live`, and the journal's entry
  for it clears the mark without adding a second part.
- **interaction**: approvals, questions and goal changes are `approval`, `question` and `goal` parts of the answer
  where they happened. A decision or an answer updates the card that asked, by call id or question id, and a live
  question frame and its entry make one card. All additive.
- **tui**, **remote**: `/new --on [place]` starts a conversation that every surface shows, in a place you choose
  (SL-SPEC-004 TUI-27). `here` is this computer: a new session recorded on the server from its first entry. Any other
  place is one the server lists for your account: the conversation is made there and the terminal attaches to it, as
  to one opened from the library. `/new --on` alone lists the places. Signed out, it says to run `sven auth login`.
  `RemoteClient::person_places` and `start_person_conversation` are the calls behind it; a server that does not
  serve them answers 404 and the command says to update it.

### Changed

- **At its first start in a terminal, sven asks if it shall ask before each command and change**, and keeps the answer as
  `agent.approval` in your configuration. An installation from before is asked one time after the update. Nobody is asked with
  `--approval` or the setting, in a run without a person, or in an environment that a host was provisioned for; such a run works as
  before (`auto`). A script that starts the interactive terminal gives `--approval`. New guide: *Use sven safely*.
- A turn whose named model cannot be set up fails with an error that names the model. It ran on the session's default
  model, with a line in the log only, so a subagent's work could go to a provider that nobody chose for it.
- A search of the tool `tools` that finds no tool says that it finds tools and not information, and names the tools of
  connected servers that the model has already. Models asked it what a connected knowledge service holds, read "no tool
  matches" and gave up. Its description says the same.
- **remote**: what a person types in a terminal of a host is echoed without a wait of the host's own: output after a pause goes
  out at once, and an upload with terminal output or the answer to a read of the folder no longer waits up to 150 ms for company.
- **tui**: switching conversation no longer reads the session store on the drawing task. The conversation shows at
  once with a "Loading conversation..." chat while a worker reads it; keys keep working, a message sent meanwhile is
  queued and goes when the conversation arrives, and with fast switches only the last one's answer is shown.
- **remote**: what a person types in a terminal of a host is echoed without a wait of the host's own: output after a pause goes
  out at once, and an upload with terminal output or the answer to a read of the folder no longer waits up to 150 ms for company.

### Fixed

- A run that was killed between the start of a tool call and the write of the model's reply keeps that call in the conversation, as
  one that may have taken effect. The person was told of it, and the model was not.
- A tool call whose arguments are one whole JSON object followed by closing marks (`}`, `]`, `"`, `</tool_call>`), or an
  object written as a JSON string, runs. It was refused as no JSON, and a model that made the slip often made it again.
  What can be read in two ways is refused as before, and the record of the reply keeps the text as it arrived: what
  reads it (the providers, a replay, the trajectory, the list of changed files) reads it as the run did.
- **remote**: a pause of a loop takes effect while its turn waits for the person (an approval or a question): that turn
  ends as the person's stop ends it, its question withdrawn, and the run rests Paused; a resume asks again. It waited
  for the turn to end, which only the person could do. A pause of a paused run says so.
- **sdk**: a step whose turn a stop or a pause ended opens no empty thread in the conversation's journal.
- **remote**, **harness-runtime**: the loop tool's `control start` in a person's turn says to end the turn and not to do
  the first step yet, since the loop's first prompt comes by itself as a turn of its own; a `report` or `fill` outside a
  loop prompt says the same. An agent did the first step at once and its report was refused.

- **frontend**, **journal**: an edit, regenerate or retry in the terminal no longer forks the journal's thread. It
  writes `version_started` on the conversation's thread and goes on there, so every other view of the conversation
  (a server's reader, another terminal, an editor) shows the new version and what follows. `shown_entries` applies
  `version_started` and `entries_withdrawn` for readers that rebuild a conversation; the chat, the ATIF trajectory and
  the entries a fork keeps use it.

## [12.0.0] - 2026-12-29

### Fixed

- **web_fetch**: a web page can no longer put terminal control sequences on the screen through the address of a link:
  html2text 0.17.5 escapes them (RUSTSEC-2026-0736).
- **remote**: a shared terminal session waits before it opens the server's command stream again. It opened it at once, so a
  server or proxy that ends every stream at once was asked hundreds of times a second, and the terminal stayed empty.
- **sdk**: the turns of a step whose agent has a context of its own (a for-each item's body, an agent, predict or
  delegate step) are journaled on that step execution's own thread even when the host relays them after the next
  step started. On a loaded machine an item's last reply could be filed on the next item's thread; the journal now
  reads the kernel session's events itself and files each before the trace moves to the next step.
- **sdk**: a harness run that waits for a person (an uncertain task, a person gate) no longer waits for ever when
  the person's answer, and the rest of the run, are dispatched before the run's driver reads the capture taken while
  it waited. The driver rested on that out-of-date capture and asked for no capture again; it now rests only while
  the newest dispatch still waits for a person.
- **executors**, **hsm**: the tools that the calls of one reply load (the discovery tool's `tools load`) are offered in
  the order of the calls, not the order the calls finished, so the tool list and its cached prefix no longer depend on
  scheduling. `Event::ToolsActivated` carries the call's position (`order`, default `0` for older recordings and
  snapshots); tools offered in an earlier request never move, and a call that waits holds back no other call's result.
- A session that starts without waiting for its tool servers (tools disclosed on request, as every hosted session) is
  told the guidance of each server that answers after its system prompt was built: once, on the newest message of the
  next request, and kept there in every later request, so the prompt's prefix stays as it was for the cache
  (`sven_turn::LateGuidance`). Before, a server that answered late was never described to the model. A prompt that leaves
  the servers' guidance out on purpose gets none of it late either.
- **frontend**, **bootstrap**: the terminal's session now has the settle barrier of its tool servers when tools are
  disclosed on request (it was given none), so the discovery tool waits for the servers and the tools a late server's
  guidance names are loaded. The barrier settles once in the background in every session, so those tools join when the
  servers answer, not only when the model asks for a tool. The background task ends with its session. A tool that joins
  after the first request is offered after every tool already offered, so the cached prefix of the tool list stays.

### Changed

- **tui**, **frontend**: the terminal draws its first frame and takes keys before its session is built. The model, the
  tool servers and the project's context load in the background; the status bar says "Starting" while they load, and a
  message sent meanwhile waits and goes to the agent once. With tools listed in full the session waits up to 20 seconds
  for the tool servers before its first request, as a headless run does; a server that did not answer is named in a
  toast. The project scan and the journal open run on blocking workers. The slash menu's commands of the servers'
  prompts are read again when a server's tools change.
- **Dependencies**: libraries with a security advisory are at versions without it: rusqlite 0.44 (SQLite itself is newer
  with it), quick-xml 0.43, lru 0.19 and zbus 5.19.1.

### Fixed

- **remote**: a hosted session that opened without waiting for its tool servers has the move offer's tools offered in
  full once the servers answered and serve them. The system prompt is fixed at the build, so it still says nothing of
  the offer in that case; the tools are found with the discovery tool until then.
- **bootstrap**: with tools disclosed on request, a call of a tool that the tool servers have not loaded yet waits for
  them, as the discovery tool does, and then runs. A name that no server offers is refused as unknown, as before. A
  built-in tool never waits.

### Added

- **journal**, **interaction**, **remote**, **sdk**: a nested thread of a conversation is opened by a `thread_opened` entry
  (`what: agent | step`, `parent`, `opened_by`, and for a step `run`, `step`, `item`, `attempt`). A step with a context of
  its own (`agent`, `predict`, `delegate`) takes its turns on `step-<run>-<step>[-<item>]`; the interaction model lists
  every nested thread (`Snapshot.threads`, with its state) and opens one as a model of its own. `sven rc export` and
  `sven chats export` write a directory for each, and no `runs/<run>/trajectory.json` for a run whose steps used them.
  **BREAKING**: a subagent's thread (`agent-<handle>`) opens with `thread_opened` where it opened with `thread_forked`;
  a reader that knows only `thread_forked` finds the thread without its opening entry (it still reads its entries).
- **control**, **remote**, **acp**: a client lists the account's conversations by archive state and archives one
  (`RemoteClient::search_conversations(cursor, q, view)`, `archive_conversation(id, bool)`; ACP `session/list` with
  `_meta["sven.archive"]` of `active`, `all` or `archived`, `archived` in `_meta["sven.conversation"]`, and the requests
  `sven/conversation/archive` and `sven/conversation/unarchive`). The loop guide, "Loops in a conversation", now covers the
  terminal's work view and keys, "Stop here", saving, Copy as YAML, nested threads and archived chats.
- **terminal**: every conversation holds its conversation's loop on a host of its own, the one a connected computer
  has (`sven_remote::host::open_local`, seam `sven_frontend::loop_hosting`), on the local journal and with no account.
  The work view draws the loop pane the interaction model gives (header, values, steps, actions), opens beside the chat
  one time when a plan becomes ready (`tui.loops.open: auto | never`, default `auto`), and takes play and pause, Try
  again, Mark done, Skip, run again, Leave it, Stop here, copy as YAML, save and save as template, and Make generic.
  The status line has a loop segment and the palette "Play the loop" and "Pause the loop". The library lists "Chats"
  (archived ones left out), "All chats" and "Archived", and `a` archives or unarchives a conversation of the server
  (SL-SPEC-014 TRM-1 to TRM-4, TRM-8, TRM-10, ARC-3).
- **control**, **remote**, **acp**, **harness-runtime**, **interaction**, **machines**: a person can stop the step of a
  conversation loop that runs ("Stop here"). A client of a host that says `conversation-loops` sends `stop_step {step}`
  (against the run, one effect per request id, also over ACP `sven/loop/command`): the turn in flight ends and the step
  rests Blocked with the reason "stopped by you", and Try again, Mark done and Skip decide as for any Blocked step. It
  is not a pause. A stop is refused when the step is not taking a turn of the conversation. The loop pane's Running
  and Repairing rows offer the new action `stop_step`; the engine takes the signal `harness.loop.stop`; a turn that a
  loop prompt started is refused it (`stop`, `stop_step` of the `loop` tool). `formal/tla/LoopDriver.tla` models it
  (`LoopDriverStopPauses.cfg` shows the counterexample of taking it for a pause).

- **control**, **remote**, **acp**, **bootstrap**, **interaction**: a client of a host that says `conversation-loops` can
  leave a stale step as it is (`keep_stale {step}`): the host records it as the accepted command's `result`
  (`{"kept_stale": step}`) and the loop pane stops showing the stale mark until a step that step reads runs again.
  A plan saved as a loop (the `loop` tool's `save`, the wire's `save`) is that loop from then on: the pane's `source`
  names it and `differs_from_source` says when an edit made it differ (new journal field `source_digest` on
  `loop_revision_accepted`; the menu has `save_new`). The loop pane also carries the states Checking and Repairing,
  the time a step took, who last changed it, its whole prompt and `done` text, its checks with their verdicts, its
  attempts, "sven is writing the plan" while the model builds it in the turn in flight, and a loading state
  (`Conversation.loading`). The loop package gains `templateOf`, the check a service runs before it saves a template.
- **control**, **remote**, **acp**, **bootstrap**: a client of a host that says `conversation-loops` saves the held plan
  (`save {name?, as_new, template, keep_literals?}`, the `loop` tool's checks, one code path) and lists the saved loops
  and templates (`library {query?}`: names, descriptions and inputs, never conversation data), on the wire and in ACP
  `sven/loop/command`; the answer is the accepted outcome's new `result`. ACP's `initialize` lists
  `conversation-loops` in `_meta["sven.capabilities"]`. `LoopLibrary` gains `list`.
- **interaction**: the conversation snapshot carries what a client needs to draw a transcript from the model alone
  (SL-SPEC-004 IM-9, IM-10): `Message.media` (what came with a message, each with its media type when its content names
  it), `Message.usage` (tokens and cost of the answer's requests, summed from the live usage events),
  `ToolCall.description` (action, title, category and intent, the words the terminal shows, now one function,
  `sven_interaction::describe`, which the host also uses) and `ToolCall.media` (the pictures a result returned). All are
  additive and absent when empty; the wasm package's types and the shared fixtures cover them.
- **acp**: `sven/conversation/steer` steers any running turn of a conversation the client has open, whichever surface
  started it (it refused all but the turn the client itself started), takes an optional `requestId` so a retry steers
  once, and answers it. `docs/reference/acp.md` lists the `resolve` loop command.
- **control**, **remote**: a server that hands the host a conversation can state the language of its replies
  (`new_session`'s `reply_language`, a BCP 47 tag such as `sv`). The host adds one fixed instruction in English to the
  system prompt of that conversation, for the whole of it (a restart, a resume or a move keeps it), hosted and on a
  person's computer alike, with the built-in prompt and project context kept. The language name comes from a fixed
  table (`sv`: Swedish); an unknown, malformed or English tag adds nothing and no text of the request reaches the
  prompt. The host says `reply-language` among its capabilities.
- A session the terminal records takes messages, decisions on tool calls and answers to the agent's questions from
  the web app and other surfaces: the recorder hands them to the terminal (`sven_remote::recorder::Elsewhere`), which
  puts a message in the session's input box (named "Name wrote: text" for a co-writer) for the person at the terminal
  to send, since only a turn started at the terminal has its permissions, and answers the approval or question a
  decision or answer names. The control command `send_input` takes an optional `author`. An approval question
  of the agent now has the id `approval:<approval id>`, as the journal names it (SL-SPEC-004 TUI-28).
- Loop command `retry`: a new attempt of a step with the history kept, made against the run, step and attempt (and
  `item` of a repeated step). The host takes it only when that attempt is the step's latest and has ended or rests
  Blocked, and the run has not ended; a stale attempt, a step still running, an ended run and a step with an outside
  effect are refused with the reason and the refusal is journaled. A host says `loop-retry` among its capabilities when
  it takes it (SL-SPEC-004 section 7.5, ACT-1).
- The chat's transcript, each box of a long tool result and its input box are text areas of the window system, as
  every other view's text is, so selecting by dragging, by double and triple click, and by keys (`v`, `V` and the
  motions in the vim profile, `Shift` with the arrows in the cua profile) works in the chat as it does in any pane. A
  box is a hole in the transcript: a copy of the transcript never holds a box's rules, scrollbar or lines, and a
  selection that begins in a box stays in it and scrolls it (SL-SPEC-012 TXT-1, TXT-3, SLC-1 to SLC-5, VIS-1, VIS-2).
  In the chat a double or triple click now selects without also expanding or collapsing the entry.
- Copying text that the terminal wrapped joins the rows: a long line of the transcript, of a markdown paragraph or of the
  input box is copied as one line, with a line feed only where the text has one (SL-SPEC-012 TXT-2).
- **remote**: a conversation of the server is read from its journal (`sven_remote::journal_follow`): the person's
  journal stream of entries and live frames, stored texts read back, folded by the interaction model. `sven rc attach
  [--tui]`, `sven rc show`, the terminal's library and the host front's history (`_sven/history`) read it
  (SL-SPEC-004 DOC-1). `RemoteClient::person_journal_stream`; `Body::inline_stored` in the journal.
- The terminal's attachment picker lists what the signed-in server offers for what is typed (knowledge, files,
  conversations: the server's `choices` at the `attach_url` its discovery document names), asked again for each
  character, the newest answer only shown; signed out, it says what a sign-in adds. A chosen item is a pill;
  `Backspace` at the start of the input takes it off. When the message is sent, each item's content is read into
  `sven/pastes/attached/` and the message names the item and the file, never the content; an item that cannot be read
  stops the send with the reason and keeps the draft and the pills (SL-SPEC-012 ATT-2 to ATT-5). The key is never sent
  past the server's own origin.
- Signed in, the library lists the account's conversations on the server beside the saved ones; opening one attaches
  the terminal to it, as `sven rc attach --tui` does, which now opens it the same way. The terminal keeps no file of a
  server's conversation and refuses to rename, label, fork or delete it (SL-SPEC-004 TUI-26). The first session takes
  a loaded trajectory's own id in the session list too, so the window state names the conversation by the id it is
  saved under. A pane of the last layout that showed a conversation of the server shows it again, found by reading the
  account's list; nothing is attached until its pane is in use (SL-SPEC-012 RST-11).
- A split of the chat is a second view of the same conversation with its own scroll and highlight, as vim shows one
  buffer in two windows: the pane in focus holds the input box, another draws the transcript where it was left and
  takes the wheel alone, and focus back on a pane finds it where it was (SL-SPEC-012 WIN-6).
- **loop package**: `Conversation.callsOf(selection)` gives the tool calls a selection stands for (a call, a step
  execution's, a run's), as the terminal joins a selection to its calls (SL-SPEC-012 SEL-3).
- **acp**: the host front answers `sven/attach/choices` and `sven/attach/content`, the same reads for an editor's input,
  and lists them in `_meta["sven.extensions"]`.

- A loop can drive the conversation it is made in. `context: conversation | own` on `agent` and on a task says where a
  message step's turns are taken, and `done` on a task says what is true when it is done; a document without them
  compiles to the plan and digest it had. A step is decided by its checks, or by the agent's `loop report` (a verdict
  in a fixed form, asked again at most two times, then Blocked); a required field with no value earns one fill turn.
  A run that cannot go on rests **Blocked** (try again, mark done, skip) instead of failing, and **Paused** by a
  person, and both survive a restart. A step run again keeps the earlier attempt and marks the steps that read its
  results stale. The built-in `loops` skill, the `/loop` command and the templates `each-item` and `plan-build-check`
  teach and start it. Guide: "Loops in a conversation"; reference: `harnesses.md` and the `loop` tool in `tools.md`.
- The `loop` tool has eight actions (`find`, `read`, `write`, `edit`, `fill`, `report`, `control`, `save`) on the conversation's own loop, replacing `search`, `inspect`, `define` and `run`, and is in every session. A plan is written as a compact document and changed by step name; a step that started, a protected step and a check are kept as the person left them; each refusal names the argument and the fix. Each loop prompt starts with a header that says where the loop is, a person's turn carries a bounded loop block, and `save` keeps a plan as a saved loop or a template. A built-in skill `loops`, the command `/loop` and the templates `each-item` and `plan-build-check` come with sven.
- Loop commands `open`, `start` with no revision, `fill`, `rerun` and `close` for a host that says `conversation-loops`, over the remote-control wire and ACP; `rerun` carries on from the run that rests and marks the steps that read its results stale. `loop_yaml` copies a loop as one document that `sven harness compile` accepts.
- A served model has two more facts, read from the server's model list where it gives them and stated by a driver:
  strict tool schemas and structured output (`schema`, `json`, `none`), each kept apart from "not reported". A tool that
  asks (`ToolSchema::strict`) is sent with `strict: true` only for a model whose fact is yes and a schema in the strict
  subset; a schema request is sent as `json_schema` with `strict: true`, a JSON object, no format, or `json_schema`
  without `strict` as before, by the fact. A 400 that names `strict` on a tool is asked again once without it and
  remembered, as for `response_format`. `model.strict_tools` and `model.structured_output` (also per model) state
  either fact; the `brain` driver no longer special-cases the response format in its request code.
- A prompt of a loop that drives a conversation is a host message with an `origin`, and the turn it starts refuses
  the person-only tools and the calls of the loop tool that start, resume, cancel, close, unblock, run again or save a
  loop. Journal entries `loop_filled` and `loop_verdict`, the outcome `skipped`, the added fields of
  `loop_revision_accepted`, and the interaction model's `loop_pane`.

- `context` action=recall takes `offset`: an output longer than 64 KB, which could not be read at all above 1 MiB and
  gave only its first part for a background command, comes in parts that say "bytes a-b of N" and the exact call for the
  next, to the end. A part never splits a character.
- A tool result that cannot fit the model's context window at all (more than half of the input budget) is not sent
  and does not end the run: the model is told how large it is, how much there is room for, that none of it is shown and
  to ask for less (a page, a filter, a narrower query, or a file and `grep`). The journal keeps the whole result. With
  no window known, results are given whole.
- sven comes with built-in commands, skills and agents, carried in the binary: `/sven:review`, `/sven:plan`,
  `/sven:explore`, `/sven:explain-build-log`, `/sven:zephyr/build`, `/sven:zephyr/test` and `/sven:cra-evidence`, the
  skills `review`, `plan`, `explore`, `zephyr` (with its parts) and `cra`, and the agents `reviewer`, `explorer`,
  `planner`, `implementer`, `test-engineer`, `build-specialist`, `researcher`, `evaluator`, `zephyr-engineer` and
  `cra-analyst`. A fresh installation with no home directory and no network offers them. `skills.builtin: false` (new)
  leaves them out.
- Every command has a namespace, shown as you type: `project:`, `home:`, `sven:`, or the server of an MCP prompt. A
  project command overrides one of the same name from a wider scope; the others stay reachable by their full name.
- A command that cannot run in a session is listed greyed with the reason and what would make it run ("Move this
  conversation to a cloud environment", "Install west"), and says so when it is run.
- MCP prompts are in the command menu and the palette (`Ctrl+P`); they were only dispatched before.
- `sven commands list`, `sven skills list` and `sven catalog list|inspect|doctor`, with `--json` and
  `--target local|hosted`: what is active, and everything with the reason for each entry that cannot run.
- A command file can refer to the skills, agents and loops it needs (`sven.references`, by name or by description),
  declare typed `arguments` and an `outcome`; sven finds the references before the turn and tells the agent.
- A skill, an agent or a command can declare `sven.needs`: kinds of effect, tools, programs, environment variables,
  connector tools and model features. A session that cannot meet them does not offer the entry.
- The `loop` tool: the agent finds a loop by what it is for, reads its inputs and tasks, writes one of its own (refused
  unless it compiles) and runs one through the harness engine, read-only when the session cannot write; the result names
  how it ended and its trail of steps. Loops are found in `loops/<name>/harness.yaml` of every configuration directory.
- The `task` tool's `define`: the agent defines a role for the session (instructions, read-only, model, skills) and
  starts it by name; a role's skills are named for the child to load first.
- A loop package's own skills are held in memory for its run: its agents load them, a chat session in the same workspace
  does not see them, and a package skill wins over a workspace skill of the same name inside the run. Before, a remote host
  copied them into the workspace's `.agents/skills`, and a local `sven harness run` did not offer them at all.
- `sven skills pull <path>` copies a skill the signed-in service serves into `~/.agents/skills`, where it wins on this
  computer; `sven skills publish <path>` makes a skill of yours your own skill on the service. `sven catalog menu` prints
  the command menu as the clients draw it.
- The remote host's catalog: `ListCatalog` pages its commands with namespace, readiness, reason and move;
  `CatalogChanged` says a newer one exists; `SendInput.invoke` starts a selected command at the revision the person saw,
  answered with `Invoked` (host capabilities `catalog`, `invoke`).
- A connected sven older than the service's `min_sven` refuses to connect and says which sven to install (the platform's
  `platform_sven`, never a newer one).
- `propose_instinct` of the memory tool: a narrow habit with its trigger, scope, sources and counterexamples, kept as a
  candidate until verified evidence shows it helped.
- The inbox of proposed instincts: `sven catalog inbox` lists them and `--reject <id>` removes one; the remote host answers
  `ListInbox` and `RejectInstinct` with `Inbox` (host capability `inbox`), so a server can show the same inbox.
- `sven catalog inbox --share <id>` keeps an instinct in your knowledge on the signed-in service (again: its next revision),
  `--organisation` proposes it to your organisation, and `--revoke <id>` has the service forget it.
- `@swedishembedded/sven-loop`: `rankCommands`, `resolveCatalog`, `catalogMenu` and `parseSkill`.
- A session keeps only the skills its tools can run: a hosted session no longer lists a skill that needs a shell.
- Agents are found in the system directories too (`/usr/share/sven/agents`, `/usr/local/share/sven/agents`), and so are
  commands (`.../commands`); `sven catalog doctor` names every definition that discovery refused and why.

### Removed

- **BREAKING**: the account's "require terminal recording": sven no longer reads the server's `record_terminal_sessions`
  answer, `--local` is no longer refused for it, and `WhoAmI::recording_required` is gone. Nothing a server says makes
  sven share a conversation (SL-SPEC-014 LOC-3).
- **BREAKING**: the shared conversation document: the crate `sven-session-sync`, sven-wasm's `ConversationDoc` and
  `RemoteClient::sync_conversation` (SL-SPEC-004 REL-4). A server that keeps no document is read through its journal.
- **BREAKING**: the live loop document: the crate `sven-loop-doc` (a harness bundle as a Yjs document), the
  `LoopDoc` class of `sven-loop-wasm`, `LoopDocument` and the `loop_document` entry of `versions()` in the npm package
  `@swedishembedded/sven-loop`, which no longer has `yjs` as a peer dependency. The record of a loop is its revisions
  and the journal. An edit is a list of edit operations (`applyEdits`) made against a revision digest; one made on an
  older revision is refused as stale with the current digest, and the client applies it again (SL-SPEC-014 REC-3).

### Changed

- **BREAKING**: a sven older than this release cannot read the conversations of a server that no longer keeps the shared
  document: `sven rc attach`, `sven rc show`, the terminal's library and a host front's history read the journal
  (`sven_remote::journal_follow`) from this release, and an older sven is told to update. Set the service's `min_sven` to
  this release.
- **BREAKING**: the npm package `@swedishembedded/sven-loop` no longer exports `LoopDocument` (see Removed) and its
  `versions()` has no `loop_document` entry; a program that imported either stops at its import.
- **BREAKING**: every conversation the command line starts is local, interactive ones included, signed in or not. It
  goes to the server only when you ask: `--share` (now also for an interactive start), `/share`, `sven share`, or the
  key `tui.record: true`, which is off by default (it was on, so a signed-in terminal recorded every session). `--local`
  is accepted and does nothing. The status line says `local` or `shared` from the start (`recorded` is gone), and
  `--share` without a sign-in is refused before anything starts (SL-SPEC-014 LOC-1 to LOC-3).
- **remote**: `sven rc` attaches its environment without waiting for local work: the prune of unused sessions runs
  beside the rest of the start, and the list of slash commands is read on a worker and sent when it is ready. A
  conversation's session opens on a worker task when the host learns of the conversation (`new_session`, a model
  choice, or its first command), not at its first message. The first message waits for that opening and never starts a
  second one. A conversation whose opening failed answers its first message with the reason, and a later message opens
  it again. The project scan of an opening (`git`, knowledge) runs where it blocks no task of the runtime.
- **bootstrap**, **mcp-client**: the tool servers load in parallel, each within the same bound (`MCP_TOOLS_WAIT_MS`,
  counted from the start of the connection). A session that discloses its tools on request (`tools.disclosure.mode:
  deferred`) starts its first turn at once: the discovery tool (`tools`) waits until every server answered or the bound
  passed, then answers from the tools there are at that time, and a required server that failed makes that call fail
  with the reason. A session that lists its tools in full still waits before its first turn. The discovery tool's
  description no longer lists the tools of tool servers (it names the built-in tools that are not loaded, and says
  that server tools are found with `search` or `list`), so it is the same before and after the servers load. The
  model is probed while the servers connect, not before them. `tools.preload` names that belong to a tool server are
  preloaded when the servers have answered. `McpManager::wait_until_settled` is the bounded wait;
  `ToolRegistry::add_preload` adds names to a running session's preload.

- The loop package's message destinations are the running step and the discussion. `change_loop` and its label are gone from
  `MESSAGE_DESTINATIONS`, `MessageDestinationValue` and the `MessageDestination` component: a change of the plan is an
  edit, never a destination of a message.
- A call by the name a connected server gives its own tool runs as that tool: `notes__search` as
  `connectors-notes__search`, when no other server has a tool of that name (then both names are given and none runs). It
  was refused with the right name, which cost a step for each call that a server's guidance led to. The gate, the
  approval, the audit and every surface see the real tool, and the result says under which name it ran. A name in
  `tools.disabled` is never resolved. `Tool::served_name` (new, with a default) is what a tool's server calls it.
- The tools that a connected server's guidance names by the server's own names for them are in a deferred session's tool
  list from the first request, at most 8 for each server, in the order the guidance names them. They were one search or
  load away from the instruction to use them. `tools.disabled` takes one out.
- A call to a tool that is not loaded no longer costs a step to load it. It runs when its arguments fit the tool's schema
  and the tool's server marks it `readOnlyHint: true` or `destructiveHint: false`; any other is answered with the tool's
  definition (at most 8,000 characters of it) instead of the advice to load it. Either way the tool is loaded from the
  next step. The mark decides only that: the gate judges the call first, by the tool's own name and capability, and does
  not know the mark. Built-in tools carry none, so they are always shown first. `Tool::marked_harmless` (new, with a
  default) carries the mark.
- A call to a name that is no tool is answered about the name, not about its arguments, when those cannot be read either.
- A connected server's tool description reaches the model whole, where it was cut at 500 characters (half a sentence, and
  the server's own guidance on when to use the tool and how to read on lost). `tools` action=help shows it whole too; the
  one-line summary in the index of tools not loaded is unchanged. A server is not trusted, so one bound stays, at 10,000
  characters, and a longer description ends with a note of how many characters are missing. A session that offers its
  servers' tools without deferring them carries each description in every request: up to some 2,500 tokens a tool in the
  worst case, and the whole text of every description instead of its first 500 characters. With deferred disclosure (the
  default) the model pays for it only for the tools it loads. The tool footprint test counts the built-in tools only.
- `shell` says in its description and in the footer of a shortened result that the whole output is kept under the buffer
  handle, how to read or search it, and that long commands should be piped through `grep`, `head` or `tail`, or
  redirected to a file.
- No tool shortens an answer without saying so and how to get the rest. A page is bigger when the model asks for it:
  `read_file` gives up to 64 KB (and a line longer than a page whole, where it gave an empty page), `find_file` a reply of
  up to 64 KB (default 100 results, where it gave 4000 characters), and each says the exact call that gives more.
  `web_fetch` takes `offset` (a byte; a part never splits a character) and ends a part with the call for the next; `http_request`, `grep`, `buf_grep`,
  `context_grep` and `search_knowledge` say how many matches or documents they left out and how to see them; a
  delegated agent's report reaches the parent whole; a sub-query input over `sub_query_max_chars` is refused with an
  error, where it was cut silently; a skill lists up to 200 bundled files and says how many more there are.
- **BREAKING:** a tool's result reaches the model whole. sven cut every result to `agent.tool_result_token_cap` tokens
  (default 4000) by the shape of the tool's output, which dropped facts a tool had reported as complete: the tail of an
  answer from a connected MCP server, the second half of a `read_file` page. That second cut is gone, with the public API
  that served it: `sven_turn::smart_truncate`, `sven_sdk::tool::OutputCategory` and `Tool::output_category`, which every
  `Tool` implementation may delete. The key `tool_result_token_cap` is still accepted and reported at start-up as
  ignored. A recording made by an older sven that holds a cut result cannot be forked: `Engine::fork` refuses it with the
  new `ForkError::RecordedCut`, which says why, instead of an unexplained `ResultMismatch`.
- The system prompt says that the tool `t` of the connected server `s` is `s-t`, and a call by the server's own name is
  answered with the name to call. A model that followed a server's guidance word by word was told only that the tool is
  not enabled.
- With 41 to 120 tools to load, the description of `tools` names them all. It said only how many there are, so one MCP
  tool more than 40 hid every name, and a model that had learned to load a tool by its name no longer could.
- The terminal's views (work, attention, changes, library, viewer, inspector) are objects behind one view contract
  (SL-SPEC-012 W1). The library and the changes view read the session store, the diffs and `git` off the task that
  takes keys and draws, so a large library or a slow repository no longer stops the screen; each viewer has a search of
  its own. A view over the whole screen takes the mouse alone, and toasts and questions show over it.
- The terminal takes a key before any waiting message and echoes it at once; agent events that wait are taken together,
  up to 256, before one frame, and while an answer streams the screen is drawn at the animation tick. The embedded
  Neovim publishes its screen when it flushes, so a frame never waits for its lock. The window system and the views
  may not read a file, run a program or block (`crates/tui/clippy.toml`, SL-SPEC-012 RSP-1 to RSP-8).
- **BREAKING**: a subagent is no longer a slash command (`/<agent>`). A command, or your own words, ask the agent to
  start one; the agent chooses the mode it runs in, never wider than its own.
- **BREAKING**: every skill is usable by agents. `sven.user_invocable_only` is ignored; put a workflow you want to start
  yourself behind a command.
- The agent field `is_background` is ignored: every agent runs as a background process.
- The system prompt always lists skills as an index (a command and a short summary each; a skill marked `always`
  whole): the whole listing cost more tokens for the same work in the instruction benchmark. `skills.disclosure` and
  `--skill-disclosure` are still read and change nothing.
- A skill whose `requires_bins` or `requires_env` is not met is recorded with the reason instead of being dropped
  silently, and a program counts only when the file on the path is executable.
- `/refresh` finds commands, skills and agents again.
- In a remote session a command that needs the terminal (`/quit`, `/model`, `/mode`, `/new`) is answered with the
  reason; it was sent to the agent as text.
- Trajectories record a skill's origin `builtin`, `package` or `session`; a reader keeps an origin it does not know
  (`other`) instead of refusing the trajectory.

- The terminal's views open in panes beside the pane in focus, as vim's windows (SL-SPEC-012 W2): the chat is a view
  like any other; `F6`, `F7`, `F9`, `Ctrl+R` and `Ctrl+T` open their view beside, focus it, or close it when it has
  focus. Each pane has a title row with its view's state, and the status line names the keys of the pane in focus. The
  `Ctrl+W` chord focuses by direction (`h j k l`), cycles, splits, closes, zooms, resizes (with a resize mode, `C-w e`),
  swaps, rotates and moves panes to a far edge. Changed keys: `C-w =` gives every pane the same room (it grew the input
  box); `C-w +` and `C-w -` resize the pane in focus, and still the input box when it has focus; `C-w h` and `C-w l`
  move focus; `PgUp` and `PgDn` scroll the conversation from the chat's parts, not from every view. The names
  `resize_input_grow` and `resize_input_shrink` in `tui.keys` still work.

- The status line is segments that never overlap (SL-SPEC-012 STA-3 to STA-7): what waits for you always keeps its
  room, the key hints give way first, then the figures, the context bar and the model's provider; with two panes or
  more it names the key to the next pane. The hint no longer covers the end of the conversation's summary.

- A view with nothing to show says what it will show and how to get it, with the key read from your key map
  (SL-SPEC-012 PH-1 to PH-6); the changes view and the library say they load until their data comes, and the pane's title
  names the state (`work · empty`, `changes · loading`).

- The agents panel under the chat is removed (SL-SPEC-012 AGT-1 to AGT-4): the chat's title says how many agents run
  (`Chat · 2 agents`), and the work view beside the chat lists them; `Enter` on an agent shows its session. `Ctrl+W a`
  opens the work view; the panel's keys and the `activity` scope in `tui.keys` are gone. The interaction model's work
  rows name an agent's handle, so any surface can open its session.

- The views read better in narrow panes (SL-SPEC-012 VQ-1 to VQ-8): the work and attention trees keep the state in
  a column of its own and cut a label before its item (`mod… [uart_tx]`) or its name (`agent… uart_tx`), with the
  progress in the details; the changes view cuts a path in its middle so the file's name stays; the library cuts titles
  with `…`, drops its details before the title and shows the time without its year in a narrow pane. A duration has one
  form everywhere: `850ms`, `12.4s`, `3m 05s`, `1h 12m`.
- Text in the viewer, the work, attention and library views and the changes view's list and diff can be selected with
  the mouse (SL-SPEC-012 TXT, SLC and CPY): a drag selects in the pane where it began, scrolls it when held beyond its
  edge, and copies the text on release, without the marks the view draws before it. A double click selects a word, a
  triple click the line; `Esc` clears the selection, and so does a change of the text under it. Every copy (`y`, `Y`, a
  selection) goes through one path: in tmux's form inside tmux, with a toast that says how much, and a copy larger than
  100 000 bytes is not sent.

- Tabs (SL-SPEC-012 W3): `C-w t` opens a new tab with a second view like the one in focus, `C-w T` moves the pane in
  focus to a tab of its own, `C-w 1` to `C-w 9` show a tab, `C-w g t` and `C-w g T` the next and the previous (`g t`
  and `g T` in the chat's transcript). With two tabs or more a tab line under the status line names them, the shown one
  in brackets and a hidden one that waits for you with `!`; a click on a name shows it. Closing a tab's last pane
  closes the tab. `tui.windows.open: tab` (new) opens each view in a tab of its own.
- What you select in one pane, the others show (SL-SPEC-012 W4): a step selected in the work view moves the chat to its
  first tool call and filters the changes view to the files it changed; a tool call selected in the chat puts the work
  view on its step and the changes view on its file. `C-w f` pins a pane so it keeps what it shows;
  `tui.windows.follow: false` (new) turns following off. The interaction model's tool calls name the step execution
  they were made in (`step`), and `Snapshot::calls_of` gives the calls of a selection, for every surface.
- Layouts (SL-SPEC-012 13.1): `C-w Space` arranges the tab as the next of `chat`, `work`, `review` and `oversee`, and the
  palette lists each ("Layout: review"); a layout keeps the panes the tab has when it names their views. Named layouts
  of your own go under `tui.windows.layouts` (new) and replace a built-in of their name; one that names an unknown view,
  has an empty split or a share of 0 is not used, and sven says why. "Save layout as" (`C-w S`) asks for a name and
  writes the tab's arrangement into the user configuration file, as block YAML with each key on its own indented line
  (comments in that file are not kept). `sven config set` writes the same form, lists indented under their key.
- The terminal starts as you left it in the project (SL-SPEC-012 13.2, 13.3): its tabs, panes, pins, the pane in focus
  and the conversation you were in. The window state is kept in the project's `.sven/state/` or `.agents/sven-state/`
  (made only inside a `.sven` or `.agents` that exists, with a `.gitignore` of `*`), or else in sven's state directory,
  and holds no content. A prompt or `--resume` opens that conversation instead; `--layout NAME` (new) and
  `tui.windows.start` (new; default `last`) start with a layout. A state of another version, or one cut off, is not
  used, and sven says so; a conversation that is gone opens a new one with a notice. Restore sends nothing and starts
  no turn. An attached UI and headless runs keep no window state.
- Chats side by side (SL-SPEC-012 W6): `Enter` in the library opens the session in a chat pane of its own beside the
  pane you came from, and `e` (new) shows it in that pane, as `Enter` did. Each chat pane keeps its session, transcript,
  draft and queue; the one in focus is in use, and keys, voice and a paste go to it, while the others show theirs as
  they were. Start brings back the session of every chat pane. A drag on the column between panes, or on the title
  row of a pane under another, moves that border; a click on a title row zooms the pane, a second click ends it.
- A menu (SL-SPEC-012 14.5): a right click, `Shift+F10` or `m` in the chat opens the menu of what it is on. On an
  answer it copies the response as markdown as the model wrote it, as plain text, the turn with its tool calls, or the
  turn as ATIF (equal to that turn in the conversation's export), or opens the turn in the viewer; on a tool call, its
  arguments or result; on your message, the message, or edits it. The changes, work and library views have menus of
  their own, and a selection adds Copy and Copy as markdown quote. The `menu` scope is new in `tui.keys.bind`.
- Boxes for long tool results (SL-SPEC-012 14.6): an expanded result longer than `tui.chat.result_lines` (new, default
  12) is drawn in a box of that many rows with its count and a scrollbar (ASCII with `ascii_borders`); the wheel over it
  scrolls the box and at its end the conversation; `l` goes into it, where the `result` scope (new in `tui.keys.bind`)
  scrolls, copies and leaves it; a running tool's box follows its end until scrolled. A copy leaves the box's rules
  and scrollbar out. It replaces the "… more lines" cut of an expanded result.
- Selection by keys (SL-SPEC-012 14.7) in the viewer, the work, attention, changes and library views: `v` and `V` (vim)
  start one at the cursor, by characters or lines, the motions move its end and `y` copies it; in the cua profile
  `Shift` with the arrows starts and extends one and `Ctrl+Shift+C` copies. It is the same selection as the mouse's. The
  `select` scope is new in `tui.keys.bind`. Changed key: the viewer's half page in the cua profile moves from
  `Shift+↑` / `Shift+↓` to `Alt+↑` / `Alt+↓`, which select now.
- A file dialog and an attachment picker (SL-SPEC-012 W8, first part): `Ctrl+O` in the input box (`Space f` in the
  conversation, vim profile, `/attach`, or `@` at the start of a word, whose choice's name then takes its place) opens the picker, whose "This computer" lists the start folder's files and "Browse…" opens
  the dialog: a folder's entries, folders first, with keys and the mouse, completion, hidden entries on `Alt+.`, a
  question before a file is replaced, folders read off the drawing task. The library's menu has "Export as ATIF", which
  writes the same trajectory as `sven export` to the file named; a copy larger than the clipboard takes offers the
  viewer or a file. The `files` scope is new in `tui.keys.bind`.
- A zoomed pane's title says `[Z]` (SL-SPEC-012 WIN-8); snapshots of each built-in layout, a zoomed tab and ASCII borders join the snapshot matrix.
- `tui.clipboard.osc52_max` (new, default 100 000) sets the largest copy sent to the terminal's clipboard; the notice for a larger one names the viewer's key from the key map.

### Fixed

- `context` action=recall and action=journal wait for the results the conversation already has and its journal does not yet.
  The journal is written beside the session, so on a loaded disk, or while a long output was still being written, a model
  that asked at once was told that the result had never been recorded.
- A tool call whose arguments could not be read (broken JSON, or cut off at the output limit) and that waited for an
  approval while the agent was suspended is answered with the reason after it is resumed and approved, as it is without a
  suspension. It ran with no arguments at all.
- A call that states its `intent` is no longer recorded in the trajectory as breaking the schema of a tool that takes no
  other parameters than its own: the arguments are checked against the definition the model was offered.
- The tool `tools` takes `regex` in `action=list`, like `skill` does: only the tools whose name or description matches
  are listed, the page says it is filtered and how many match, and an invalid pattern is refused with its reason. An
  argument the tool does not have is refused by name; it was ignored, so a model that passed `regex` got page 1 of all
  tools without a word.
- `@swedishembedded/sven-loop`: the graph draws a step that runs a command. It was left out, so a loop of such steps showed
  gaps. The types name the kinds `command` and `person`, which the plan view already sent.
- `sven rc` uploads each entry of a conversation's journal as it is written. A tool call's result went only with the end of
  the turn or the next command of the server, so a server that shows a turn from its journal showed a finished call as
  running, and a stop of it did nothing. A stop of a call that has ended now sends what the server lacks.
- The command menu is as wide as its longest description, up to the screen: a wide terminal shows the whole reason a
  command cannot run here, which a 52-column menu cut off.
- One skill of the signed-in server that cannot be read, or that goes past the limits, no longer costs a session all the
  others. The skill is left out whole and the log says which and why.
- `run_model` saves the copy that `output` asks for in a conversation of the sven service too, and answers its path. It was
  left out without a word there, so an agent that named the file in the next call's `inputs` was told it did not exist.
  A path outside the working directory is refused before the model runs.
- `run_model` says an image's width and height when the service does. `model_schema` marks the parameters a model cannot
  run without, and says when a model reads no prompt.
- The keys overlay (`F1`) uses the whole screen and wraps each description under itself instead of cutting it at the column's edge; it shows two columns only where both fit, and a screen too small for every key says how many it leaves out and where they all are.
- A signed-in start that names no model shows `sven (account default)` in the status bar instead of `sven/`, and the model the server answers with once it has answered; a model you chose keeps its own name.

## [11.0.0] - 2026-12-27

### Changed

- Keys that arrive together with a change of the window's size are taken at once. They waited for the next key.
- `@swedishembedded/sven-loop`: the graph calls its ends Start and End instead of `$start` and `$success`, and its
  arrowheads take the colour of the edges, so they show on a dark theme. The ids are as before.
- The conversation's journal keeps the whole output of every `shell` command, whatever its length: `output` holds what
  the command wrote and `shown` what the model saw, which does not change. A background command, or one that was cut
  off, has an entry of its own when it ends (`command_output`; a release before it skips the entry). There is no limit
  on an output: one stops being kept only while the disk has less than `journal.min_free_disk_mb` (new, default 5120)
  available, its entry then says how much of it is kept, and the person is told once.
  `sven chats export` and `sven rc export` have the whole text as `raw_output` and copy it without holding it in memory.
- An MCP server may answer with up to 128 MiB, over standard streams and HTTP alike (`max_answer_mb` of the server, new);
  the limit was 16 MiB. A longer answer fails its call at once and names the limit. On standard streams such a call
  ended in a timeout that said nothing of the size, and a single HTTP body had no limit. `McpServerConfig` gains the
  field `max_answer_mb`.
- `sven rc` sends the server the first MiB of a tool's output in an event and all of it in the conversation's journal: an
  event over the server's request limit was sent again without an end.
- **BREAKING** (SDK): `ResultRecord` gains `whole`, never on the wire, so a host that builds one by hand must add it
  (`..Default::default()`).
- **BREAKING** (SDK): a person gate can name the role that decides: `gates: <name>: {person: {instructions, evidence,
  role}}`. The `person_asked` harness event carries the `role` (omitted when the gate names none) so a host can route
  the question; sven does not enforce it ([ADR 0010](docs/adr/0010-person-gate-names-a-role.md)). `HarnessEvent::PersonAsked`
  gains the field `role: Option<String>`, so a host that builds the event by hand must add it. Documents and recorded
  events without a role read as before.
- **BREAKING** (SDK): a person gate can review a named subject: `subject: {changes | artifact | item: <template>}`.
  `person_asked` carries it resolved (`{kind, of}`); an answer names the version it judged (`PersonAnswer::subject`)
  and one for another version changes nothing; an answer's `comments` (each `text`, optional `path` and `lines`) are
  recorded, kept as `gates.<name>.comments` and added to the findings the repair reads
  ([ADR 0011](docs/adr/0011-one-interaction-model.md)). `HarnessEvent::PersonAsked` gains `subject`,
  `HarnessEvent::PersonAnswered` gains `comments`, and `PersonAnswer` gains `comments` and `subject`, so a host that
  builds them by hand must add them. The loop command `answer_gate` takes `comments` and `subject`, and the host
  refuses an answer for a subject the gate no longer reviews.
- **BREAKING** (SDK): a tool result can name typed objects (`ToolOutput::with_entities`, `sven_vocab::EntityRef`,
  bounded), which the journal keeps in `tool_result` as `entities`; `ResultRecord` gains `entities`.
- A tool of a connected account that the person allowed on the server they are signed in to runs without sven asking
  again: the server marks each tool in `tools/list` (`_meta` `com.swedishembedded/approval`: `allow` or `ask`). Only the
  signed-in account's server is believed; another server's mark is ignored, and a shared turn still asks about every call.
- A hosted `sven rc` conversation's prompt carries what the connected MCP servers say about using them, as every other
  session's does. Without it the model never learned what they were for.
- `agent.system_prompt` holds in the terminal UI and in `sven acp` too; only headless runs, the SDK and `sven rc` had it.
- A message after one whose turn ended in a passing failure of the model's server is asked again as often as any other; it
  was given up at the first failure.
- A request that the server refuses after its stream began (`invalid_request_error`, `authentication_error`,
  `permission_error`, `not_found_error`, `insufficient_quota`) ends the turn at once and is no longer sent again.
- `sven chats export` saves the conversations of this computer as ATIF trajectories, those of an editor included, which
  kept only a journal.
- `sven rc export` saves the signed-in person's own conversations, wherever they ran, as ATIF trajectories that allow
  training that person's own models ([guide](docs/guides/remote-control.md#exporting-your-conversations)). As in the
  trajectory of a run, each step says which tools its request offered where that changed.
- The journal records the system prompt and the tool definitions a thread's requests are sent with (`request_context`),
  where they change, and the images a tool returned, so a conversation can be read back as the model saw it. `sven rc` keeps it with the server as every
  entry.
- The journal records the end of each turn (`turn_ended`, with a stopped answer's partial words) and each change of the
  conversation's model or mode (`settings_changed`), so a client rebuilding from the journal knows an answer ended.
- Every session event of an answer names its reply (`part`) and, for a delta, its `offset`, stamped by `sven rc` and
  the control socket (capability `stream-identity`); `ControlEvent::Session` gains both fields.
- `sven-interaction`, the one model every surface draws a conversation with (ADR 0011).
- **BREAKING** (loop commands): `resolve` names the `step` the run waits at, beside the `run`; one without it is refused.
  A command's `against` (and the `state` in its outcome) may name the `item` of a repeated step; `CommandState` gains
  `item`.

- The terminal's keys come from one declarative key map, listed in the generated key reference
  (`docs/reference/keys.md`); `tui.keys.profile` chooses `vim` (the default) or `cua` (the common desktop keys), and
  `tui.keys.bind` overrides single bindings, refused at startup when they conflict. In the vim profile `Esc` in the
  input box leaves it for the conversation with its text kept, `i` or `a` returns, `Tab` expands an entry (was
  `Space`), `g g` goes to the top (was `g`), and the search bar types `n` (its matches are `↓` and `↑`). `Ctrl+C`
  stops the agent from the conversation too, and `Ctrl+R` opens the session library. The help overlay, the chat
  shortcuts and the `Ctrl+W` hint are drawn from the map.
- `Ctrl+P` (and `Space p` in the conversation) opens a command palette: the focused pane's and the global actions
  with their keys, every slash command, and what can be done to the conversation now, with the reason when not.
- `/model` without an argument opens the model menu, and each row says whether the model runs `local` or `remote`
  and what it takes besides text (`image`, `audio`). It used to do nothing.
- (SDK) The journal records a person's review of a changed file: kind `reviewed` (`path`, `sha256` when known),
  written by `SessionController::mark_reviewed` and `AgentRequest::MarkReviewed`. `sven_interaction::changed_files`
  lists the files a conversation changed and which are reviewed since their last change; the loop package's
  `Conversation` has `changedFiles()` and `reviewed(path)`.
- `F6` (and `Space c` in the conversation) opens the changes view: the files the conversation changed with their
  diff by hunk; comment on a hunk, mark a file reviewed (recorded in the journal), or open it in your editor.
- `F7` (and `Space w` in the conversation) opens the work view: runs, steps, attempts, waiting gates and agents as a
  tree with each row's state, its details, and every action with its key or the reason it is not available.
  `sven_interaction::work_tree` (and the loop package's `workTree()`) gives every surface the same tree.
- `F9` (and `Space a` in the conversation) opens the attention view: what waits for you in every open
  conversation, with what each item asks (`sven_interaction::attention_detail`) and its decisions; `Enter` goes to
  the conversation.
- `F12` (and `Space j` in the conversation) opens the activity view: the journal entries with their ids, kinds,
  answers and writers, and the latest live frames, in the viewer.
- (SDK) A saved session records where it was started (`origin`: `terminal`, `headless`) and the person's `labels`
  in its metadata; `UnifiedSessionEntry` lists them with the `working_directory`. `sven_session_store::library`
  normalises labels (at most 16, 40 characters each) and deletes a local session with its journal.
- The session library (`/resume`, `Ctrl+R`) shows each session's state, directory, origin and labels, searches
  (`/`), filters by state (`f`) and directory (`h`), previews the selected session, and renames (`r`), labels (`l`),
  forks (`y`) and deletes (`d`, confirmed) one session or the marked ones (`Space`).
- A tool result's typed objects show as cards under the tool's row in the conversation, and in full (fields,
  link, actions) when the tool is opened. `sven_interaction::Entity` gains `call`, the tool call that named it.
- (SDK) A conversation's journal turns into an ATIF trajectory: `sven_trajectory::journal::{steps, trajectory}` feed
  the journal's chat view through the same turn assembler every trajectory sven writes uses, so the journal and the
  session it records give the same steps. The assembler (`StepAssembler`, `messages_to_steps`), the request and token
  ledgers of a step, the image references and the ATIF schema version moved from `sven-session-store` to the new pure
  crate `sven-trajectory`, which also builds for WebAssembly; `sven-session-store` re-exports every name, so nothing
  that uses them changes.
- `make perf/interaction` and `make perf/interaction/wasm` measure how long the interaction model takes to apply one
  answer's journal entries to a conversation of 10,000 entries, natively and through WebAssembly (results
  `sven.interaction/1`).
- (SDK) An answer's message in `sven_interaction` holds the session's errors, compactions, task list updates and
  delegated work as parts, where they happened (`Part::Error`, `Compaction`, `Todos`, `Delegated`); the journal's
  compaction records its tool `round`. The terminal's transcript built from the model equals the one it builds from
  events.
- The terminal honours `NO_COLOR`: it draws text and emphasis without colours. The work and attention views list
  only the actions available now; the palette leaves out the input box's editing keys; the library sizes its columns
  to the screen.

### Added

- `/share` in the terminal shares the open session with the server you signed in to, with its whole history, and records it there from then on (SL-SPEC-004 TUI-33). A session recorded already is said to be; signed out, it says to sign in first. The upload runs apart and a toast says how it ended.
- A signed-in interactive terminal records each session on the server it signed in to (SL-SPEC-004 D-10), with
  `sven_remote::recorder::Recording`; `--local` or `tui.record: false` keeps sessions on this machine, and without a
  sign-in nothing is recorded. The status bar says `recorded` or `local` from the start (SEC-3). `SessionLaunch` gains
  `observe_journal` (`JournalObserver`), told of each journal a launch opens; `sven_frontend::journal::host_run` is the
  process's run that journals are written as.
- `--share` records a headless run on the signed-in server (SL-SPEC-004 TUI-32), as an interactive session is by default:
  its conversation is started there with the origin `headless` and its journal uploaded before the run exits. Refused
  without a sign-in and with `--local`; headless runs stay local without it. `CiOptions` and `RuntimeRunnerOptions` gain
  `observe_journal`.
- Where the account requires its members' interactive terminal sessions to be recorded (D-13; the server's `whoami` says
  `record_terminal_sessions: required`, `WhoAmI::recording_required`), every interactive session is recorded whatever
  `tui.record` says, and `--local` is refused before anything starts.
- `--label NAME` (repeatable) and `tui.labels` label the conversation a run records on the server (TUI-34),
  `NewConversation::labels`; `sven share` sends the session's own labels.
- `sven share SESSION` shares a session kept on this machine with the signed-in server, with its full history
  (SL-SPEC-004 TUI-33): the journal is uploaded from its first entry into a conversation with the session's id and
  origin `imported`, which the server shows once every entry is stored (`Recording::finish_import`,
  `RemoteClient::mark_imported`); a failed upload shows nothing and sharing again continues.
- `@swedishembedded/sven-loop` exports `journalToAtif(entries, {thread, payloads})`: a journal as the ATIF trajectory
  sven writes for it, so a page copies the same ATIF.
- `sven export DIR` writes every conversation kept on this machine into `DIR` as an ATIF trajectory, `<id>.json`, for
  offline data processing; legacy chats not yet migrated are converted on the way. `--server` also writes every
  conversation the person keeps on the signed-in server into `DIR/server`, made from its journal by the same converter
  (`sven_remote::export`; the server's `person/conversations` read, `RemoteClient::person_conversations`,
  `person_journal`, `person_payload`).
- `sven_remote::recorder::Recording`: a terminal session recorded on the server it is signed in to. It attaches an
  environment of its own for the session (`RemoteClient::attach_terminal`, the attach's new `session`, saying only
  `journal`), starts the session's conversation under the session's id with its origin (`NewConversation::origin`), and
  keeps the server's copy of the journal in step with the uploader of `sven rc`. `sven_journal::read_payload` reads
  stored content back by its digest.

### Removed

- The repository-scope gate: the names sven may not use are refused when a commit is made, where sven is developed.

### Fixed

- `sven acp serve` gives a session once its MCP servers listed their tools (at most 20 s), as `sven rc` and a headless run
  do. An editor's first prompt could go to the model without them.
- `sven rc` sends the server what a conversation's journal names by digest: texts over 16 KiB, images and the records of
  loop runs. A content that fits one request goes before the entry that names it, so the server can read every entry it
  stores; a longer one goes after, in parts and by a loop of its own, so a turn's end does not wait for it, and what an
  earlier release left behind is sent when the host next runs. Content of any size goes whole (over 16 MiB in parts): a
  run's record is no longer cut to its first 16 MiB.
- A sven built without the network builds again: `sven export --server` says it needs the network instead.
- The `grep` tool searches inside sven, on ripgrep's own libraries, and needs no program installed. Where `rg` was
  missing it fell back to the system `grep`, which read past `.gitignore` and through binary files: a search of a
  workspace holding a VM image ran for half an hour, and a search the watchdog aborted went on running. It now skips
  ignored, hidden and binary files on every host, stops when its call ends, and an empty result says how many files it
  searched and skipped. A path that does not exist is an error naming it, and an unknown `output_mode` is refused.
- A program a tool starts ends with the call that started it, and so does everything that program starts. A call the
  watchdog or a cancelled turn ended left `read_lints`' `cargo check`, `tsc` or `ruff` running with whatever they had
  started, and an `adb devices` that timed out ran on. A GDB server's helper processes (such as J-Link's GUI server)
  end with the session also when it closes without `gdb_stop`.
- `read_lints` passes every path to `ruff` after `--`, so a path shaped like an option (`--fix`) is never obeyed.

## [10.0.2] - 2026-12-25

### Fixed

- Every crate of sven compiles on Windows again, and the checks pass in a fresh clone.

## [10.0.1] - 2026-12-25

### Fixed

- The first message of a conversation that a server already recorded is in the conversation's journal once. A host that
  took the server's journal over, or restarted before the message reached it, recorded the message a second time.

## [10.0.0] - 2026-12-25

### Compatibility

This release breaks what a server or client released for 9.1.x may still do (see Removed):

- A server that starts loop runs as served runs (`sven harness work`) cannot start a worker of this release: the
  worker command is gone and the run fails at once. Keep such a server's workers and images on 9.1.x until the server
  runs loops with loop commands to a `sven rc` host. Conversations over `sven rc` keep working with such a server; the
  new rc commands and capabilities are offered by capability and an older server does not use them.
- A client that runs Markdown workflow files (`--file`, `--var`, `--dry-run`, `sven validate`, the GitHub action's
  `workflow-file`, `dry-run` and `vars`) or `sven index` gets an unknown-command or unknown-flag error.
- SDK code that implements `ArtifactResolver` must make `resolve` async.

### Added

- A harness run's trajectory and a `task` sub-agent's trajectory in a headless run record the revision their directory
  held when they started (`extra.sven.workspace_revision`), and a sub-agent its `working_directory`; the session event
  `SubagentStarted` carries the directory (`workdir`, omitted when unknown).
- A `task` sub-agent's observations in a headless trajectory are what its model was shown: `sven acp serve` sends a
  `tool_call_update` with `_meta` `sven.result_shown` before each call finishes (an editor that does not read it sees an
  update with no fields), and the parent folds it into the child's trajectory as it does its own results.
- A harness run's conversations and its children record the rewrites of their requests (a compaction's `kept`,
  `replaced_sha256` and `replacement`), kept in the conversation store beside the compactions, so their served prompts
  rebuild and `atif::validate_trajectory_strict` accepts them.
- A conversation on `sven rc` needs no model chosen to run a loop whose plan takes no model turn: command tasks and
  `publish:` run to completion and make no request to the model endpoint. A message or a loop step that asks a model
  while none is chosen is refused with the reason; the conversation stays usable and continues with a model chosen
  later.
- A loop step's agent on `sven rc` asks the server before a call whose tool asks first, as a turn does:
  `tool_needs_approval` names the loop's `run`, `approve_tool`/`deny_tool` answer it, and both are journaled on the
  run's thread (`approval_asked`, `approval_answered`); the loop's own gates and commands ask nobody, and the run's
  capability ceiling bounds every call. `HarnessRun::with_permission_requester` gives any run such a requester, and
  `sven_sdk::tool` re-exports `PermissionRequester` and `Permission`.
- A loop run on `sven rc` keeps its ATIF trajectory and audit log with the server at its end and at a pause, as
  payloads of the conversation's journal (`PUT {control_url}/journal/payloads/{digest}`, at most 16 MiB each, a
  longer record cut with the cut stated), and its `run_ended` entry names them (additive `trajectory` and `audit`); a
  record the server did not store is flagged instead. `HarnessRun::hold_run_end`, `take_run_end` and `records`
  (`RunRecords`) let any host do the same.

- The live loop document (`sven-loop-doc`): a harness bundle as a Yjs document that people and agents edit at the
  same time. Edit operations become document updates, replicas merge them in any order, a merge that leaves the
  document invalid is kept and reports every problem with its path, and a revision is a validated snapshot with its
  bundle digest. The encoding, shared with JavaScript `yjs`, is `docs/internals/loop-document.md`.
- The pure model clients draw a loop with (`sven-plan-model`): a run's journal entries projected onto the nodes of its
  plan view, and the task-by-task difference between two revisions.
- The npm package `@swedishembedded/sven-loop` (`packages/loop`; `make build/loop`, `make test/loop`, `make package/loop`):
  the loop logic compiled to WebAssembly (compile, plan view, edit operations, the live loop document bound to a yjs
  `Y.Doc`, run projection, revision differences) and presentational loop components for React 19 and Preact 11.
- Every saved session and every SDK trajectory records the revision its directory held when it started
  (`extra.sven.workspace_revision`: the repository's HEAD commit and whether the working tree differed), read from git
  with a timeout; none outside a git repository.
- A step the headless runner streams while the turn runs (`--output-format jsonl`) holds each observation as the model
  was shown it; only the final trajectory used to.
- A session the terminal saves records each observation as the model was shown it, with the tool's own output in
  `extra.sven.raw_output` where it differs, as the SDK and headless runs do; it used to keep the untruncated output.
  Every surface is told that text by the new `SessionEvent::ResultShown`, sent just before the call's
  `ToolCallFinished`.
- Each model request records the digest of the prompt it was served (`prompt_sha256` on the step and on each entry of
  `extra.sven.requests`), with the system texts and tool definitions where they changed, and a request whose history
  does not extend the previous one records on its `context_rewritten` step what it kept and what replaced the rest
  (`kept`, `replaced_sha256`, `replacement`), so every request's prompt rebuilds from the trajectory
  (`sven_session_store::served_prompt::rebuild_served_prompts`). `atif::validate_trajectory_strict` is an opt-in check
  that a trajectory records all of this; `validate_trajectory` is unchanged. An agent's trajectory now marks the
  requests that rewrote their context, as a headless run's did; a saved agent state is now version 8.
- A trajectory's observation results are the tool messages the model was shown (truncated to the history's cap, a
  failure framed as `error: ...`), with the tool's own output kept in `extra.sven.raw_output` where it differs, and a
  failed call, including one the gate refused, marked `extra.is_error: true`. Headless runs used to record the tool's
  untruncated output. A saved agent state is now version 7.
- Each model request's time to first token and latency are recorded in a trajectory
  (`metrics.extra.sven.time_to_first_token_ms`, `latency_ms`, and on each entry of `extra.sven.requests`).
- A step that covers several model requests keeps each request's cost on its entry of `extra.sven.requests`
  (`cost_usd`); the step's own `cost_usd` stays their sum.
- Each model request records the model it asked for (`requested_model` in the token ledger, on the step and on each
  entry of `extra.sven.requests`), so a model changed mid-session shows on the first step after the change.
- Every saved session and every SDK trajectory names the directory it worked in (`extra.sven.working_directory`).
- `sven_sdk::evaluation`: a fixed `Panel` of harness tasks that verify their own outcome, evaluated against one engine's
  model with `Engine::evaluate`; every task is reported in order (passed, failed, stopped or unable to run) with its
  trajectory, so an embedding application compares successive checkpoints on the same tasks.
- Artifact versions of a conversation (capability `artifact-versions`): the files of a loop run's `publish` steps are
  stored on the server as verified versions of their path, naming the run, step and attempt, and a failed publication
  ends the run as `publish_failed`; a run's `artifact` inputs are fetched by version id and refused unless their bytes
  hash to the digest. `step_started` and `attempt_ended` entries name the versions a step read (`artifacts_used`). SDK:
  `HarnessRun::with_artifact_publisher`, `ArtifactPublisher`.
- **BREAKING** (SDK): `ArtifactResolver::resolve` is `async`, so a resolver can fetch from a server.

### Removed

- **BREAKING**: the served-run protocol and its worker are removed: `sven harness work` (and its `--login-file`,
  `--workspace` and `--scratch` flags), the `sven_control::work` module (descriptor, uploads, commit, heartbeat,
  finish, approvals, records, steering), tar packages with their `{"package": path}` input replacement, and the
  `test/harness/toolkit` target with its kit. A server runs a loop only with loop commands to a `sven rc` host that
  says `loops` (`sven rc --hosted` on a disposable machine); it must do so from this release on. What the worker did
  moves to the host: a loop run writes a revision's package files out read-only (any file, not only `skills/` and
  `bin/`; `bin` first on the `PATH` of the commands its tools start, the directory given to a loop's `package_dir`
  input, `{"package": path}` input values replaced by that file's place), starts the servers of its `mcp.yaml` under
  Landlock, and prices a call its provider reports no cost for at the host's `cost.prices` entry for the
  conversation's model. A `start` may leave out `digest`; the host answers the one it computed.
- **BREAKING**: Markdown workflow files are removed, with no replacement and no compatibility shim. `--file`/`-f`
  (a workflow file, a saved conversation or an ATIF `.json` as `--load-trace`), `--var`, `--dry-run` and
  `sven validate` are gone, and with them the YAML frontmatter, the `##` step headings, the preamble, the
  `<!-- sven: ... -->` per-step directives (`mode`, `provider`, `model`, `timeout`, `cache_key`), `{{key}}` templates
  and the `.sven/cache` step cache. A task is a prompt: the positional argument, or stdin (`sven --headless < task.md`);
  `--load-trace` and `--trace` continue a saved session, and a conversation piped on stdin is still history.
  `sven_session_store` no longer exports `parse_workflow`, `parse_frontmatter`, `ParsedWorkflow`, `WorkflowMetadata`
  or `StepOptions`; `Step` holds only its content, and `sven_ci::CiOptions` loses `input_from_file`, `vars` and
  `dry_run`. Headless exit code `3` (tool errors in a workflow-file run) no longer exists (`EXIT_TOOL_WARNINGS`
  is removed; a single-prompt run always exited `0` there), `[sven:step:*]` lines carry no `label=`, a run no
  longer prints a `# title` heading, and the `--artifacts-dir` step files are named `NN-step.md`. The GitHub action
  takes `prompt-file` instead of `workflow-file` and loses `dry-run` and `vars`. The terminal no longer queues a
  workflow's steps (`AppOptions::initial_queue`, `FrontendOptions::initial_queue` are removed). The harness
  workflow language (`sven harness`) is a different feature and is unchanged.
- **BREAKING**: `sven index` (`build`, `query`, `stats`) is removed, with no replacement in sven, and with it
  `sven_ci::index` and the `.sven/index/index.json` file it wrote (a file left behind is no longer read and can be
  deleted). It was a regex extractor of symbols and imports; repository analysis now belongs to a dedicated tool
  whose output an agent reads as files.

### Fixed

- A task skipped by its `when` no longer runs its `publish:` step: it did nothing, so nothing is digested or
  published, a file it never wrote is no `publish_failed`, and the run goes on. A loop whose earlier task finds the
  revision unchanged can skip the later tasks and complete publishing nothing.
- A loop task is completed only once the run went past it, its checks included: an edit of a task whose work ended
  while its gate runs is refused as running, not as completed, and `harness_read` shows it running
  (`sven_journal::task_states`). The refusal used to depend on whether the gate's start was journaled yet.
- An editor is offered the slash commands before any conversation is open also when the host was running before the
  editor said hello; until now its "/" menu could stay empty until the first conversation.

## [9.2.0] - 2026-12-25

Never published: it removed what 9.1.x offered, which a minor version may not. All of it is in 10.0.0.

## [9.1.1] - 2026-12-17

### Fixed

- `sven rc` (confined to its folder with Landlock) now lets its sessions reach
  sven's own files. The audit log could not be written (every append also
  opens the `<log>.lock` file beside it, which was not granted), the semantic
  memory store could not be opened, and each session re-read the stored
  sign-in the confinement keeps out of reach and logged "ignoring the
  sign-in". The host now grants the project's audit log and its lock file,
  and the memory store's own directory (nothing else under `~/.config/sven`),
  and its sessions use the sign-in the host read before confining. The stored
  sign-in stays unreadable to the host's commands.

## [9.1.0] - 2026-12-17

### Fixed

- A harness run bounded by `execution.limits.cost_usd` (or an output-token
  budget) no longer asks its model once more after the call that spent it. The
  verdict was taken from the observation stream on another task, so a model
  call that came back with no price, or the one that reached the ceiling,
  could be followed by the next call before the stop arrived (about one run in
  three with a tool-calling model). The turn executor now counts each
  request's usage itself, before the request completes, and sends none once
  the budget is spent.
- A hosted model whose endpoint served its output cap always gets a
  `max_tokens` on its requests. Once a conversation grew until the window left
  less than the cap (about 100k tokens of a 1M window with a 943k cap), the
  request was marked "only the room" and sent with no limit, so a gateway
  applied its own default (4096 at one): a thinking model spent it before
  answering, and the turn was compacted and retried for it ("134k to 4.7k").
  A local server, whose context ends a reply, is still sent none.
- A new hosted conversation's first turn no longer waits minutes for the
  server's skills. The session reads them before its first turn, and read one
  file at a time, so a server offering hundreds of files held the host's
  conversation loop (and every message sent meanwhile) for the sum of its
  answers; they are now read eight at a time.
- `make test/formal` gives every TLC run a temporary directory of its own.
  TLC unpacks its standard modules into the shared `/tmp` and parses them from
  there, so a run that read a module while another model check on the machine
  wrote it failed to parse, with no defect in a model.

- `sven acp serve` answers `session/set_mode` again, as negotiated
  compatibility for one major with editors of v8 (an editor of that release calls it
  when the person picks a mode; since 9.0 it got `MethodNotFound`). `agent`
  succeeds and changes nothing, as every session is an agent session; `plan`
  and `research` are refused with `invalid_params` saying a mode is chosen
  when the session opens (`_meta["sven.session_mode"]`), because accepting
  them would let the editor believe tools are restricted when they are not;
  any other word is refused naming the modes. Sessions still offer no modes.
- `/mode` alone in the terminal says how it is used instead of
  `unknown mode ""`; `/mode` with a word that is not a mode names the modes
  (since 9.0.0), and the terminal's golden test of every command says so.
- `make release/patch|minor|major` run the static checks first
  (`RELEASE_CHECKS`: fmt, gates, architecture, clippy, rustdoc) and bump
  nothing when one fails; `make check/clippy` works in a fresh checkout; the
  control socket documentation's links resolve.

### Added

- `sven rc` hosts report more to their server: who is present at the CLI or
  an editor (presence, renewed on a bounded rate), what the host's sessions
  are doing in every upload, and what sven's own process tree uses in the
  status. A host keeps the server's limits on sub-agents running at once and
  on document processing across its sessions.
- Recovery: an `rc` host killed in the middle of a call reports the work it
  cut off and never repeats a side effect after a restart; the full-screen UI
  and headless runs keep what is in flight and say what a stop cut off.
- Capacity testing: `sven-capacity-clients` launches many instances of a
  capacity profile, drives turns at an arrival rate, and runs the profiles
  under their specification ids; a supervisor can measure a child's process
  tree and tell a refused host from a failed one.

### Changed

- Protocol changes between sven and another repository, or between two
  releases of sven, are additive or negotiated, and each producer tests the
  previous release against itself (`.agents/rules/protocol-compatibility.md`).
  The host capabilities of v8.0.0 and an editor's unknown `session/new`
  `_meta` keys are now pinned by tests.

## [9.0.0] - 2026-12-15

### Added

- A goal can have no turn limit: `/goal --turns unlimited <objective>` (the
  word in any case), `sven --headless --goal-turns unlimited` and the agent's
  `set_goal` tool with `"max_turns": "unlimited"`. An unlimited goal never
  stops as out of turns; it still ends when it is met, blocked, idle, paused,
  cleared or stopped, and `/goal resume` keeps it unlimited. Status lines and
  `/goal status` read "turn 3, no turn limit". A `sven rc` host advertises
  `goal-unlimited` (`x-sven-capabilities`) so a server offers the word only to
  a host that takes it.
- A `sven rc` host on a person's own computer reports the machine's load to
  the server while it serves, so a conversation's panel shows CPU, memory and
  storage as it does for a server's own environments. Five seconds after attaching
  and every 30 seconds it posts `cpu_millicores`, `cpu_capacity_millicores`,
  `memory_bytes`, `memory_capacity_bytes`, `disk_used_bytes` and
  `disk_capacity_bytes` to `environment/usage` (`sven_control::remote::UsageReport`,
  `USAGE_ENDPOINT`) and only a host that reports advertises `usage-report`
  (`x-sven-capabilities`; `sven_control::HostOffers::usage`).
  Linux only; not for `--hosted` or `--login-file` hosts; a 404 or 405 ends the
  reporting for the run. `sven_remote::HostOptions` gains `report_usage`.
  See [Remote control](docs/guides/remote-control.md).

### Removed

- **BREAKING** the `chat` and `sdlc` modes. `--mode chat`, `--mode sdlc`,
  `/mode chat|sdlc`, `agent.default_mode: chat|sdlc`, a per-step `mode=chat` in
  a workflow, and the `chat` and `sdlc` mode names of the SDK (`Engine::agent`,
  `sven agent step --mode`, `RuntimeBuilder::new`) are gone: `--mode` and
  `agent.default_mode` take `research`, `plan` or `agent` and refuse anything
  else, naming those three. `sven-machines` no longer has `SdlcMachine` and
  `TaskMachine` (nothing but the `sdlc` mode started them), `AgentMode` loses
  its `Chat` and `Sdlc` variants, `sven_bootstrap::SdlcChildSpawner` is renamed
  `HarnessChildSpawner` and serves harness children only (a `{"task": ...}`
  descriptor is now refused with `ok: false`), `sven_frontend::RequestError::Unsupported`
  is gone (nothing else refused a goal or a compaction), and the Deliberation
  engine page of the documentation with them. Migration: use `--mode agent`
  (what `chat` ran, with a conversational prompt) or a harness (`delegate` and
  `parallel` steps) for phased work; replace `"chat"` and `"sdlc"` passed to the
  SDK by `"agent"`; the `sdlc` tool-scoping lists are now
  `sven_machines::machines::verified_task::ATTEMPT_TOOLS`. A headless run with
  workflow features and `--mode chat` or `sdlc` used to take the single-prompt
  runner whatever else it was given; it now follows the same rule as every
  other mode.
- **BREAKING** the mode picker of remote and editor clients. A `sven rc` host no
  longer advertises the `mode` capability (`x-sven-capabilities`), ignores a
  `mode` an older client sends on `new_session` or `send_input` (the fields are
  gone from `ControlCommand::NewSession` and `SendInput`; an unknown field is
  ignored on the wire), and no longer offers `/mode` in a conversation; its
  sessions run as an agent's. ACP sessions advertise no `modes`, answer
  `session/set_mode` as an unknown method and send no `current_mode_update`
  (`ModeChanged` is not told to editors). The terminal's `--mode` is unchanged.

### Changed

- **sdk**: **BREAKING** `Goal::max_turns` is `Option<u32>` (`None`: no turn
  limit, JSON `null`), `Goal::turns_left` returns `Option<u32>`, and
  `Goal::new` takes `max_turns: Option<u32>`. `GoalCommand::Set::max_turns` is
  `Option<TurnBudget>` (new, re-exported by `sven-sdk`: `Limited(n)` or
  `Unlimited`; JSON a number or `"unlimited"`). A saved goal with a number
  still loads; one without the field is refused as damaged. Migration: pass
  `Some(n)` to `Goal::new`, read `goal.max_turns` as an option, write
  `Some(TurnBudget::Limited(n))` (was `Some(n)`) in `GoalCommand::Set`, and
  have consumers of `GoalUpdated` (for example an embedding service) accept
  `max_turns: null`. `GoalTerms::max_turns` (`sven-ci`) is a `TurnBudget` and
  `sven_frontend::goal::verbatim_goal` takes one.
- `sven rc` offers terminals by default: the server may open a shell in the
  folder from the browser, held to the host's confinement like the agent's own
  commands, so a person opens one from the web without restarting sven.
  `--no-terminal` turns it off; `--terminal` is still accepted and changes
  nothing. A hosted host still never offers terminals. Anyone who can use your
  sven account in the browser gets that shell: start `sven rc --no-terminal`
  on a machine or folder you would not hand them.

### Fixed

- `SVEN_MODE` takes `research`, `plan` or `agent`, as `--mode` does, and a
  headless run holds its tools to that mode exactly as `--mode` does (it used
  to be accepted and change nothing); `--mode` wins when both are given. Any
  other word, `chat` and `sdlc` included, is
  refused with a message naming those modes; it used to run silently as an
  agent. An empty `SVEN_MODE` counts as unset. `SVEN_MODE=verified-task` no
  longer selects that machine (`sven task run` does). `/mode`, the `system`
  tool's `switch_mode` and a workflow step's `mode=` name the three modes when
  given another word, where `/mode` and the terminal's workflow queue ignored
  it without a word.

- A question the model asks that nobody answers (the host's handler dropped
  it, or no one holds the question channel) is answered "No user is available
  to answer this question. Proceed on your best judgement and state the
  assumption you made." The agent used to be told "Question was cancelled by
  the user", which is false in a headless or unattended run; a person who
  cancels in the terminal still sends their own answer saying so.

## [8.0.0] - 2026-12-15

### Added

- `--control-socket PATH` serves a headless run's conversation on a local
  Unix socket (`0600`, this user only) until it ends, speaking the control
  protocol. `sven attach PATH` follows the run and sends each line typed as
  the person's message, steering the turn running (`--tui` in the
  full-screen UI); `sven attach PATH --events` streams the run's control
  events as JSON lines for a program. A dropped connection is made again
  only to the same session, or the reason is printed. Each message sent
  this way is a user step marked `extra.sven.origin: "human"` and
  `extra.sven.intervention` (`source`, `delivery`, `sent_at`).
- A message that steered a turn is part of the history a headless run or an
  SDK agent rebuilds the next turn from; it was dropped before.
- Work protocol revision 3: a served run's descriptor names the capabilities
  and tools whose calls a person decides on (`approvals`); `sven harness work`
  asks the server (`POST approvals`) and the call waits for the decision the
  heartbeat answers (`decisions`). The plan's capabilities stay the ceiling.
  A heartbeat's answer may also carry `steering` messages, which the worker
  hands to the run once each and acknowledges (`steered`).
- `execution.limits.cost_usd` bounds what a harness run spends on model
  calls, priced by the provider's reported cost or the host's token prices
  (`RunOptions::token_prices`, `sven harness run --token-prices`, a served
  run's `models.token_prices`); a checkpoint carries the spend.
- A revision 3 worker streams its run's trace records in its heartbeats
  (`trace: {from, records}`), so a server can follow a run while it goes.
- `sven harness run --outputs DIR` copies each file the run publishes to
  `DIR/<path>` as its task publishes it.
- `sven harness run --control-socket PATH` serves a harness run on a local
  socket; `sven attach PATH` follows it, and each message sent steers its agent
  steps. `HarnessRun::steering` gives an embedding host the same. A steer is an
  input event of the run, kept by its recording.
- ACP forwards a harness run's events (steps, gate verdicts, verification, the
  run's end) as thought lines, each with the event under `_meta["sven.harness"]`.
- A served run's heartbeats (work protocol revision 3) carry the lines of
  the worker's audit log as they are written (`audit: {from, records}`), so
  a worker that dies before its finish has delivered its episode's audit.
- `--pinned-results FILE` (with `--rerun-toolcalls`) supplies the result of
  calls in the loaded trajectory by call id (a JSON array of
  `{call_id, content, is_error}`, at most 1 MiB). A pinned call is not run;
  the model reads the supplied result as the call's result, a failure as an
  executed failure, and the trajectory marks it `extra.sven.pinned: true`.
  A pin naming a call the trajectory did not make, or one without a recorded
  result, is refused (exit 2) before any call runs.

### Changed

- **BREAKING:** every finished item of a `for_each` is a checkpoint, whether
  or not the task says `checkpoint: each_item` (still accepted, now the
  default): `sven harness run --checkpoint-out` keeps one after each item, and
  `sven harness work` commits each to its server (work protocol revision 3,
  the loop's task and no files) before the next item starts, as it now does
  each publication, so a served run resumed after its worker died repeats no
  finished item and none of their tool calls. `HarnessRun::on_item_checkpoint`
  hands the sink an `ItemCheckpoint` (`task`, `item`, `checkpoint`) instead of
  a bare `HarnessCheckpoint`, and `PlanIteration::ForEach` loses
  `checkpoint_each_item`.
- **BREAKING:** `sven rc` on a person's computer confines its whole process
  with Linux Landlock to the working directory, the directories named with
  the new `--allow-path` and `--allow-read`, and a declared list of system,
  toolchain and package-cache paths; sven's sign-in, the home directory and
  other projects are out of its sessions' reach. Where the kernel cannot
  enforce it (Linux before 6.12, Landlock disabled, macOS, Windows) it does
  not start unless given the new `--unconfined`, which it announces at start.
- A hosted model's stream that falls silent after its answer began is declared stale after 90 seconds, not 300, so
  a turn on a provider route that goes quiet mid-answer is retried minutes sooner. Before the first output the
  default still waits as long as the first-token limit (a model may think in silence), and
  `agent.stream_idle_timeout_secs` set to a value applies as set.
- `sven/host/stop` ends a folder's host (`sven rc --serve-local`) that is
  not signed in, instead of refusing it as signed out: confined, such a host
  cannot read a sign-in saved after it started, so an editor that signed in
  with `sven auth login` stops it and its next start reads the sign-in. The
  host stops listening at once, so that start makes a fresh host.
- A call that `--rerun-toolcalls` runs again and that fails is recorded as
  `error: <output>`, as a failure in a live session is; before, the prefix was
  dropped, so the model read the failure as a success.

## [7.10.0] - 2026-12-14

### Added

- A server's `read_workspace` diff lists the new files git does not track
  yet (`untracked`, ignored ones left out, at most 1000), which the diff
  itself leaves out.
- What a connected MCP server answers `initialize` with as its
  `instructions` reaches the model, as the MCP specification intends: a
  `## Connected MCP servers` section, framed as the server's guidance that
  never overrides the person's request. By default each server's lead (up to
  400 characters, ended at a sentence; every server together within 2000) is
  in the prompt and `help` on the server's name in the tool-discovery tool
  answers the whole text. `mcp_instructions.disclosure: full` carries the whole
  text (each server up to 8000 characters), as does a session without deferred
  tools. Until now sven dropped servers' instructions, so a server's purpose
  reached the model only through its tool descriptions.

## [7.9.1] - 2026-12-13

### Security

- A hosted host (`sven rc --hosted`) no longer offers terminals or the
  loopback preview relay: its sessions get only what never reaches past
  its sandbox or container. 7.9.0 turned both on for it, and the first
  attempt to turn them off still offered them (the host advertised both
  whenever it was hosted). Start a host with `--terminal` or `--preview`
  to offer them.
- The `git diff` a host runs for a server (`read_workspace`) no longer runs
  filters the repository configures. A session or build script that could
  write `.git/config` and `.gitattributes` could have made the host run a
  `filter.<name>.clean`, `.smudge` or `.process` command, outside the
  session's sandbox and approvals, when a person opened the changes. The host
  now switches off every configured filter (and refuses the diff if it cannot
  list them), has git ignore `.gitattributes` where it can (git 2.40 or
  newer), and also disables the global attributes file and hooks.
- A server can no longer read `.git` (its configuration holds remote URLs
  with credentials) through `read_workspace`; a FIFO, device or socket in the
  folder is refused instead of blocking a thread of the host forever; and an
  opened file is checked to be inside the folder, so a symlink swapped in
  while it is read cannot lead out (exact on Linux, narrower elsewhere).
- A terminal (`sven rc --terminal`) starts the account's login shell with a
  cleared environment (only `TERM`, `PATH`, `LANG`, `HOME`, `USER`,
  `LOGNAME` and `SHELL`; the profile restores the rest), so tokens and keys in
  the environment of `sven rc` no longer reach it. The shell is the passwd
  entry's, no longer `$SHELL`. On Windows the environment is still inherited.

## [7.9.0] - 2026-12-13

### Added

- **control**, **remote**, **cli**: a host started with `sven rc --preview` (and a hosted host) relays HTTP requests to the web servers on its loopback for the server, so a browser can show your dev server from a preview page: `proxy_http` (`request_id`, `port`, `method`, `path`, `headers`, base64 `body`) is made to `http://127.0.0.1:<port><path>` and answered with one `http_response` event carrying `status`, `headers`, base64 `body` and `truncated`, or an `error`. Redirects are returned, not followed; `host` is always `127.0.0.1:<port>`; compression is not asked for; at most 1 MiB up and 4 MiB down, 30 s, 16 requests at once; no WebSockets. Such a host says `preview` among its capabilities. While the flag is on, anyone who can use your account in the browser can reach any web server on this machine's loopback. `sven_control::host_capabilities` takes a `HostOffers` (**BREAKING** for code that called it with a bool).
- **control**, **remote**, **cli**: a host started with `sven rc --terminal` (and a hosted host) runs shells for the server: `terminal_open`, `terminal_input` (base64), `terminal_resize` and `terminal_close` drive a pseudo-terminal in the served folder, and the host answers with numbered `terminal_output` events and one `terminal_exited` per terminal (also when it refuses: terminals off, more than 4 open). A terminal without input for 30 minutes is closed, and every shell is killed when the host stops. Such a host says `terminal` among its capabilities (`x-sven-capabilities`). While the flag is on, anyone who can use your account in the browser has a shell in that folder. New dependency: `portable-pty` (MIT).
- **control**, **remote**: a server can read the folder a host serves: `read_workspace` lists a directory, reads a file (256 KiB) or takes the working tree's `git diff` against a revision (default `HEAD`, 512 KiB, untracked files not included), and the host answers with a `workspace_read` event carrying the request's id. Read-only and confined to the folder: absolute paths, `..` and symlinks that lead out are refused, and `.git` is not listed. A host says `workspace-read` among its capabilities (`x-sven-capabilities`).
- **control**, **remote**: a server can name the mode a message's turn runs in (`mode` on `send_input`: research, plan, agent or chat), which the session keeps from then on, as `/mode` would set it without a message; a host says `mode` among its capabilities (`x-sven-capabilities`). A steering input does not change the mode of the turn it joins.

## [7.8.1] - 2026-12-13

### Fixed

- **mcp**: a session waits until every one of its MCP servers has answered (connected, failed, waiting for a sign-in, or retrying), not only until one listed a tool. Since 7.8.0 an account with nothing connected answered first with only the tools sven keeps from the model, so a session started before a slower server (an editor's) connected and never offered that server's preloaded tools.
- **mcp**: a connected server's tool schemas reach the model without `$schema` and without a `pattern` that uses a lookaround or a backreference. Hosted models compile tool schemas into a grammar that cannot hold those, and the provider refused every request that offered such a tool, so a conversation that named the app got no answer. The server still validates what it is sent.
- **rc**: a goal set with `/goal` in a conversation at rest asks for permission for its tool calls as its own answer. It asked as the answer before it, which the server had ended: the request was neither shown nor auto-approved, so every call needing permission in the goal's first answer waited the full 10 minutes and was then denied.

## [7.8.0] - 2026-12-12

### Added

- **control**: a host says `steer` among its capabilities (`x-sven-capabilities`), so a server can tell a host that takes `send_input`'s `steer` into the running turn from an older one that refuses it, and send a message typed during a turn as steering only to a host that says so.
- **tools**: `connector_find` and `connector_auth` let the agent ask you to connect an MCP server. The question is the consent, put to you in every approval mode with the server's host first and answered `accept` or `decline`; nothing is added, registered or opened before you accept, and a declined or failed attempt leaves no configuration entry, server or credential. Signed in to an account, the account's server finds and signs in the service (you decide on a page of the account's server, never the service's own page) and keeps the credential; otherwise sven adds the server from this machine as `/mcp add --local` does, for https addresses on the public internet. With nobody to ask, a headless run ends the call with `authentication_required`. Documented in `docs/reference/mcp.md` and `docs/reference/tools.md`.
- **vocab**, **acp**: a `Question` session event may carry a `link` (`{url}`): a page to open, answered `accept` or `decline`. A question without one is told exactly as before. `sven_vocab::LinkToOpen`, `LINK_ACCEPT` and `LINK_DECLINE`; `sven_tools_agent::QuestionRequest` gains `link` (**BREAKING** for code that builds one by hand: set `link: None`) and `chosen_option` moves there. The terminal's question dialog shows the whole address with its host and opens the browser only when you accept.
- **mcp-client**, **tui**: where the browser is elsewhere (SSH, a container) the agent's request to connect a server also asks you, in the session, to paste the address the browser ends on (`McpManager::offer_pasted_address`, `PersonPrompt::paste_address`); the question is withdrawn when the sign-in finishes another way. `sven_mcp_client::browser_may_be_elsewhere` and `over_ssh_with` are the one place that tells.
- **mcp-client**: `auth::discover` reads how a server signs in without registering a client or signing in; `connect` (`LocalProvider`, `AccountProvider`, `add_local`) is the seam behind the tools; `McpManager::allows_interactive_sign_in`, `set_page_opener`, `http_servers` and `server_offers`.

### Changed

- **tools-web**: the public-internet address rule (`public_net`) moved to `sven-http`.

- **jobs**: `jobs` `wait` returns as soon as the person writes to the session, saying that they wrote and that the job runs on, so the agent answers them instead of holding their message until a long command ends. The tool also tells the agent that it is told when a job ends.

- **cli**: **BREAKING** a run is headless only when it explicitly asks for one: `--headless`, or `--stdin` (which asks for input on top of the prompt and so is unattended by contract). A positional `PROMPT`, piped stdin and piped stdout no longer force headless mode: `sven "fix this"` now opens the interactive TUI with the prompt as its first message, and a script that pipes a task (`echo task | sven`, `cmd | sven --stdin "fix"`) must pass `--headless`. The flags that need an unattended run (`--goal-turns`, the sampling flags, `--approval manual`) follow the same rule; `--goal-turns` also takes `--interactive` runs. Migration: add `--headless` to every unattended invocation (`echo task | sven --headless`, `sven --headless "task"`); `sven map`, `tee` and `reduce` already start their children with `--headless` and are unchanged.

### Fixed

- **task**: tasks of one plan started at the same instant no longer fail before they run: `git worktree add` read the entry another `add` was still writing. Adding, removing and pruning worktrees are serialized, and each worktree is named by its own id.
- **mcp**: a session no longer waits out its whole wait for MCP tools (20 s) when its account's server offers only the tools sven keeps from the model (an account with nothing connected); it starts once a server has listed its tools.
- **rc**: a conversation whose background command still runs is no longer let go after 10 minutes without a message, or to make room on a full host: letting it go killed the command without anyone hearing of it. It is let go once its last command has ended and it has been idle for that long.

## [7.7.0] - 2026-12-10

### Added
- **auth**: signing in again from the same machine is the same computer at a server that keeps it (discovery `machine_identity`), so its folders and conversations stay, in an editor too. sven keeps a random id of its own in its state directory (`machine-id`, this user's alone) and sends the server, with the code redemption only (never in the link the browser opens), that id hashed with the server's address; no identifier of the hardware or system leaves the machine. A server that does not say `machine_identity` is sent nothing. `sven_remote::login::SignInOptions` (pacing and `MachineIdentity`) replaces the `Pacing` argument of `sign_in_with`.

## [7.6.0] - 2026-12-10

### Added
- **voice**: every build of sven has voice input, the static Linux build (the one `install.sh` installs on Linux) included: where sven has no audio library of its own, or it cannot open the microphone, it records through the system's recorder, PulseAudio's or PipeWire's `parec`, else ALSA's `arecord`, and says what to install when there is none. The static build used to answer "this sven was built without voice input". Features: `voice` (dictation, capture through the recorder), `voice-native` (also the system's audio library, cpal; in the default features); `sven-voice`'s `native`.

### Changed
- **remote**: a refusal from the server reaches the person with the server's own sentence. Every client call reads `{error, code}` from a non-success body into `ServerRefused { status, code, message }`, whose text is the server's sentence verbatim; `TokenRefused` (now with `server_said`), `ConversationNotFound`, `Busy`, `Disconnected` and `EnvironmentTaken` keep their meaning and carry the sentence. A 403 that carries a `code` (a feature that is off for the account) is no longer read as a refused token; a bare 403 still is. `ConversationsUnavailable` is now only a bare 404 with no `code` (a server older than the connected-computer conversations) and says so, not "older, or not turned on". **BREAKING** for code that builds `TokenRefused` by hand (it has a field now).
- **acp**: a refusal by the server in the host front (a feature off for the account, a conversation that is not this computer's, a busy conversation, a refused token) is no longer "Internal error". Its sentence is the error's `message`, under code `-32010` (`SERVER_REFUSED_CODE`) with `data: {code, status?}`; a refused token is ACP's `auth_required` with the same sentence. Only unexpected failures stay internal errors.

## [7.5.0] - 2026-12-10

### Changed
- **tool-registry**: `skill` is a core tool, offered in full from a session's first request under deferred disclosure; before, the prompt's skill list and the note on a mentioned app told the model to load a skill with a tool it had to find first.
- **tool-registry**, **executors**: a mentioned app is loaded whole while its tool definitions fit 96 KiB (`MENTION_BUDGET_BYTES`, replacing `MAX_TOOLS_PER_PREFIX`); an app beyond that is filled best match for the person's message first. Before, the first 40 tools by name were loaded, so an app with more (a knowledge server serves about 70) lost every `search_*` tool its workflows start with. `ToolRegistry::mention_activations` takes the person's message.
- **remote**: the note on a mentioned app lists its skills best match for the person's message first (3, the rest counted), each with the exact `skill(action="load", name=…)` call, and says a plain lookup needs no skill.

### Fixed
- **bootstrap**, **tools-agent**: `tools load` of a skill's name answers the call that loads the skill instead of "not a tool; did you mean <some tool>", `tools search` names the skills that match, and `skill load` of a tool's name points at `tools`; a skill loads by its command with or without the server or account prefix when only one fits, and an unknown name is answered with the nearest three skills, not every skill there is.
- **bootstrap**: `tools load` of a tool already in the list says "Already in your tool list" instead of "Loaded" again, and `tools search` and `list` no longer show loaded tools as still to load.
- **cli**, **rt**, **tools-fs**: `make check` passes again: a build without the `network` feature compiles (`DEFAULT_SERVER` was re-exported unconditionally), the browser build compiles (`JoinError::is_panic` exists there too), and the Windows check no longer finds an unused `tracing` (only Linux transcription logs).

## [7.4.1] - 2026-12-10

### Fixed
- **tests**: the end-to-end goal test (`25.03`) reads what the model was sent from the mock model's request log, since sven's logs no longer carry prompt text (7.4.0); it read the mock's debug line, which no longer holds the prompt, and failed the 7.4.0 release check.

## [7.4.0] - 2026-12-10

### Added
- **control**, **remote**: a host says `replace-history` among its capabilities (`x-sven-capabilities`), so a server that moves a conversation to it can tell a host that replaces its kept record of a session, and names its answers, from an older one without inferring it from `ask-every-tool`.
- **remote**, **bootstrap**: a hosted session's prompt tells the agent to offer a move of the conversation (`sven_suggest_move`, with `sven_places`) when the task needs a computer, and the two tools are offered in full from the session's first request (the model otherwise finds them among hundreds of connector tools listed by category only), both only when the server serves `sven_suggest_move`, which it does while its move offers are on. A session's prompt can carry sentences tied to a tool (`RuntimeContext::tool_prompt_notes`), added once its servers' tools are known. The remote-control guide says what a move carries.

### Fixed
- **remote**: `new_session` with `replace_history` drops the goal the host kept for the session, as it replaces the conversation; before, a conversation moved back to a place that never heard it closed got the old goal back when the session opened.
- **remote**: a hosted host's console header (`Connected to … as …`) no longer names the account, which the server shows as an email address and which a gateway log relays and archives; it is still shown by a host on its owner's own machine.
- **rc**, **tools**, **executors**: what a host writes to standard output, standard error and its tracing output, at any level, never carries a tool's arguments or result, a prompt or any message content; a hosted host's output is relayed into its operator's log, which is archived. A call's lines name its tool, its call id (which finds it in the stored conversation), how long it ran, whether it ended `ok` or in `error`, and the sizes of its arguments and result; a message, a host's answer, a failure, a goal note and a notice show only their size. Before, a call's line showed its first arguments (a search query, the start of a sub-agent's prompt, a command), a failed call its error text, and each message its first line, and at `debug` level the tools, the task tool and the mock model logged their arguments and the prompt. A kept conversation or goal that cannot be read is reported with where it failed, not the parser's quote of it. The wording of an error (which can echo the input) stays in the stored conversation.
- **cli**: the `minimal` build (`--no-default-features --features minimal`) and a build with no features compile again, with `sven tool`, `--orchestration` and the confinement flags (`--state-root`, `--allow-host`, `--deny-egress`, `--egress-proxy`, `--ca-bundle`, `--resolve`); before, all three were tied to the `network` feature by mistake. The confinement flags now live in `sven_frontend::isolation` (were `sven_acp::isolation`), and `make check/features` lints the `minimal` profile.
- **memory-sqlite**: a store waits up to 60 seconds for another writer's lock, and every transaction that writes takes that lock when it begins; before, the wait was 5 seconds, and ingesting, deleting a source and storing embeddings began as reads and failed with `database is locked` at once when another session committed in between, so sessions starting together on a busy disk could fail to open the store.
- **ci**: `--attach` decides whether an image or audio file goes to the model natively with the model the session runs, asked of its server as the session asks it; before, a local server configured without a model name was judged as a model with no name, not as the model it serves. Every provider sven builds from a configuration now comes from `sven_bootstrap::model_provider`.
- **tools-media**: a generated clip saved to an `output` path is copied through a private temporary file that is flushed and renamed whole, and removed when the copy fails; before, a failed copy left `<output>.part` behind. The output's directory is created when missing; before, the copy failed there.
- **model-drivers**: a video download that fails or is cut off leaves no partial file and keeps the clip already at that path; the finished clip is flushed to the disk before it replaces the old file. Before, the half-written `.part` file stayed beside it, and two downloads to one path shared it.
- **config**: a misspelt key under `tools.context` or under a `cost.prices` entry is reported as unrecognised when the file loads, and `sven config set` refuses it, as everywhere else in the file; before, both were accepted in silence and the value dropped. The keys every section recognises are now read from the section's own type, so a key added to a section can no longer be warned about as unknown.
- **model-drivers**: a provider wrapped by a request log or a run budget reports the sampling controls its server lists, as the bare provider does; before, both wrappers reported none, so document conversion with a request log or a budget lost them.
- **model-drivers**: the Anthropic, Google and Cohere drivers read a server-sent event whose `data:` field has no space after the colon, as the format allows and the OpenAI-compatible driver already did, and a stream ends at a transport error instead of being polled again.
- **image**, **session-store**, **model-drivers**: an inline image or audio data URL whose base64 payload has whitespace around it is read: it is fitted for the model, recorded in a trajectory and sent over the D-Bus transport, as its size was already read; before, those three refused it as invalid base64. Every reader of a data URL now shares one parser (`sven_vocab::DataUrl`); a tool image is still carried on the session event stream only with the `;base64` marker.
- **tools**: `context_grep` on a directory handle returns matches from every file up to `limit`; before, once the first files had used about half the limit, the rest of the directory was not searched.
- **document**, **sdk**, **harness**, **workspace**: a converted document and its manifest, a harness checkpoint (`--checkpoint-out`), a trajectory and its images, and a proposed skill are flushed to the disk before they replace the old file, so a power loss leaves the old file or the new one, never an empty or torn one; secrets, ATIF trajectories and joined clips already were. Every file sven replaces whole is written through `sven_roots::write_atomic`: the temporary file is a hidden `.<name>.tmp-<pid>-<n>` that no two writes share, it is removed when a write fails, and the file's directory is created when missing. A chunk payload is still not flushed: it is a cache written on every new chunk.
- **sdk**, **harness**, **kernel**: a harness run hands its host each item checkpoint (`HarnessRun::on_item_checkpoint`, `sven harness run --checkpoint-out`) and each publication (`on_publish`) before the work after the item or task starts: the dispatch that recorded it holds its effects, such as the next item's first model call, until the host's sink has returned (`RuntimeBuilder::with_dispatch_barrier`, `sven_kernel::DispatchBarrier`). Before, the sink ran beside the run, so a run killed while an item's checkpoint was still being flushed to the disk had no checkpoint of that item and did not resume at the item it was on.
- **sdk**, **ci**: a fork's replay (`Engine::fork`) and `--rerun-toolcalls` run a recorded call only with a tool a session of the same configuration offers: a tool `tools.disabled` names, or `tools.only` leaves out, is not run, and the fork is refused with `UnknownTool`. Before, both built their tools without that policy, so a replay ran a tool the recorded session never had, writing into the fork's tree before the fork was refused. Both now build their tools through one `sven_bootstrap::detached_tool_registry`.
- **cli**: `sven tool list` and `sven tool call` offer the tools an agent session of the same configuration is offered, built as the session builds them, except those that act on a session's own state, which a tool now declares itself (`sven_tool_api::Tool::needs_session`: `system`, `task`, `plan_tasks`, `set_subagent_policy`, `jobs`, `context`, `ask_question`). `join_videos` is now offered there, and `models`, `model_schema` and `run_model` with a sign-in, and the document tools read a PDF in a confined worker when `ocr.isolate` asks for it; before, `sven tool` kept a tool list of its own that had fallen behind the session's. Its `shell` runs no background commands, as nothing outlives the call.
- **chunks**: a chunk payload torn by a power loss (it is not flushed to the disk) is repaired the next time its content is recorded, whether or not the index kept its record; before, a payload file that existed was trusted and never rewritten, so that evidence stayed unreadable for the life of the store. A payload is checked against its digest at most once per open, so recording new content costs no `fsync` and no extra read.
- **rc**: a folder's host (`sven rc --serve-local`) ends by itself once no client has been connected for 30 seconds and none of its conversations is answering (running, or waiting for a decision on a call), and on SIGTERM, SIGHUP or SIGINT; either way it lets its server know, so the next host for the folder attaches at once instead of being refused for 45 seconds. A signed-in host used to run until stopped by hand. `--serve-local` started by `--acp` belongs to that session and ends with it (`sven_tools_exec::lineage`); an editor that wants the host to outlive its own processes starts `sven rc --serve-local` itself, as a session of its own, and finds its socket with the new (hidden) `sven rc --endpoint`.

## [7.3.0] - 2026-12-09

### Added
- **auth**: `sven auth login --json` signs sven in for a program that does it for the person (an editor): JSON lines on standard output (`open`, `code`, `message`, `signed_in`, `error`) and the pasted code on standard input; the sign-in is the one `sven auth login` runs and is saved in the same place.

### Fixed
- **acp**: a client of the host front is told the host's slash commands as soon as it has a running host (on connecting, joining a host that finished starting, or signing in), not only once it opens a conversation, so an editor can offer them after `/` from the start.
- **rc**: a folder host that was not signed in when it started starts on a sign-in made since (`sven auth login`, in a terminal or by an editor) when the next client connects, instead of telling it "signed out" until it goes idle.
- **remote**: a server that lets this computer start, list or pick models for no conversations of its own (it answers 404: older than that, or not turned on for the account) is said to plainly (`sven_remote::ConversationsUnavailable`), instead of a bare "404 Not Found".
- **rc**: a folder host whose saved sign-in the server refuses (revoked, expired, or another server's) tells its clients they are signed out and why (`sven.host` `signed_out` with `reason`), instead of that it failed, so an editor offers to sign in again; `sven_remote::TokenRefused` is exported.

## [7.2.1] - 2026-12-09

### Fixed
- **rc**: a signed-in folder host (`sven rc --serve-local`) connected to its server before it answered any client, so an editor waited on the server and gave up when it was slow or unreachable. It now connects in the background: a client is answered at once (state `connecting`), joins the host once it runs, or is told why it did not start (`failed`, with the reason); `sven_acp::front::HostProgress`, `SignIn::progress`.

## [7.2.0] - 2026-12-09

### Added
- **remote**, **acp**: `sven rc --acp` serves the Agent Client Protocol on standard input and output for the program that started the host, which supervises it and takes part in its conversations while they stay open in the server's interface: `session/new` starts a conversation at the server, `session/list` lists the host's, `session/load` replays one from the server's shared document, `session/prompt` posts the message to the server and resolves when its turn ends, and turns written elsewhere reach the client too. A client asking for `_meta["sven.events"]` gets sven's events whole (`sven/session_event`, `sven/user_message`, `sven/host_event`, `sven/history`); `sven/models` answers the server's model catalogue, and `sven/set_model` names the model a session's next messages go with (`RemoteClient::send_with_model`). A prompt's pictures and `file://` links are uploaded to the conversation and sent as the message's attachments, and the host's slash commands reach the client (`available_commands_update`, or whole as `sven/host_event`) when a conversation is opened. Without a sign-in the front offers the auth method `sven`: `authenticate` runs sven's own sign-in with the client opening the page (`sven/auth/open`) and, for a pasted code, answering `sven/auth/code`, then saves the sign-in and starts the host (`sven_remote::login::Terminal::show_link`). The host's own lines go to standard error in this mode (`sven_remote::console`). `sven_remote::HostLink` lets a program running a host observe every command and event it handles and send commands through its router (`HostOptions::link`).
- **remote**, **control**: a host lists (`GET conversations`) and starts (`POST conversations`) the conversations of its own environment, and reads the server's model catalogue (`GET models`); a message a host sends names a `request_id`, so a retried post starts no second answer, and the server's `message_id` (the turn's `answer_id`) comes back from `send_to_conversation`.

- **remote**, **control**, **acp**: an agent's question in a host's session is put to a person instead of being answered "no user is available": the `Question` session event, answered first from anywhere by `answer_question` (`ControlCommand::AnswerQuestion`) or a client's `sven/question/answer`; unanswered for ten minutes it gets nobody's answer.
- **remote**, **acp**: a front renames a conversation, sets its auto-approve, deletes it, answers again, edits a message, reads its cost, fetches its files and searches the list through the host's server (`sven/conversation/*`, `sven/files/read`, `session/list` `_meta.sven.q`; `RemoteClient::update_conversation`, `delete_conversation`, `regenerate`, `edit_message`, `conversation_cost`, `conversation_file`, `search_conversations`).
- **rc**: on Linux and macOS a folder's host outlives the editor that asks for it: `sven rc --acp` connects to the one running for the folder through a private local socket, starting it detached (`--serve-local`) when there is none; every client shares it and may stop it (`sven/host/stop`); one never signed in ends seconds after its last client.
- **remote**, **acp**: a client lends the host's sessions its tools while it is connected (`sven/environment/tools`, `HostLink::set_environment_tools`): an MCP server added to every session opened afterwards, idle sessions reopened when the set changes, withdrawn when the client goes.
- **acp**, **voice**: dictation through the host front (`sven/voice/start`, `stop`, `cancel`, events as `sven/voice/event`), on the microphone of the machine sven runs on, transcribed at the host's server.

### Changed
- **install.sh**: the install script installs the newest release of sven, whatever its major version (it stayed on 4.x after 5.0.0), comparing versions by number, so running it again updates sven; `SVEN_VERSION` still installs one release. When GitHub cannot be read it says so, instead of that no release is published.
- **voice**: dictation (microphone capture, phrase windowing, Ogg/Opus encoding, transcription) moved from `sven-tui` into the new crate `sven-voice`, used by the terminal UI and the host front alike; no change in behaviour.
- **acp**: `agent-client-protocol` 0.10.4 (schema 0.11.4), in which listing and loading sessions are stable.

## [7.1.0] - 2026-12-06

### Added
- **control**, **remote**, **tool-registry**: a server names the connected apps the person mentioned in a message (`mentioned_connectors` on `send_input`: `name`, `account`, `tool_prefix`); at that turn the `connectors` tools there are that start with a prefix are loaded into the session once, as if the person had loaded them (append-only, deduplicated, restored by a snapshot), bounded to 40 per prefix and 32 prefixes, with no `tools` search; a tool a server adds later under the prefix needs a new mention (`sven_tool_api::mentions::MentionedTools`, `TurnExecutor::with_mentions`, `RuntimeContext::mentioned_tools`), and that turn's message ends with a note of the apps named and the names and descriptions of the skills they serve, never changing the person's own text. A `tool_prefix` names one whole account (it ends in `__`); any other is ignored. Absent, nothing changes; an older host ignores the field.

### Changed
- **mcp**: a tool result with structured content reaches the model once, as its JSON, and text that is only that data again (the specification's copy for text-only clients) is not sent twice, so a following call gets exact ids and values and the model does not read the same data twice; any other text, such as a digest, a notice that the data is partial or the explanation of a failed call, is kept after it. The data is bounded like all tool output (`agent.tool_result_token_cap`). A result without structured content is passed on as before; images, audio and resources are kept.

### Fixed
- **remote**: the note that follows a mention describes only the skills the connected server serves under the app's prefix; a skill a cloned repository ships under that command is no longer named as the app's. The note no longer says the app's tools are loaded unconditionally: they are loaded when the app is connected, and the rest is found with a tool search.
- **executors**: a mention is spent by the turn it was made in even when that turn's state names its own tools (or has none); before, it stayed queued and loaded the app's tools into a later, unrelated turn.
- **mcp**: a server that cannot announce changes has its prompts listed again with its tools every ten minutes; before, only its tools were, and a prompt it added or changed was never seen while the connection lived.
- **tools**: `run_model` saves a file under the extension of what the model made when the `output` path's extension names another type: MP3 speech asked for at `line.wav` is `line.mp3`, so a decoder is never handed MP3 bytes under a WAV name. The path written is the one answered.
- **tools**: `run_model` no longer offers `transcribe` and `audio`, which neither the sven service nor a provider of its own runs; they are refused before anything is sent, with the operations that run. A recording is read by a chat model that takes audio.

## [7.0.0] - 2026-12-05

### Added
- **trajectory**, **skills**: a step whose `skill` call loaded a skill carries `extra.sven.skill` (`sven.skill.v1`): the skill's command, its declared version, its `origin` and `skill_md_sha256`, the SHA-256 of the `SKILL.md` bytes loaded, so a run is reproducible and comparable by the skill revisions it ran under. `validate_trajectory` checks the record. The sdk's `AgentState` is version 6 (it keeps the loads across a resume; older states still read).
- **workspace**: every discovered skill and command says where it was found (`SkillInfo::origin`, `SkillOrigin`: system, home, project, a directory above either, or served by the host), so a host can make policy about kinds of skill.
- **memory**: a unit has an append-only evidence log (`append_unit_evidence`: outcome, verdict strength, trajectory, environment fingerprint; `Permission::RecordEvidence`) and a state its host decides (`set_unit_state`, `Permission::Curate`, against the lifecycle revision read with `unit_lifecycle`). A unit an agent wrote, or one imported, becomes active only while the newest verified verdict says it helped; retired is final. The conformance suite holds every adapter to it; `sven-memory-sqlite` stores it in schema version 2, which a database from before is migrated to.
- **skills**, **sdk**: agents can propose skills without changing any session. `SkillProposeTool` (`skill_propose`, classified as writing a file) writes a proposal into a directory the host chose, which is never a skill root, with frontmatter sven writes from the description alone; the host reviews proposals with `proposed_skills` and activates one into a skill root (`activate_proposed_skill`) or discards it (`retire_proposed_skill`). `SkillOrigin::Proposed` marks a listed proposal.
- **memory**: the `semantic_memory` tool takes `annotate` and `annotations`: a memory is annotated with a kind, a text and the passages of it that support the note, and its annotation log is read back with the passages quoted as untrusted text. Adding an embedder to a space that already holds notes embeds those notes into the new generation, in bounded batches, so recall by meaning finds them without remembering them again.
- **config**: `skills.origins` keeps only the skills found in the kinds of place it lists, for every session the configuration builds (the terminal's, `sven rc`'s, headless runs).
- **sdk**: `EngineBuilder::skill_origins` keeps only the skills of the kinds a host allows (`sven_sdk::SkillOrigin`); a skill of another kind, such as one in a directory above the project, is neither listed nor loadable.

### Changed
- **workspace**, **sdk** (**BREAKING**): `SkillInfo` (also `sven_sdk::workspace::SkillInfo`) has the new `origin` field; code that builds one by hand sets it.
- **workspace** (**BREAKING**): `load_skill_content_from_disk` is replaced by `load_skill_from_disk`, which returns the body with the digest of the bytes it was parsed from (`LoadedSkill`) and bounds the read itself instead of trusting a size looked up before it.

### Fixed
- **model-drivers**: an OpenAI-compatible server's answer to a request with `stream: false` (one `chat.completion` object) is read whole instead of failing the turn as cut short; the content type decides how a body is decoded.
- **frontend**: a conversation's title is asked of the session's own configured model and, failing that, named locally; the terminal no longer sends the first message to the public OpenRouter endpoint for a title.

## [6.2.0] - 2026-12-03

### Security
- **network**, **task**: the egress proxy, whose URL may carry the workload's credentials, stays off command lines, which every user of the machine can read. `--egress-proxy-file FILE` reads the URL from a file that can be private to the user, and a sub-agent gets its parent's proxy as the first line of its stdin (`sven acp serve --egress-proxy-stdin`, `sven_bootstrap::task_tool::confinement_proxy`) instead of as a flag (`confinement_flags` no longer writes it). A host that starts sven with `--egress-proxy` and credentials should pass `--egress-proxy-file` instead.

## [6.1.0] - 2026-12-03

### Added
- **shell**, **jobs**, **remote**: background commands. `shell` with `background` returns at once with a job number and output buffer while the command runs on; the new `jobs` tool lists, shows (with the end of the output), waits for or stops them, and stopping one kills its whole process group. A session keeps at most 8 running and the last 32 ended, and they end with the session. Under `sven rc` a job's end is sent upstream as the `job_ended` event, so the server can start a turn on it and the conversation stays responsive during long work. `sven_tool_api::jobs::JobTable` is the table, held by the session's owner (`RuntimeContext::background_jobs`): the `sven rc` session, the terminal's session through every rebuild (`SessionOptions`), and an sdk `Agent` across its turns.
- **sdk**: `REPAIR_EXCERPT_BYTES`, `DEFAULT_MAX_REPAIRS`, `default_first_byte` and `default_stream_idle` are exported, so a host that sizes or bounds its requests reads sven's own values instead of keeping copies.

### Changed
- **sdk**: a correction turn resends a long rejected answer as its head and tail with the omitted length between them (at most `REPAIR_EXCERPT_BYTES`), not whole, so each repair costs a bounded part of the context; the agent's record keeps the answer whole.
- **share_file**: a long share says it is still at work (`ShareFileTool::with_progress`: "sharing NAME (SIZE), Ns so far" every 30 s), as a document conversion says how far it is.
- **share_file**, **remote**: a share is declared as one (`?origin=shared` on the conversation's files), so a server that knows shares counts them apart from the person's own attachments and answers bytes it already holds under the same name with that file; nothing is uploaded twice. `RemoteClient::share_to_conversation` does it; `upload_to_conversation` stays for a terminal's attachments. A server that does not know shares ignores the parameter.
- **shell**, **config**: a shell command runs until it ends, or until the person stops it, unless a limit is asked for: `tools.timeout_secs` and `tools.max_timeout_secs` now default to `0`, no limit, where they were 30 s for a call that named none and 1800 s at most. A call may still pass `timeout_secs` (`0` for none), and a configured default or ceiling still applies. A build, a test suite or a long download is no longer killed by sven's own clock. `ShellTool::limit_for` says which limit applies.

## [6.0.0] - 2026-12-01

### Added
- **control**, **remote**, **bootstrap**: a server names the OCR model the person prefers with each input (`ocr_model` on `send_input`); from that turn on `document_convert` reads with it when the call names no model, ahead of `ocr.model` (`sven_tool_api::preference::PreferredModel`, `ConfigOcrModels::preferring`, `RuntimeContext::preferred_ocr_model`). Absent, the session's choice stays; blank clears it; an older host ignores the field.
- **tools-fs**, **remote**: `share_file` makes a file downloadable by the person: in a session of the sven service it becomes a file of the conversation, shown with a download link and passed to models by its handle. One regular file per call, up to 5 GiB; a folder is packed into an archive with the shell first (the tool says how). A container the server provisioned (`sven rc --login-file`) may share any file of its machine except beneath `/proc`, `/sys`, `/dev` and the start credential's directory (`ShareReach::Machine`); a person's own computer and a hosted host share only the conversation's own directory (`ShareReach::WorkingDirectory`, new `HostOptions::share_reach`). Offered to hosted hosts too.
- **control**, **remote**: `notify` may name the answer the server began for the turn it starts (`answer_id`, as on `send_input`); `sven rc` runs that turn as the answer, so its events and tool approval requests carry it and a conversation that approves its owner's tool runs approves them. Absent, as from an older server, the turn names none.
- **vocab**, **control**, **remote**, **sdk**: a notice can come from another agent session of the same person (`NoticeFrom::Peer`, `origin: "peer"` on `notify`): it is framed as a peer's message that grants nothing, shown as `[sven:peer]` headless, and the host says `peer-notice` among its capabilities. `Turn::Notice` gains `from` (absent on the wire for the system's own).
- **lineage**: every sven runs under a keeper that ends whatever the run started, however it detached, when the run ends (Linux).
- **session-model**, **ci**: a conversation file's `## Tool` envelope holds the call's argument text as the model wrote it (`"arguments": "<text>"`, replacing the parsed `"args"` object), so a conversation read back sends each call as it was; the headless runner writes the section from the filed reply.
- **model**, **turn**, **vocab**, **drivers**: the dynamic system suffix is gone: `TurnRequest::dynamic_suffix`, `CompletionRequest::system_dynamic_suffix`, the `dynamic_suffix` parameter of `stream_turn`, `stream_turn_attributed`, `estimate_request_tokens` and `PromptManifest::describe`, `PromptManifest::dynamic_suffix_sha256`, the `system/dynamic_suffix` context block, the ledger's `dynamic_suffix` section and every driver's merge of it. Nothing set it once instructions became appended notes; the system prompt is now the same for every request of a segment.
- **executors**, **session-store**, **vocab**: `SessionEvent::ReplyFiled` (a reply as filed), `NoteFiled` (a runtime note filed as a user-role message) and `ContextRewritten { segment, cause }` (a request whose system prompt, tools or history do not extend the thread's previous one); a history rebuilt from events uses them. A conditional instruction is announced once as an appended note, not in the system prompt. A trajectory keeps each call's argument text and the server's `sampled` record, so a session resumed from it sends the same history byte for byte, and each request's step records the server's `brain.history`.
- **turn**, **executors**, **model**: a model's reply is kept exactly as it arrived (`sven_vocab::SampledReply`: text, reasoning, each call's argument text, a server's `sampled` record, the finish) and every later request sends it back unchanged: no JSON repair, no `{}` for arguments that do not parse, no early end of a call at its first closing brace, no trimming of reasoning, no think block moved out of the text, no `<invoke>` markup pulled out of it. A call whose arguments are not a JSON object runs nothing and is answered with the parse failure; a call the output limit cut is answered as cut; calls are in the order the model wrote them. A reply cut off mid-stream (a stop, a deadline, a cancel) is not filed: a user-role `[aborted: <reason>]` note is, where an assistant message holding the partial text used to be. `agent.history_as_generated` is gone (it is the only behaviour now). `StreamedTurn` holds `reply`, `tool_calls` and `arg_errors`.
- **sdk**: `Method::<serde_json::Value>::with_schema(schema)` gives a method a JSON Schema known only at run time: it is the request's response format (the provider constrains decoding to it) and the shape the prompt describes, in place of `Value`'s, which allows anything. A typed method keeps its return type's schema; the answer is parsed, not validated against the schema (a postcondition can).
- **cli**: `--interactive` runs the TUI with `PROMPT` as its first message, for a person who watches the agent and types corrections. The TUI's sessions now send what a headless run of the same prompt sends: `--append-system-prompt`, the sampling flags (`--temperature`, `--top-p`, `--top-k`, `--seed`, `--logprobs`, refused in the TUI before) and `--run-timeout`'s time line (`sven_frontend::agent::SessionLaunch`, a new argument of `kernel_session_task`). A session started with a prompt is named after it, so no model request is made for its title.
- **tui**: the saved trajectory marks each user turn a person typed with `extra.sven.origin` `human` (`sven_vocab::turn::HUMAN_ORIGIN`); the turns the command line gave carry none, a loaded trajectory's turns keep theirs, and a subagent's turns (its parent agent's) carry none.

### Fixed
- **remote**: a file uploaded to a conversation is no longer read whole into memory: it is opened once (no symbolic link followed at its end, no wait on a pipe), checked to be a regular file on that descriptor, hashed and streamed from it with its length (`UploadSource`), so a file of gigabytes uploads and a swap at its path cannot change what is sent. The time allowed grows with its size, for the bytes and for the server's check of them, where it was 300 s and 30 s for any file. A file declared and not completed is taken back from the server (`DELETE conversations/{id}/files/{file}`), so a failed or abandoned upload holds none of the person's room. The media type comes from one table (`sven_tool_api::files::media_type_of`, which `sven_mcp_client::files::media_type` now is) and is the one the publisher was given.
- **document**: a document worker that cannot start (the environment refuses to run it, e.g. outside a hosted or full sven cloud environment) is reported as `DocumentError::WorkerUnavailable`, whose message tells the agent to have the user run the function from a hosted or full sven cloud environment. It was reported as `not a readable document`, which blamed the document.
- **model-drivers**, **bootstrap**: `task` sub-agents running side by side no longer each get the whole remaining run budget, which together could take the parent past its bound. Each sub-agent is handed a share (`RunBudget::reserve_child`: half of what nothing else holds), and the share is held while it runs. When it ends, what it reported spending is charged and the rest is released; a sub-agent that reports nothing is charged its whole share.
- **document**: a conversion no longer sends `temperature` to a model the server lists no sampling controls for (brain's OCR models decode greedily and refused every page with `unsupported_parameter`); a server that lists nothing is sent temperature 0 as before. `ModelProvider::listed_sampling_controls` reports what the server itself lists, `ServedModel::sampling_listed` whether it did.
- **turn**: a tool call whose arguments repeat the same block over and over is stopped as a loop (`tool-call loop:`) and the reply asked again once with a note, as a reasoning loop is. The repetition detector watched only reasoning, so a model that fell into a loop inside a call's arguments (`"1", "normal! A ..."` pairs written until the wall clock ended the run) was cut off only after a whole run's time; it takes six copies of a block in a call, against three in reasoning, because structured text repeats on purpose more often.
- **install**: `make install` as root with no `sudo` (a container whose only user is root) builds the package when needed and installs it with `dpkg -i`; it used to stop and ask to run it as a user first, which such a container has none of. Under `sudo` it still installs the package already built and builds nothing.
- **sdk**: `Agent::trajectory` carries each reply's reasoning on the reply's step (`reasoning_content`). The agent's record was folded from observation events, which carry no reasoning, and the export passed none, so an SDK trajectory never held a reasoning model's reasoning. The record now takes each run message's reasoning from the kernel's thread where both hold the same message.
- **turn**: a reply's reasoning is complete when its first tool call begins, as it is when its text begins (`ThinkingComplete` before `ToolCallStarted`). It was completed only at the end of the stream, after the call, so a saved trajectory filed the reasoning of a reply that called a tool as an agent step of its own after the call's step, and a trajectory had more agent steps than model replies.
- **model**: a provider's error text is shown without control characters (`sven_model_drivers::server_text::printable`): a refused request's body and a stream's error message used to reach the terminal as sent, so a compressed body printed as binary garbage and a server could write terminal escape sequences. Line breaks and tabs stay; a body that is mostly not text is shown as its length.
- **tui**: `--append-system-prompt` and `--run-timeout` were silently ignored by the TUI.
- **config**: a `model:` section naming a provider entry lays exactly what it sets over that entry, even a value equal to the field's default: `cache_tools: true` over an entry whose model holds `cache_tools: false` was lost (and so were `cache_system_prompt`, `cache_conversation`, `cache_images`, `cache_tool_results` set to `true` and `extended_cache_time` set to `false`). The section is read as a typed patch (`ModelSection`, every field optional), with no JSON round trip that could fail and leave the section unapplied without a word.

### Removed
- **cli**, **team**, **commands**, **tui**, **vocab**: `sven team` and the team collaboration commands are gone: the `sven-team` crate (shared task board, team config, `sven team list|status|create|start|cleanup|definitions|init|watch`), the hidden `--team-name`, `--team-role` and `--teammate-name` options, the `/approve`, `/reject`, `/agents` and `/tasks` slash commands, the TUI team picker (`Ctrl+A`) and `SessionEvent::CollabEvent` with its `CollabEvent` payload. Nothing in the kernel emitted the event; a stored conversation holding a collaboration entry still opens, the entry is skipped.

### Changed
- **prompt**: the system prompt names no tool. Its Guidelines carry one generic `### Tools` block (use the available tools as appropriate, with the fewest steps and tool calls that give a correct result); the mode sentences, the Skills, Subagents and Knowledge Base sections and the Active Instructions announcement no longer name `shell`, `read_file`, `edit_file`, `write_file`, `grep`, `skill`, `task`, `search_knowledge`, `list_knowledge`, `ask_question` or `plan_tasks`. Each tool's own description carries its advice (`shell`: builds, tests, git, `timeout_secs` for long runs; `grep`: read only the relevant ranges). Under deferred disclosure, the index of tools not loaded is in the `tools` tool's description, not a `## Deferred Tools` section, and the token ledger counts it under `tool_schemas`. The `orchestration` and `tool_index` prompt sections are gone. `PromptContext` and `AgentRuntimeContext` lose `core_tools`, `tool_index` and `orchestration`; `sven_turn::prompts::CoreTools` is removed, and `tool_discovery::index_section` is now `index_listing`.
- **profile**: `compact/3`: the compact system prompt says "write that file" instead of naming `write_file`.
- **config**: `sven_model_drivers::config::settle` and `Config::settle` take the `model:` section as written (`Option<&ModelSection>`, `None` when the file has none) instead of a `model_configured` flag. `ConfigDocument::section` reads one top-level section as a type.

## [5.9.2] - 2026-11-20

## [5.9.1] - 2026-11-19

## [5.9.0] - 2026-11-18

### Added
- **tools**: `Config::tools.launcher` (`Option<Vec<String>>`, set in code by an embedding application, never read from a configuration file) makes the `shell` tool start `program args... bash -c <command>` instead of `bash -c <command>`, in the call's working directory, with the same environment, process group, timeout and cancellation, output and footer; the exit status is the launcher's, so an application can run a model's commands in its own sandbox. A launcher together with `tools.confine` is refused when an engine is built (`EngineBuilder::build`), and a `shell` tool holding both refuses every command. A fork replays its shell calls through the engine's launcher, as a live call runs. Not supported on Windows (refused, not ignored).

## [5.8.0] - 2026-11-18

### Added
- **sdk**: `model::time_notice` is re-exported, so an application that reads a recorded request's messages back as history can remove the time-left line each request ends with (`without_time_notice`), which the history never stores.
- **sdk**: `config::CommandConfinement` is re-exported, so an embedding application can confine the `shell` tool of an engine it builds (`Config::tools.confine`) to the tree it runs a model's commands in, as a served run is.
- **cli**: a headless run sets how every model request (sub-agents included) is sampled and asks for the sampled tokens back: `--temperature`, `--top-p`, `--top-k`, `--seed` and `--logprobs`, the SDK's `RunOptions::sampling` and `want_logprobs` for the command line. Before, only `model.temperature` reached a headless run, so its trajectory could carry neither a seed nor token ids and log-probabilities. The controls go through the same refusal and recording as the SDK's (`extra.sven.sampling_honoured`); a value out of range, or a flag on a run that is not a headless prompt run, exits 2 before anything runs.

### Changed
- **sdk**: a fork's `RecordedState::workspace` is optional. A recording that kept no digest of the tree at its step (a mid-run step of a run that kept only its final change) is made with `RecordedState::observed(transcript)`, and its fork is held to every replayed observation and the transcript; a recording with a digest is held to it as before. Code that read the field as a `String` reads an `Option<String>`.
- **model**: a sampling control is honoured, refused, or knowingly sent best-effort, never silently ignored. A provider declares the controls it honours (`ModelProvider::sampling_controls`; per driver in the registry, plus what a server names in its model listing's `supported_parameters` or `capabilities`): every OpenAI-protocol server temperature and top-p, brain, Google, Cohere and D-Bus all four, Anthropic all but the seed. A run that sets another (a `seed` or `top_k` to a generic OpenAI-compatible server) fails before sending with a typed error naming it (`CallError::SamplingRefused` in the SDK), unless `model.sampling_best_effort: true`: then it is sent, the run warns once, and the trajectory records it under `extra.sven.sampling_unhonoured`. `extra.sven.sampling_honoured` lists the controls that took effect, and the requested seed is recorded as the seed in effect only where it is honoured.

### Fixed
- **sdk**: a fork replays a call whose recorded arguments are not JSON as the runtime answered it (`The call was not run: the arguments ... are not valid JSON ...`, or the truncation answer), instead of refusing the fork with `ForkError::ArgumentsNotJson`, which is gone; `fork::unparsed_refusal` and `fork::truncated_refusal` give those answers. In a repair of examined attempts these calls were 56 of 127 refused forks.
- **sdk**: a fork compares observations without trailing whitespace on both sides: a result ending in a newline, recorded without a repeat note and replayed with one, no longer refuses the fork.
- **sdk**: a fork compares an `ls -l` listing without its owner and group columns, the account the sandbox ran the command as: a recording made in a sandbox that runs the agent as another user than the replay no longer refuses every fork whose transcript listed a directory.
- **sdk**: an agent driven through several runs keeps the token ids, log-probabilities and usage of every request on its step. A call the machine answered itself (refused by the gate, not approved, not loaded) or one a stopped run left open put a result in the kernel's thread that no observation announced; the agent then judged its events lost and took every earlier run's requests off their steps. The turn executor now emits a `ToolCallFinished` (an error) for every call it answers on the machine's behalf, a stopped run answers its open calls with why they did not run, and a run that does lose events replaces only its own part of the record. `Usage::tool_calls`/`tool_errors` count answered-without-running calls as errors.

## [5.7.0] - 2026-11-17

### Added
- **tools**: every tool call may carry a few words of intent ("List the files in the project root"), an optional argument each tool's definition now offers and the registry takes off again before the tool runs. It labels the call wherever steps are listed: the terminal's tool row (before the command, dimmed), and the remote host's description of the call, which a server shows. Calls that differ only in their intent are the same call to stall detection and the repeated-result note. A tool with a parameter of that name keeps its own, and the compact profile's tools offer none. The definitions cost ~16 tokens more a tool.

## [5.6.0] - 2026-11-17

### Fixed
- **rc**: a stop names the answer it stops (`cancel_session`'s `answer_id`): the host stops only the turn running it, or drops the message waiting as it, and does nothing for an answer that already ended, so a second click or a page that had not caught up never stops the next turn. A stop from a server that names none stops the running turn, as before.
- **rc**: a turn whose ending never reached the host no longer keeps it busy for good: once the agent has rested past the hold limit, the host ends the turn itself and answers what waits.
- **rc**: messages steered into a turn that is then stopped before it took them are answered next, each its own, instead of ending unanswered.

## [5.5.1] - 2026-11-16

### Changed
- **changelog**: every release lists what it changed: the sections of 4.2.3, 4.2.5, 4.5.1, 4.15.1, 4.15.2 and 5.1.0 to 5.5.0 were empty, an entry of 4.2.5 was filed under 4.2.4, and 4.6.0 appeared twice.

## [5.5.0] - 2026-11-16

### Added
- **agent**: `--profile compact` (`agent.profile: compact`, also in a harness document and `Config::agent.profile` in the SDK) runs a session on a small, fixed request for small-context models: a short system prompt, compact definitions of `read_file`, `write_file` and `shell`, and the conversation, without the tool index, skills, memory, knowledge, todo, task and context tools or MCP servers. A one-line task's request is about 280 tokens. The tools behind it are the ordinary ones, so approval, audit and execution are unchanged; a trajectory records the profile it ran under.
- **media**: the `models` tool says what each model's licence allows of commercial use, where the service states it, and `commercial_use: true` leaves out the models whose licence does not allow it (those whose licence is not stated stay). Asked to use only models it may use commercially, an agent uses it.
- **sdk**: `EngineBuilder::audit_log` names the file every session's audit trail goes to.

### Fixed
- **sdk**: an engine built through the SDK sends the configured `agent.system_prompt` (a per-agent role still wins) and no longer offers skills and sub-agents found in the host user's home directory unless the application asks for them with `EngineBuilder::host_instructions(true)`. Project skills are unchanged.
- **sdk**: the documentation states where the audit log is kept by default.

## [5.4.0] - 2026-11-15

### Added
- **task**: a call a sub-agent runs can be stopped on its own, by the id the sub-agent gave it, as the parent's own calls can: the sub-agent is told that call was stopped and goes on, and so does the turn.
- **tui**: Ctrl+X in a sub-agent's session stops the call that sub-agent started last and has no result yet.

## [5.3.0] - 2026-11-15

### Added
- **turn**: one tool call can be stopped on its own while the turn goes on: the call ends at once, the model is told "cancelled: the person stopped this call while it ran", and continues. Stopping the turn still stops every call. It reaches a call from every frontend (`cancel_tool` on the control protocol, which `sven rc` honours and logs).
- **rc**: the host's log says what each call was asked (its model, operation, path or command, cut short and safe to print), how long a slow or failed call ran and the first line of why it failed, how each turn ended and how long it ran, and each approval with its outcome.

### Fixed
- **kernel**: a stopped turn always ends for the frontend that shows it, exactly once. A stop that came while a call's result was on its way, or while the model's final reply was queued, could lose the turn's end and leave the frontend waiting.

## [5.2.1] - 2026-11-14

### Changed
- **image**: an image goes to a model at a long edge of up to 2576 px, the most any current model reads, so a screenshot's small text stays legible to the models that read that much; a screenshot stays PNG while it is small enough.

## [5.2.0] - 2026-11-14

### Changed
- **image**: every image that enters a conversation (a tool's result, an attachment, a generated image) is fitted once to the size models read and encoded small: a screenshot, diagram or drawing stays PNG so its text stays sharp, a photo or rendering becomes JPEG. Generated images no longer travel at full size with every later request.
- **model**: a request carries at most the newest 4 images (fewer where the server takes fewer) and never more than 16 MB of them; each older image becomes a note that it is still a file of the conversation, to attach again when it is needed. A conversation with several generated images was refused by the service on every later step.
- **sven service**: what an agent sends the sven service, and a host's uploads of its sessions' events, go gzip-compressed once the service says it takes them; a server that refuses a compressed body is asked plainly from then on. Other providers are asked plainly, as before.

### Fixed
- **turn**: compaction keeps what each image showed and the handle or path to attach it again from, instead of dropping the images with the compacted part of the conversation.

## [5.1.0] - 2026-11-14

### Added
- **tui**: a paste longer than a message may be (100 KB) is attached as a file the message names, asking for it to be read in full; text typed past the limit is attached the same way. Up to the limit a paste goes into the message as written.

### Changed
- **rc**: a message is at most 100 KB of text, counted the same way by every client; a host refuses a longer one at once, with an error, so it never reaches the model.

### Fixed
- **agent**: a message that arrives while a turn runs is held and answered when the turn ends, in the order sent; it was dropped without a word.
- **tui**: an error no longer counts as the end of a turn, so a message sent after one waits for the turn to end instead of reaching an agent still at work.
- **rc**: a host acknowledges a command only once it can carry it out, so a host that stopped routing commands no longer acknowledges and loses them.
- **rc**: a turn's end is never lost when the server is slow to take a host's uploads; it waited forever, holding every later message behind it.

## [5.0.0] - 2026-11-14

### Fixed
- **confinement**: a confined session delegates: its `task` child is started inside the parent's Landlock confinement (same tree, own state root, the parent's egress policy), and the commands of the child's tools are confined like the parent's. `system` no longer adds MCP servers in a confined session, and the research profile no longer offers an unconfined `task`. New key `agent.child_executable` for embedders. Tests pin that no `/proc/<pid>` entry of any process is readable from a confined command or its grandchildren, and the confinement tests no longer depend on the host's coreutils.
- **headless**: a run refused before its session exists (no API key, a malformed `network` section, invalid goal terms, a piped conversation with no task, an unreadable `--system-prompt-file` or `--load-trace`) still exits as before (status 2 for a refused invocation) but writes a `startup_error` trajectory at `--output-trace` instead of nothing.

### Removed
- **web_search**: the `BRAVE_API_KEY` environment variable is no longer read, by `web_search` or `sven mcp serve`. Set `tools.web.search.api_key` (`sven mcp serve` also takes `--brave-api-key`, defaulting to that key). Without a key the tool's error names the key to set.

### Added
- **network**: a `network` section (`allow_hosts`, `proxy`, `ca_bundle`, `resolve`) and the flags `--allow-host`, `--deny-egress`, `--egress-proxy`, `--ca-bundle` and `--resolve` confine every HTTP client of a process except the model provider's: deny by default when a list is given, enforced at the connection layer (IP literals and redirects included), inherited by sub-agents, with readable refusals. See the new guide "Independent agents".
- **tools**: `http_request` sends one HTTP request with a chosen method, headers and body and streams the answer up to a limit (`agent` mode).
- **state**: `--state-root DIR` keeps a process's configuration, sessions, memory, audit log, worktrees, temporary files and `~` under one directory and reads no `/etc/sven` or user configuration, so concurrent agents share no file; new crate `sven-roots`, and `check/gates/confined-io` keeps crates from bypassing it or the egress policy.
- **cli**: `--disable-tool NAME` on the top-level command (as `tools.disabled`).

## [4.15.2] - 2026-11-13

### Security
- **media**: `run_model` asks the person about sharing data with a model only on the service's own refusal (HTTP 403 `data_sharing_not_allowed`) and only for a model id. An agent could get the refusal's code into an error of its own and put its own words in front of the person.

## [4.15.1] - 2026-11-13

### Changed
- **harness**: `--conversations` takes one JSON-lines file per run (a line per conversation, kept up to date as items finish, so a killed run keeps its finished items) instead of a file per conversation; an existing directory there is refused.
- **model-drivers**: a run that wants the model's own token log-probabilities asks a brain server, over HTTP or D-Bus, for its `policy_trace` and reads the prompt and generated ids, the log-probabilities and the temperature they were scored at from it; a training server's own spelling of the capture is read as well, and a response cut off at the output-token ceiling is marked so.

### Removed
- **ablation**: `export-fixtures` and writing labelled train, validation and test splits; the run records a consumer reads are documented in the ablation benchmarks guide.

### Fixed
- **turn**: a call's identity reported across several stream frames is merged, so the log-probabilities' kind and temperature are no longer lost.
- **sdk**: a probe of a seat without concepts is put outside the conversation, as documented, instead of counting as a reply that could unlock a fact.
- **build**: `make docs` and `make check/wasm` honour `CARGO_TARGET_DIR`, and `sven-model-drivers` builds for wasm32 again.

## [4.15.0] - 2026-11-13

### Added
- **document**: a document someone sent is read in confined worker processes (`sven document worker`): the session's own process never parses it. Workers run with no writable path and no TCP (Landlock; a kernel that cannot enforce it starts none), set hard memory and CPU limits before reading a byte, and are killed and replaced past a request's deadline.
- **document**: `document_locate` and `document_convert` take a conversation's file handle as source, name the Markdown after its source, and publish it back as a file of the conversation; a hosted host offers both, always isolated, each conversation working in a directory of its own.
- **document_convert**: past `ocr.confirm_above_pages` (20) pages that need OCR, it answers `needs_confirmation` with the counts and sends nothing until called with `confirmed: true` or fewer pages; a long conversion reports "page N of M" at most every 30 seconds.
- **media**: `run_model` asks the person before a model that may keep data runs (Allow once, Always allow this model, Deny), records an allowed answer with the service and runs again; a session nobody answers gets the refusal as the tool's answer.
- **tools**: a tool declares how long its own bounded work may take (`Tool::longest_run`), and the watchdog allows that long; `document_convert` declares six hours.

### Fixed
- **session-store**: a person's message that carried an image kept nothing in the saved session, its words included; its words are kept now, and the image is said to be left out.
- **remote**: a tool call the server denies tells the agent the server's reason (what to use instead) rather than only that it was denied.
- **remote**: a session's file tools reach the files sven keeps for its conversation (attachments, files fetched by handle, models' outputs), which no path tool could read; sven's own configuration stays refused.
- **remote**: only a working directory several conversations share is split per conversation; a host in its own container works across its workspace again.
- **document**: workers start inside a hosted host's confinement (they failed with EACCES), a page the model declines to read fails instead of keeping the refusal as its text, and a page of one flat tone costs no request.
- **ocr**: a provider's vision model named as the OCR model is set up from its listing, so it is no longer refused as not accepting images.

### Security
- **document_convert**: its record and errors name paths relative to the session's working directory, never the host's own layout.

## [4.14.0] - 2026-11-12

### Fixed
- **media**: an attachment the service holds is named by its file (`file:<id>`) in a video request while it is unchanged, instead of being sent inline, once for each use: a large picture used as a reference and as the first frame made a request too large for the service to take. The host records, beside each attachment it fetches, which file it is and what its bytes were (`.held.json`); one the agent changed is sent as it now is. A video's `inputs` and `references` also take handles of the conversation.
- **media**: a video model's own options are given by name (`provider_options: {"negative_prompt": "..."}`, as `model_schema` lists them) and reach the provider serving the model: a server that names the model's providers places them; for a router that does not, they go under each provider the model's endpoints name, nested where Google's are, and the request only to those. Giving them alone was refused, and a guessed provider name lost them without an error.

### Added
- **build**: `make install` installs this checkout's sven from its Debian package and is idempotent. As a user it builds the release package unless a current one exists and unpacks it under `PREFIX` (default `~/.local`), no sudo; under `sudo make install` it runs `dpkg -i` on the package already built and rebuilds nothing, so `target/` never gets root-owned files (`scripts/install-deb.sh`, spec `make test/package`). The remote installer stays `scripts/install.sh`.

## [4.13.0] - 2026-11-12

### Added
- **model-drivers**: every request a model driver sends names the agent and its version (`User-Agent: sven/<version>`), so a model service can tell which agent asked for what it made (a service that marks generated files can name it as the software that asked). Native builds only; in a browser the page's own fetch sends the browser's.

## [4.12.0] - 2026-11-11

### Added
- **media**: a video can start and end on images: `first_frame` and `last_frame` (in `run_model`'s video `params`), each a path in the working directory (sent inline) or a handle of the conversation (`mcp-file://files/<id>`, resolved by the service from its own files). The video model list says which frames each model takes (`frames: first_frame/last_frame`), reads them as images, and `model_schema` answers a video model's controls (duration, resolution, aspect ratio, sound, seed, frames) as an image model's are.
- **media**: a video model's own options (OpenRouter's `allowed_passthrough_parameters`) are listed (`options: ...`) and offered by `model_schema` as `provider_options`; given in `run_model`'s video `params` as `provider_options: {"<provider>": {...}}`, they are sent as `provider.options` beside any brain action, which they can never replace.
- **media**: a chat run asked for JSON (`response_format` in `run_model`'s `params`) is told when the service found the answer not to be that JSON, or could not check it against the schema; only an answer the service checked is taken as the JSON asked for.
- **media**: a chat run takes a PDF, a sound (wav, mp3, ogg, flac, m4a) or a video (mp4, webm, mov) in `inputs` for a model whose input includes it; `pdf_engine: "pdf-text"` gives a PDF as its text to a model that reads no files.
- **document**: a served (confined) run is offered `document_locate` and `document_convert`: both read the document and write the Markdown and its manifest only through the session's race-free scope, and the converter works on private copies, so a large or scanned PDF is converted page by page (and resumed from its manifest) in the hosted service too.
- **media**: a video's answer names the job that made it, and a later run continues that clip with `previous_job_id` in `run_model`'s video `params`, where the model sells continuations.
- **media**: a chat run against a provider of one's own (a bring-your-own key) sends `system`, `temperature`, `top_p`, `seed`, `stop`, `response_format`, `reasoning` and `pdf_engine` as given, and a PDF, sound or video input as its part; it sent only `max_tokens` and images, and dropped the rest silently. A parameter it does not know is refused.
- **media**: a speech run voices several speakers (`turns`: text, voice and delivery each) and speaks in a voice cloned from a sound given in `inputs` (with `reference_transcript`, and a picture of the scene), for a model that does; through the service and against a provider of one's own.
- **media**: an image run passes one provider's own options (`provider_options: {"<provider>": {...}}`, as `model_schema` lists them under `provider_options`) to that provider only, through the service and against a provider of one's own.

## [4.11.0] - 2026-11-11

### Added
- **tools**: `tools.preload: [names]` (and `--preload-tool NAME`, repeatable) starts a session with the named deferred tools loaded: offered in full from the first request, after the core tools, in the order listed, and never moved by later loads. An unknown or disabled name is warned about once and skipped. `agent.orchestration: plan` now preloads `plan_tasks`, so the "Parallel Work" paragraph no longer points at a tool the model had to load first (it never did: no sub-agents in 68 bench trials). Sub-agents do not inherit the list (`sven acp serve --no-preload`).
- **orchestration**: `agent.orchestration: plan` (or `--orchestration plan`) offers the agent `plan_tasks`. The model submits a task graph (briefs, owned files, acceptance criteria, dependencies, a verification command); sven refuses a graph with a cycle, an unknown dependency, an empty brief, too many tasks, or concurrent tasks that own the same files, then runs it as writing sub-agents in isolated worktrees, at most `orchestration_max_parallel` at once and in dependency order, integrating each finished change. The model gets one structured result (integrated, conflict, failed or skipped per task, with kept branches, reports, tokens and wall time) and the verification command's output; the children's trajectories are embedded. Default `off` changes nothing. See docs/concepts/orchestration.md.

### Fixed
- **rc**: a message sent while a turn is still running (one just stopped and still winding a long tool down) is queued and answered as soon as that turn ends; it was refused with "A turn is running" and lost.

### Security
- **rc**: a message the server marks `ask_every_tool` (sent by someone a conversation is shared with, answered on its owner's computer) puts every tool call of its turn to the server for approval, a read and a sub-agent's call included, whatever the tool's own policy; it never steers or is joined to a turn of another authority. Requests for approval name their answer (`answer_id`), so the server judges each by the turn it belongs to. `sven rc` says it honours this when it attaches (`x-sven-capabilities: ask-every-tool`).

## [4.10.0] - 2026-11-10

### Added
- **headless**: `--goal-turns N` runs the whole prompt, verbatim, as a standing goal's objective (a `/goal` line is read word by word, losing quotes and line breaks), and `--goal-check COMMAND` decides it. The run takes turns and exits exactly as a headless `/goal` run does; wrong use (turns outside 1 to 500, a check without turns, a `/goal` line as the prompt, an objective over 4000 characters, workflow features) exits 2 before anything runs.
- **headless**: a `--goal-turns` run writes its trajectory, every turn of it, where `--output-trace` names (it was refused, and benchmark harnesses need the trace).
- **task**: `isolation: "worktree"` runs a writing sub-agent in its own git worktree, started from a snapshot of the parent's working state (the parent's index and tree untouched). When the child succeeds its change is merged into the parent's tree, one child at a time; on a conflict nothing is applied and the child's branch is kept and named, as for a child that failed. Several writing sub-agents can run at once without overwriting each other.

## [4.9.0] - 2026-11-09

### Added
- **rc**: hosted sessions offer `task`: a sub-agent runs inside the host's confinement, held to its parent's tools, endpoints and model, which reach it on its standard input and never through its environment or a file.

### Changed
- **task**: a sub-agent ends with the session that started it, also when that session is killed.

## [4.8.0] - 2026-11-09

### Added
- **media**: `models`, `model_schema` and `run_model` run models of every modality, not only video: chat models reading images, image models making or editing a picture, text-to-speech models. Signed in to the sven service, what a model makes is a file of the conversation, shown to the person and passed to the next model by its handle (`mcp-file://files/<id>`), never copied through the session's model; elsewhere it is saved in the working directory. A generated image is shown to the session's model when it takes images. `run_model` takes `operation`, `inputs` (handles or paths) and `params`; video's own arguments move into `params`.
- **media**: with a provider of its own (`tools.media.provider`, e.g. an OpenRouter key), chat, image and speech run against that provider's APIs directly; raw speech is saved as WAV.
- **media**: a video made in a conversation of the sven service is that conversation's file too, answered by handle beside the local copy.
- **task**: `inputs` hands a sub-agent files by handle or path; it sees the images among them, its models' outputs belong to its parent's conversation, and the files it makes come back with its result.
- **attach_file**: takes a handle of a file of the conversation, fetched into `.sven/files/` and shown like a path.
- **rc**: hosted sessions offer `models`, `model_schema` and `run_model`, running models at the server with the host's own key.

### Changed
- **media**: sven's own sessions offer the media tools whatever their tool profile; before, only a project with debugger configuration got them. An embedding host's preset still gets them only with a key of its own.
- **acp**: a prompt's images reach the model as images.

## [4.7.1] - 2026-11-09

### Fixed
- **release**: sven builds on macOS and Windows again; 4.7.0 built only on Linux and was never published.

### Changed
- **harness**: a command gate that fails says why: the failure message (and a repair prompt's `failure.detail`) ends with the last line the command wrote to standard error, at most 300 characters.

### Added
- **harness**: new sample `samples/harnesses/ref2va`: a clip rendered from a character image by a video model and checked exactly (`sven media probe`), with no model turn: check tasks only, the render a trusted `sven media generate` that reattaches to its job or answers the clip already made.
- **harness**: a harness whose plan asks no model (check tasks only) runs without `--model` and `--model-endpoint`: a machine whose accelerators a video model holds needs no chat model beside it.
- **media**: `sven media generate` makes a clip with a video model: the request `run_model` makes (references, an action and its parameters, an exact size, a seed), as a command a script or a harness check runs with no model turn. The same request twice delivers the clip made the first time and submits nothing; a run killed while the server renders asks again under the same name and picks up the job the server still has.

## [4.7.0] - 2026-11-08

### Added
- **harness**: a package brings its toolkits as MCP servers, declared in `mcp.yaml` beside a served run's main workflow (a program in the package's `bin` or on PATH, literal environment, extra read-only directories, a timeout, allow or deny per tool). Each runs under the agent's confinement with a clean environment and no network, and the run's session requires it; the declaration can only narrow what a server reaches. `sven harness run` reads the same declaration, so an author runs it locally (unconfined there, like the rest of a local run).
- **mcp**: a host can confine a stdio server's command as it confines the agent's (`restrict_spawn`; a restriction that cannot be applied refuses the start), and can require a server (`required`), so a session waits up to the server's timeout for it to connect and offer a tool, and fails otherwise. Both are set by sven itself, never read from a configuration file.

### Changed
- **harness**: a step that names a server's tools makes that server required in its session, so the first step no longer races the server's start.
- **context**: every tool's result shrinks with age like a command's output: an MCP server's result (a toolkit's analysis of tens of kilobytes) is no longer resent whole on every later request, and a rebuilt history keeps more than its first line. What the model works from stays whole: an expansion, a skill, a tool's definition, its plan and a person's answer.

## [4.6.2] - 2026-11-08

### Added
- **rc, TUI**: a message sent while the agent works can steer the running turn instead of stopping it: the turn takes it after the tool call in flight, before its next step, and answers it from there. A steering message the turn ended without taking is answered next; after a stop it is not run. In the TUI, sending a queued message now steers (`Enter` or `f` in the queue panel); one that switches the model or mode still stops the turn. A server sends it as `send_input` with `steer: true`, and the session says `steered` when the turn took it.
- **mcp**: `sven mcp list --watch` stays connected and prints the tools again each time a server changes them, until Ctrl+C: what a running session sees.

### Changed
- **TUI**: messages queued while the agent works are sent together, as one message, when its turn ends (a message that switches the model or mode starts its own).
- **mcp**: a server's tool list is followed for as long as a session runs: a server that announces changes is followed on a `subscriptions/listen` stream, opened again whenever it ends and followed by a fresh listing, so a change made while it was down is still seen; any other server is listed again every ten minutes. A listing that says what it said before changes nothing the session holds.
- **rc**: a hosted session always discloses tools on demand, so connector tools that change leave what each request carries, and the provider's cached prefix, as they were.

## [4.6.1] - 2026-11-07

### Fixed
- **rc**: an image a person attaches to a message (PNG, JPEG, GIF or WebP) reaches a model that takes images as an image in their message, so it sees the picture without a tool to open the file (the hosted agent has none). The file is still saved in the working directory and listed for the agent's tools; for a model that takes no images it is only the file, as before.

## [4.6.0] - 2026-11-05

### Added
- **config**: `agent.transient_retries` (default 3) and `agent.transient_retry_delay_ms` (default 5000) set how often a turn asks the model again after a failure that may pass, and the first pause (later pauses triple). An embedding application that bounds a run by a deadline shorter than the default pauses (5 s, 15 s, 45 s), or retries on its own, sets the budget to 0 and gets the error at once.
- **media**: video generation and editing as two tools against any OpenRouter-compatible `/videos` API (a local brain, OpenRouter, the sven service): `models` lists what each model renders, its edits and its price per second; `run_model` generates or edits a clip and writes it into the working directory, `output` saving it at a path of the caller's choosing. A request is named by what it asks (provider, model, arguments, input clip), so the same request, now or after a restart, answers the clip already made and is never paid for twice; a failed one is asked again under a new name. Configured by `tools.media` (`provider`, `dir`, `timeout_secs`).
- **media**: `join_videos` and `sven media join` put MP4 clips one after another into one file by copying their samples (no re-encoding, no ffmpeg); clips encoded differently are refused by name, and each clip's sound is cut or padded to its picture so a film of many shots never drifts. `sven media probe` reads a clip's length, size, codec, frames and sound and checks every sample lies inside the file (`--seconds N --tolerance T`, `--min-seconds`, `--max-seconds`, `--require-audio`), for harness checks.
- **harness**: `sven harness run --media-endpoint URL --media-key-file FILE` gives a run's agents `models` and `run_model`; a served run gets them when its descriptor names `models.media_base_url` (optional; protocol version unchanged), generating with the run's token. New sample `samples/harnesses/short-film`: a planned shot list, each shot rendered and checked before the next, the shots joined in order by the executor.

### Changed
- **media**: generating video with the configured provider (by default this machine's sven sign-in) is offered only in sven's own sessions. A harness run, a served run and an SDK embedding get it only with a video API and key of their own, so a run for someone else can never spend this machine's credit. `models` and `run_model` are unreplayable in a fork.
- **cli**: the `Commands` enum moved to `src/cli/commands.rs` (re-exported; no change for users of `cli::Commands`).

### Fixed
- **xtask**: the file-size ratchet no longer counts a test module gated on `#[cfg(all(test, ...))]` as production code.

## [4.5.1] - 2026-11-05

### Fixed
- **build**: sven builds and its tests pass again on every profile and platform (the minimal and feature-off builds, macOS and Windows) after the confined-run changes.

## [4.5.0] - 2026-11-05

### Fixed
- **harness**: in a served run (`tools.confine`) the agent's file tools can no longer be raced into reading or writing outside the workspace. `read_file`, `write_file` and `edit_file` (and the worker's file digests, snapshots and publication reads) open each path with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)` beneath the workspace directory held open, so the kernel resolves the path and a confined background process that swaps a directory for a symlink between a check and a use gains nothing (`PathScope::race_free`, `PathScope::open`); the deny rules judge the descriptor that was opened. A relative symlink that stays inside the workspace keeps working; an absolute one is refused. `find_file`, `grep`, `attach_file`, `document_locate`, `document_convert`, `context` and `gdb` take a path to something that is not this process's own open file and are not offered in a confined run. A command that starts its own session still outlives its call (inside the same Landlock domain). Ordinary `sven` is unchanged. New `sven_image::load_image_bytes`.

### Added
- **harness**: `sven harness work` confines every command the agent's shell starts with Linux Landlock, in the one container the worker also runs in. A command reads, writes and executes in the run's workspace and a private tmp (`TMPDIR`); reads and executes in the package's `bin`, the directories of the worker's `PATH` and the system program, library and certificate set; and reaches nothing else, so the run's login, the package's gate scripts and data, the scratchpad and the worker's own scratch are unreadable to it. Every TCP connect and bind is refused, and signals and abstract unix sockets are scoped to the command's own tree. Gates and the worker's own operations stay unconfined, and the worker keeps its memory private (non-dumpable). A kernel without Landlock ABI 6 (Linux 6.12) refuses the run instead of running it partly confined, and delegation (`task`) is not offered in a confined run, since a delegated child is an unconfined sven process. The confinement is set by sven itself (`ToolsConfig.confine`, `ShellTool.confine`), never from a configuration file; the rules are built in the parent before the spawn and only two async-signal-safe system calls run in the child. Shared with `sven rc --hosted` through `sven_tools_exec::confine` (`SYSTEM_READ_ONLY`, `keep_memory_private`); that behaviour is unchanged.
- **harness**: `sven harness work` accepts a package as a plain tar archive of a package directory (`package_format: "tar"` in the run descriptor, with `harness`, `skills` and `bin` naming paths inside it), as well as a serialized bundle; v1 servers and workers keep working. The archive is unpacked read-only into the run's private directory (regular files and directories only; absolute paths, `..`, links and devices refuse it; 10,000 entries and 256 MiB at most), `bin` goes first on the `PATH` of the commands the run's shell and gate tools start (set on each command, never on the worker's own environment), and an input value `{"package": "<path>"}` becomes the absolute path of that entry of the package.
- **remote**: a server can tell a session something with `notify` (`session_id`, `event: {kind, text}`, `start_turn`): a job finished, a file arrived. The host files it as the host's word - a `User`-role message whose first line names its sender, never a `System` message (a driver keeps only the last one as the system prompt) and never the person's - and announces it as the new `SessionEvent::Notice`. It starts a turn only when `start_turn` is set, and one that arrives while a turn runs is held until it ends. Traces file it as a `system` step labelled `notice`; `sven_sdk::Turn::Notice` carries it in transcripts. New kernel event `Event::Notice { notice, start_turn }`, effect `Effect::RecordNotice { thread, notice }` and `RuntimeHandle::notify`; the reactive agent takes it at rest, every other machine ignores it. **Migration**: an exhaustive match on `Event`, `EventKind`, `Effect`, `EffectKind` or `sven_sdk::Turn` needs the new variants.

## [4.4.6] - 2026-11-04

### Added
- **goal**: standing goals. `/goal <objective>` sets a goal the session keeps working toward, turn after turn, until it is done, blocked, paused or out of turns (`--turns N`, default 20); `--check "<command>"` names a command whose pass is the only thing that completes it. `/goal` shows it; `pause`, `resume`, `clear` and `check` steer it. A supervisor in the reactive agent decides after every turn: the same blocker three turns running or three turns without progress blocks the goal for the person, and a stopped or restored goal comes back paused. The model reports with `update_goal` and, only when the person asks it to word one, sets a goal with `set_goal`. Works the same in the terminal, `sven rc` (kept across restarts; a server asks how it stands with `report_goal`), `sven rc attach --tui`, headless runs (exit 0 completed, 4 out of turns, 5 blocked, 6 paused, 2 for a line used wrongly), editors (ACP) and the SDK (`Agent::goal`, `AgentState::goal()`). Every change is a `GoalUpdated` session event. The protocol is model-checked (`formal/tla/Goal.tla`) and the policy proved (`formal/lean/Sven/Goal.lean`); see `docs/guides/goals.md`.
- **remote**: a server can attach files to a message (`send_input` attachments); `sven rc` fetches each through the server's MCP endpoint, checked against its digest, into `.sven/attachments/` and tells the agent where it is.
- **mcp**: `sven mcp serve --listen ADDR --token-file PATH` serves sven's tools over Streamable HTTP to a client holding the bearer token, and `sven_mcp_client::ForwardedTool` offers a served tool under its own name, so a harness can run its agent's tools in one process and its gates in another.
- **mcp-client**: files over MCP (the experimental file transfer extension): a local path the model passes to an `x-mcp-file` argument is uploaded out of band, a file URI is fetched and kept only when it matches its digest, and the model never sees a transfer URL. What a host adds to a server's requests in `_meta` (`request_meta`) goes on every tool call too; `sven rc` names the conversation in `sven/session`.
- **skills**: skills the signed-in server offers as MCP resources (`skill://`) join every session's, below every other source.
- **harness**: `type: file` inputs, `publish:` steps that keep a task's outputs with a checkpoint, `retry: never`, packages that carry their skills and scripts, and `sven harness work`, the worker of a run a server serves (`sven_control::work`).

### Changed
- **remote**: a host keeps only the conversations in use connected: one nobody has written to for 10 minutes is released (its record kept, its next message opens it again), and a host with 32 open makes room for a new one by releasing the one idle longest. A conversation whose turn runs, a tool or an approval included, is never released.
- **remote**: every answer is named: a server names the answer it shows for a message (`answer_id` on `send_input`) and `sven rc` names it again on every event of that answer, so an answer the person stopped never ends or fills the next one, however late its last events arrive. A message sent right after a stop waits for the stopped turn to end (ten seconds at most); one sent while a turn runs is refused with a note instead of being lost.
- **machines**: the reactive agent ends the person's turn itself when it comes to rest, and ends a stopped turn itself, exactly once, whatever was in flight; the turn executor reports a cut-off reply's text as `TextComplete`.

### Fixed
- **machines**: stopping a turn whose model reply had already arrived ended it with nothing at all, so a server waited on an answer that never ended.
- **ci**: the release waits for the experimental aarch64 (glibc) and Windows builds before publishing, so their files are no longer missing when they finish late (v4.4.5 shipped without the aarch64 build); their failure still never blocks a release.

## [4.4.5] - 2026-11-04

### Security
- **ci**: release and CI workflows are read-only except the job that publishes a release, and every third-party action and `cross` is pinned to a commit.
- **remote**: a server can open at most 32 sessions at once on one `sven rc` host; the command stream no longer drops when TCP splits a character or a line end.
- **remote**: a confined `sven rc` session's file tools are also kept out of sven's data directory (the person's chats and traces) and `~/.config/sven` on every platform; the gdb tool's `connect` resolves its ELF through the session's scope.
- **remote**: what `sven rc` prints from the server or a model (a message, a tool name, an error, an attached transcript) shows escape sequences instead of passing them to the terminal; `sven rc` keeps its memory, which holds its key, from its own tool children (`PR_SET_DUMPABLE`); a sign-in printed with `{:?}` no longer shows its key.
- **web**: `web_fetch` reads at most 4 MiB of a response body (after decompression) and returns at most 100000 characters whatever `max_chars` the model asks for; the public-only resolver also refuses Azure's wire server, Alibaba's metadata address and the 6to4 relay range.
- **remote**: `sven rc`'s file tools no longer write what a program run later in the working directory executes outside the confinement: `.git` (hooks, configuration) and sven's own configuration files are refused at any depth.
- **gdb**: with `tools.gdb.allow_host_commands: false` (`sven rc` without `--wide-access`) the `gdb` tool runs only an allow list of target-debugging commands; `target remote | PROG`, `file` + `run`, `set logging file`, `dump` and host-file `monitor` commands, which the old deny list let through, are refused.

### Changed
- **remote**: the sign-in code pasted into `sven auth login` is masked as it is entered: the terminal shows its first and last ten characters, as the server's page does.

### Fixed
- **verify**: an HTTP verifier reaches its URL again: it built reqwest's default client, which has no TLS provider since the crypto library was unified, and panicked.

## [4.4.4] - 2026-11-03

### Fixed
- **sven**: builds on Windows again: the sandbox container's egress relay is Unix-only, and without gethostname the default machine name is `sven` (`sven auth login --name` names it).
- **tests**: the suite runs on macOS, where the user configuration lives under `~/Library/Application Support`, and builds on Windows, where the tests that need Unix are skipped.
- **ci**: the lint job installs the wasm32 target that `make check` builds for.

### Changed
- **sven**: a smaller process. One crypto library is linked rather than two (TLS is rustls with ring only; aws-lc is gone), the voice upload builds its own form rather than linking a table that guesses a type for every file extension, and a process runs at most four async workers rather than one per core. An idle hosted host goes from 23 threads to 5 and its start-up relocations from 129k to 125k.
- **sdk**: `sven-http` is the one way sven builds HTTP clients (`client_builder`, `client`); it installs the TLS provider once per process, so a program using sven's crates as a library needs no setup of its own. `ensure_crypto_provider` is for code that has a library build clients itself.

## [4.4.3] - 2026-11-03

### Fixed
- **remote**: one conversation of `sven rc` can no longer hold up another. The host handed each command to its session and waited when that session was not taking them, so a session stuck in a long step stalled every other conversation on the host. Commands are now handed over without waiting: a session that stops taking them is stopped, its conversation is told to send its message again, and its next command starts it afresh; one that died is started again.
- **mcp**: the MCP manager never waits on whoever watches its events. A surface holding the event receiver without reading it stalled every connection and disconnection once its queue was full; notices are now dropped for a watcher that does not keep up, and `McpManager::tool_changes` counts tool changes in a way no slow watcher can hold up or lose. `SessionController::follow_mcp_tools` follows that count and takes no receiver.

## [4.4.2] - 2026-11-03

### Fixed
- **mcp**: an MCP server over HTTP that is slow to answer its first requests (one still starting, or a route compiled on its first request) is reached. Discovery that went unanswered fell back to `initialize` on the same connection, where the late answer to discovery was taken for the answer to `initialize` and the server was reported unreachable for the whole session. Such a server is now connected again with `initialize`, as a stdio server that refuses discovery already was.

## [4.4.1] - 2026-11-03

### Fixed
- **remote**: a session of `sven rc` (and so every hosted conversation) offers the tools of its MCP servers, the connected accounts' among them. It opened before a server had listed its tools and never took them afterwards, so the discovery tool found none: a session now waits up to 20 seconds for them as it opens, and takes a server's tools whenever it lists them later. `SessionController::follow_mcp_tools` keeps a session's MCP tools current for a surface that shows no MCP events of its own.

## [4.4.0] - 2026-11-03

### Added
- **sven**: `harness run` and `harness resume` take `--progress auto|json|text`: `text` is a readable log of each task, its tools, gates, repairs and retries; `auto`, the default, picks it on a terminal and keeps the JSON lines otherwise.

### Changed
- **remote**: `sven auth login` signs in with the browser and a one-time code bound to this terminal (OAuth authorization code with PKCE over a loopback redirect, RFC 8252), or with a link and a pasted code on a remote or headless machine (`--no-browser`, SSH, or no browser to open). The short typed code of the device flow is used only with a server that predates it. `sven_remote::login::sign_in` takes a `no_browser` flag, `sign_in_with` a `Terminal`, and `RemoteDiscovery` gains optional `authorization_endpoint`, `token_endpoint` and `code_display_uri`.

## [4.3.1] - 2026-11-02

### Added
- **remote**: a tool's returned images (a PNG from `read_file`) now reach clients of `sven rc` with its result, as base64 on the `ToolCallFinished` event (at most 4 per result, 4 MiB each; a larger one is left out and the result says so).

### Fixed
- **remote**: a hosted session with connected accounts searches their tools instead of being sent every one of them on every request.

## [4.3.0] - 2026-11-02

### Added
- **mcp**: signed in to a sven account, `sven mcp add NAME URL` and `/mcp add` add the server to your account: you finish its sign-in in any browser signed in to sven, the sign-in stays with your account, and its tools reach every session of yours through the `connectors` server. `--local` (or a header, env or client of your own) keeps it on this machine.
- **mcp**: `sven mcp add NAME URL --client-id ID --client-secret SECRET` signs in with an OAuth app of your own, for a server that lets nobody register (GitHub's).
- **tui**: `/context` opens a panel showing everything a request carries against the context window: a grid of one-percent cells by category (system prompt, tools, skills, memory, messages, thinking, free space, reserves), and, with a model that names no window, each category's share of the request.

### Changed
- **tui**: a toast wraps onto up to four lines instead of cutting its text at one.
- **mcp**: `sven mcp add` and `/mcp add` say first where the server goes (your sven account, or a named file on this machine) and see it through to a connection. A server that needs an OAuth sign-in is signed in to at once, also when it goes to a local file; before, the shell only said to run `sven mcp auth`. The sign-in link is always printed on a line of its own (in the TUI shown in the pager, where `y` copies it) as well as the browser being opened, and `open_browser` no longer prints to stderr. The shell waits until an account server connects. `/mcp add --local` keeps a server on this machine from the TUI too.
- **mcp**: a server configured on this machine hides the same service connected through your account (matched by the connector name or URL that account tools carry in `_meta`), so the model never sees its tools twice; the project, user and system configuration, then the account, are the tiers, highest first. `sven mcp list` shows the servers on this machine and your account's `connectors` apart.

### Fixed
- **cli**: adding an MCP server that needs a sign-in no longer prints the MCP SDK's internal "worker quit with fatal" error before the sign-in starts; with `-v` it is still shown.
- **tui**: every turn sent from the interactive session carries the system prompt again; a turn sent from an idle TUI went out without it (no identity, guidelines, project context or skills). Headless runs were not affected.
- **mcp**: adding a server that lets nobody register (GitHub's) no longer opens the browser on an error page with a made-up client id; it stops before the browser and says what works.
- **mcp**: a sign-in record from an older release (no token endpoint) no longer makes `sven mcp add NAME URL` silently write a local file; it says to run `sven auth login` again or use `--local`.
- **mcp**: a stored MCP sign-in that cannot be read for want of the network no longer starts a new sign-in; the server shows as failed and is retried. A refused access token is still refreshed before a sign-in is forgotten (pinned by tests).

## [4.2.6] - 2026-11-02

### Added
- **mcp**: `mcp_servers.<name>.tools` says what sven may do with each of a server's tools without asking: `allow`, `ask` (the default) or `deny`, by tool name or `"*"`. A tool the server marks destructive still asks under `"*": allow`.
- **mcp**: signed in to a server that offers connected accounts (`sven auth login`, `sven rc`), every session gets the ones allowed on that computer as the MCP server `connectors`, reached with short-lived tokens traded for the machine's key (the key never goes to the endpoint); hosted hosts too. `tools.only` takes an entry ending in `*` to admit one server's tools.
- **mcp**: `sven mcp add` and `/mcp add` add a server (a URL, or a stdio command) to a configuration file and check it at once; `sven mcp remove` and `/mcp remove` take it out. No more hand-editing `mcp_servers:`.
- **mcp**: `sven mcp list`, `sven mcp auth SERVER` and `sven mcp logout SERVER`. Signing in works from any terminal, over SSH and from a container too: paste the address the browser ends on. In the TUI, `/mcp logout`, `/mcp enable` and `/mcp disable` work (they were listed but did nothing), the sign-in link is shown beside the browser, and a server's changed tool list reaches the running session. A headless run reports MCP servers that need a sign-in with a `[sven:mcp]` line instead of saying nothing, and a server that refuses its sign-in asks for a new one instead of failing.
- **remote**: `sven rc --login-file PATH` signs in from a single-use start credential (a YAML file with `server` and `start_credential`), so a container started by a server runs an ordinary `sven rc` without a device grant. The credential is traded once for a token kept in memory only; nothing is written to disk. `sven rc` now also stops cleanly on SIGTERM.

### Changed
- **providers**: every OpenAI-protocol driver (`openai`, `openrouter`, `portkey`, `litellm`, `cloudflare`, `vllm`, `sven`, `brain`, `ollama` and the rest of the registry) is one client, `OpenAICompatProvider`, configured by its driver registry entry (default base URL, whether a base URL is required, locality, gateway headers and option rewrites). The `OpenAiProvider` type is gone from `sven-model-drivers`; an embedder builds `OpenAICompatProvider::openai(model, api_key, base_url)` (`api_key: None` sends no credential). A registry driver that needs no key now sends the key when one is configured.
- **mcp**: the MCP client speaks the current protocol revision (2026-07-28) as well as the earlier ones, follows every page of a server's tool and prompt lists, runs requests to one server side by side, and gives the agent a tool's whole result (images, audio, embedded resources, resource links, structured results), where before only its text arrived. sven's own MCP server (`sven mcp serve`) also answers both revisions and sends audio as audio.
- **mcp**: signing in to an OAuth-protected MCP server checks the issuer of the authorization response and binds the token to the server (RFC 9207, RFC 8707), registers through a Client ID Metadata Document where the server accepts one (`oauth.client_metadata_url`), and forgets a sign-in when the server's authorization server changes. Sign-ins now live in `~/.config/sven/mcp-oauth.json`; each OAuth-protected server asks to be signed in to once more after upgrading, and the old `mcp-credentials.json` and `mcp-client-info.json` are removed.
- **tls**: HTTPS connections (model providers, web tools, MCP servers, sign-in) trust the operating system's certificate store instead of a list built into sven, so a company or proxy certificate authority installed on the machine is trusted too. A system without CA certificates installed (`ca-certificates`) can no longer reach HTTPS servers.

### Fixed
- **providers**, **turn**: a conversation with more images than the server takes per request no longer fails the turn. Discovery reads `max_images_per_request` and `max_image_pixels_per_request` from a served model's `/models` entry (`ModelProvider::image_limits`); when the images exceed a stated limit the request carries the newest images that fit and replaces each older one in place with a short text note, while the stored conversation keeps every image (`sven_model::sanitize::limit_images`). Pixel totals come from the image headers (PNG, JPEG, WebP, GIF), never a full decode; an image whose size cannot be read counts as over. A refusal that names an image limit sven was not told is logged, never retried.
- **sven-sdk**, **sven**: a harness conversation's trajectory records what its model was actually given. The user turn that carries a task's `attach` files is a step with its text and images, an image a tool returned stays in the tool's result, and `agent.tool_definitions` lists the tools the conversation's requests offered, not every tool of the run. Images are ATIF image segments whose path is `images/<sha256>.<ext>`, stored once next to the trajectory files (`--conversations DIR`, `--trajectory FILE`; `HarnessRun::trajectory_images`, `write_trajectory_images`, `ConversationUpdate::images`); an image that cannot be kept (audio, an unsupported type, a remote URL) is named as such in the step, never dropped silently.
- **providers**: an `openai` provider pointed at a local server or proxy now asks it what the model accepts, like every other OpenAI-compatible provider; it took every model for text-only and refused image attachments.

### Security
- **tools**: `tools.only` and `tools.disabled` now hold for the whole session: an MCP server's refreshed tool list cannot bring back a tool they removed, and a call to an excluded name is refused.
- **remote**: `sven rc --hosted` and `--container` no longer start or reach MCP servers named in their configuration.
- **mcp**: MCP OAuth tokens are written readable by their owner only, replaced atomically, and under a lock so sven processes running at once never lose each other's tokens.

## [4.2.5] - 2026-10-30

### Changed
- **install**: the installer installs into your own `~/.local/bin` and never asks for `sudo` (root still installs into `/usr/local/bin`). When that directory is not on your `PATH` yet it is added, once, to your shell's startup file (zsh, bash, fish, or `~/.profile`), and the installer checks that a new terminal finds `sven`, saying what to do if it does not. `SVEN_NO_MODIFY_PATH=1` leaves the startup files alone.

## [4.2.4] - 2026-10-30

### Fixed
- **install**: a `SVEN_INSTALL_DIR` that does not exist yet is created first, with `sudo` when needed. On macOS this failed with `/usr/local/bin/INS@...: No such file or directory`, because macOS's `install` never creates its destination.

## [4.2.3] - 2026-10-29

### Fixed
- **turn**: a model stream that goes silent past the idle limit is asked again with the transient backoff, instead of failing the turn.

## [4.2.2] - 2026-10-29

### Added
- **harness**: `sven harness run` and `resume` take `--model-role ROLE=provider/name` (repeatable), so a workflow whose tasks name model roles (`agent.model`, a task's `model`) runs from the command line with one model per role on the same endpoint. A role the workflow names but the flags leave unmapped, or a mapped role it does not name, is refused before any model is asked. `HarnessPlan::model_roles()` lists the roles a plan names.
- **headless runs**: a run with a time limit (`--run-timeout`, `agent.max_run_timeout_secs`) tells the model how much of it is left. Every request ends with one line, `Time: 12 of 58 min used, 46 min left; leave time to verify and finish.`, appended to the newest message only, so the cached prompt prefix is untouched, and never stored in the session or trajectory. A subagent with its own limit is told its own time. Measured motivation: nearly every failed task on a local 27B model was a timeout after exploring for the whole budget.

### Fixed
- **providers**: a harness run (and `sven replay`) on a hosted model the model cache does not know yet lists the endpoint's models before the first turn instead of in the background, so a vision model on OpenRouter is sent the images `read_file` and `attach_file` produce instead of being taken for text-only.
- **harness**: `--api-key-file` is read once, as documented, however many `--model-role`s there are; each role re-read it, which blocked forever on a key fed through a FIFO that holds it once (so nothing the run starts can read it later). A key file inside the workspace is refused before it is opened.
- **turns**: a model stream that goes silent past the stall watchdog's idle limit ("stale connection") is retried like a dropped connection instead of failing the run; one failed a live benchmark run five minutes into its design.
- **turns**: a generation the provider broke off mid-stream (`finish_reason: error`, which OpenRouter sends when the upstream provider fails) is retried like a dropped connection instead of failing the run; a live CAD run lost its cross-check, and 0.41 USD of work before it, to one. A content-filter stop still fails.
- **harness**: a harness trajectory's `final_metrics` are the sums of its conversations' steps, as ATIF defines them: `total_prompt_tokens` now includes the cached part (it reported only the uncached tokens, 63 165 of the 298 909 a live run read), and `total_cached_tokens` and `total_cost_usd` are filled in. `sven harness run --json` reports `usage.cached_tokens` and `usage.cost_usd` beside the input and output tokens.
- **providers**: on the OpenAI wire (OpenRouter, vLLM, brain and the other OpenAI-compatible drivers) a tool result's images and audio go in one user message after the turn's tool results, naming the call they came from, and each `tool` message carries text only: providers refuse an array there (DeepInfra, SiliconFlow and Novita answer "Input should be a valid string"), which failed every turn after a tool returned an image.
- **tools**: an image or audio a tool returns (`read_file` on a PNG, `attach_file`, an MCP tool) reaches the conversation with the tool's text instead of being dropped there, so a vision model sees what the agent opened; a model that does not accept images is still sent the text only.
- **providers**: the input modalities a local server states for its model in `GET /models` (`architecture.input_modalities` or `capabilities`) are read by the start-up probe, so a vision model on brain or vLLM is sent images without an `input_modalities` setting. `ServedModel::input_modalities` and `sven_model::catalog::served_input_modalities` carry them.

## [4.2.1] - 2026-10-29

### Fixed
- **tests**: the SDK's deferred-tools test and the basic suite's token ledger expect `find_file` among the deferred tools, where 4.2.0 moved it, not among the core tools; `make test` and `make test/e2e/basic` pass again.

## [4.2.0] - 2026-10-29

### Removed
- **model catalog**: sven no longer bundles a model list. `crates/model-catalog/models.yaml`, `prices.yaml`, `yaml_catalog()` and `sven list-models --catalog` are gone; a model's limits and price are what its endpoint serves, never a built-in guess.

### Changed
- **`/model` completion**: lists the models of every configured provider like the web model selector: grouped by provider then maker when nothing is typed, fuzzy-ranked when typed, each row with name, maker, context window and `$in / $out` per million tokens when served, the current model marked. Stale or missing provider caches are refreshed in the background.
- **model catalog**: the cache of served models (in memory and `~/.config/sven/model-cache/<provider>.json`, 24 hours) is the catalog. Every driver that lists models records a successful listing in it (OpenAI-compatible providers, anthropic, google, cohere, D-Bus) and a failed listing is an error, never invented entries; a hosted provider with a stored key is also refreshed in the background when its file is stale. `static_catalog()` is now `served_models()`, `ModelCatalogEntry` limits are `Option` (unknown, not `0`), and `/model` completion and `switch_model` list the served models of all providers. `provider/model` for a model no endpoint is known to serve resolves as written.
- **cost**: `cost.prices` is followed by the `pricing` an endpoint serves (OpenRouter shape, USD per token as decimal strings, read as per-million-token prices) instead of the empty bundled table; a model with neither still has an unknown price. `cache.ttl_secs` is optional, since no endpoint serves one.
- **auth**: `sven auth login` signs in to the hosted sven service (`https://sven.swedishembedded.com`) unless `--server` names another; `--server` is no longer required.
- **providers**: `sven` is the hosted sven service (`https://sven.swedishembedded.com/v1`), no longer an alias for a server you name: `sven auth login` to it stores its key as the `sven` provider's, so `sven list-models` lists what it serves with prices, `--model sven/<model>` uses one, and `web_search` searches through it; `sven auth logout` forgets the key. Another sven server is still `provider: sven` with its `base_url`, and the stored key is never sent there.

### Added
- **web_search**: searches through the sven service when one is known, billed to its account: the server `sven rc` signed in to (hosted conversations and connected computers), or a `providers.sven` entry with a `base_url` and a key. sven posts the query to `<base_url>/search` with that key. `tools.web.search.provider` (`auto`, `sven`, `brave`) chooses; `auto` falls back to Brave with `tools.web.search.api_key` or `BRAVE_API_KEY`. The signed-in key is never written to a configuration file or log.

## [4.1.1] - 2026-10-28

### Fixed
- **install**: `install.sh` installs the newest 4.x release that is complete for the machine (its `checksums.txt` lists the machine's build), skipping one whose binaries are not published yet or that has no build for it. A release exists on GitHub as soon as it is tagged and gets its binaries when its build finishes, so for that time the installer failed with "publishes no checksums".
- **build**: a release is published only with its macOS (universal) build, which `install.sh` installs on a Mac. It was optional, and v4.0.1 and v4.1.0 went out before their macOS build finished, so the installer told Mac users there was no build.

## [4.1.0] - 2026-10-28

### Changed
- **sven-remote**: a hosted conversation (`sven rc --hosted`) is prompted with the configured `agent.system_prompt` alone, or a short built-in assistant prompt when none is configured: the built-in coding prompt and its project root, sandbox path, git and context sections are no longer sent, since they are the site's internals. A session on a person's computer keeps its project context, and now honours `agent.system_prompt` as its identity, as `sven` headless runs do.
- **install**: the installer's address is `https://sven.swedishembedded.com/install.sh`, served by the site at the release it runs, and the documented command is `curl -fsSL https://sven.swedishembedded.com/install.sh | sh` (no `--proto`/`--tlsv1.2`: the site serves only TLS 1.2 and 1.3 and never redirects it to plain HTTP).

## [4.0.1] - 2026-10-28

The first 4.x release with its binaries: v4.0.0's release workflow
published none, because two end-to-end tests still expected the exit
code 4.0.0 had changed.

### Fixed
- **tests**: `tests/e2e/basic` 08.34 and 22.02 expect exit 0 from a single prompt whose tool call fails, as the exit-code rule (`crates/ci/src/runner/exit.rs`) and the CLI reference say; exit 3 is for workflow-file runs only.

## [4.0.0] - 2026-10-28

### Added
- **build**: every release publishes static Linux binaries for x86_64 and aarch64 (`sven-linux-x86_64-musl`, `sven-linux-aarch64-musl`, in `checksums.txt`), required for the release: they run on any distribution, glibc or musl, and are what the install script and hosted agents install.
- **install**: `https://agentsven.com/install.sh` installs the newest release of the major version it is written for (now 4.x), never a newer major one or a pre-release, picks the static build for x86_64 or aarch64 (macOS: universal), refuses a download whose SHA-256 differs from the release's checksums, and says plainly when a platform is not supported. `make test/package` covers it against a fake GitHub.
- **sven-remote**, **sven-control**, **sven**: `sven auth login` uses the device authorization grant (RFC 8628) instead of having the person paste a key from the browser. sven prints the page and a code (`Open https://site/connect/sven and enter the code WDJB-MJHT`), the person types the code there and approves, and sven polls the server (honouring `slow_down`, bounded retries on network errors, Ctrl-C cancels) until it receives the key, verifies it with `whoami` and stores it as before. The device code is never printed or logged. `RemoteDiscovery` gains optional `device_authorization_url` and `device_token_url`; `authorize_url` is now the page where the code is typed. **Behaviour change**: the paste flow is removed, and a server whose discovery lacks the device fields is refused with a message that it must be updated. **Migration**: `sven_remote::login::sign_in` no longer takes a token reader; a literal `RemoteDiscovery { .. }` needs the two new fields.
- **sven-vocab**, **sven-hsm**, **sven-machines**, **sven-executors**, **sven-bootstrap**, **sven-frontend**, **sven-commands**, **sven-tui**, **sven-remote**: `/compact` compacts the conversation on demand, and a compaction shows the message the conversation continues from. New kernel event `Event::CompactRequested` and effect `Effect::CompactContext { thread, refusal }`: the reactive machine accepts the request at rest (new state `Compacting`, left on `context.compaction_finished`, a failure or a cancel) and refuses it with a notice while a turn's tools or a compaction run (the TUI and `sven rc` also check that the session is idle first); the turn executor compacts the whole thread through the same `compact_thread` as the automatic compaction, even when it still fits, and a thread too short to summarise is a warning. `RuntimeHandle::compact()`, `SessionController::compact()`, `AgentRequest::Compact`; `/compact` is a built-in command (TUI and `sven rc`, where the answer is `ContextCompacted` then `TurnComplete`). `SessionEvent::ContextCompacted` gains `summary: Option<String>` (omitted from JSON when `None`, as for an emergency trim). **Migration**: an exhaustive pattern on `SessionEvent::ContextCompacted` needs `summary` or `..`; an exhaustive match on `Event`, `EventKind`, `Effect` or `EffectKind` needs the new variants; `ChatSegment::ContextCompacted` gains `summary`. Persisted conversation records do not keep the summary.
- **sven-tools-exec**, **sven-tools-fs**, **sven-vocab**, **sven-turn**, **sven-chunks**, **sven-bootstrap**, **sven-mcp**: `shell` output is bounded and recoverable. Both pipes are read as they arrive (never `wait_with_output`) into the session's output buffer, which keeps at most 16 MiB per command (`ShellTool::capture_quota_bytes`), counts and drains the rest and indexes only new bytes (the line index no longer rebuilds on every append). The result shows 80 lines (first 20, last 60; `max_lines` up to 1000, `output_mode` auto|head|tail|head_tail), 8 KiB (64 KiB when more lines are asked for) and lines cut at 2 KiB, and ends with a footer: lines, bytes, exit code, duration and the buffer handle with the `task` `grep`/`read` call that fetches the rest. The command gets `CI=1`, `GIT_TERMINAL_PROMPT=0`, `PAGER=cat`, `GIT_PAGER=cat`, `GIT_EDITOR=true`, `NO_COLOR=1`; a timeout keeps the output written before it; a cancelled call kills and reaps the process group. New `OutputCategory::Bounded` makes global truncation cut the body and keep the footer. **Behaviour change**: stderr is no longer set apart under `[stderr]`; the `[exit N]` prefix is replaced by the footer's `Exit:` line (`sven-chunks` reads both); exit 1 is an error unless the command printed nothing. **Migration**: a literal `ShellTool { .. }` needs `..ShellTool::default()`; an exhaustive match on `OutputCategory` needs a `Bounded` arm.
- **sven-document**, **sven-tools-document**: conversion polish. A failed or partly failed `document_convert` returns `failed`/`partial` with `failures` (each distinct cause and its pages, as the server reported it) and an instruction to report the cause and stop; an error that ends the conversion is worded the same. Layout: a block the model lists with two boxes becomes two regions; runs of body blocks in one column are one crop; headlines and one-line blocks keep the layout pass's text; a page is read block by block in `auto` only when the model finds three disjoint columns (indents and table cells are not columns) after a pre-check of columns and ink density, so a newspaper page costs about 15-20 requests instead of 60 and a register or figure page is read whole; repeated paragraphs and repeated first lines between overlapping crops are kept once. In `auto`, a page whose recognised numbers still disagree with its text layer keeps the text layer, with a warning. `Report` gains `failures`; `RenderedPage` gains `ink`.
- **sven-sdk**, **sven**: a run that is killed keeps its record up to its last finished item. `HarnessRun::on_item_conversations` hands the host the conversations that changed (`ConversationUpdate`) each time a loop item completes or fails; `sven harness run|resume` writes them to `--conversations DIR` at that moment and appends `--trace` record by record, and the files written when the run ends replace them.
- **sven-document**, **sven-tools-document**, **sven-bootstrap**, **sven**, **sven-model-catalog**: PDF to Markdown through any image-capable model, without passing page text through the chat model. `sven document convert IN.pdf OUT.md` and the `document_convert` tool (a deferred, write-gated tool whose result is a control record: status, output, SHA-256, page counts, warnings, manifest) are one engine in the new `sven-document` crate: pure-Rust rendering (hayro) and per-page native text (pdf-extract), a page classified by the quality of its text layer rather than its presence, bounded render-ahead, an AIMD request window per endpoint with replicas sharing the work, per-page validation (cut-off, empty, repetition, leaked control tokens, coverage) with retries at a higher resolution, ordered assembly, an atomic output and a resumable `OUT.manifest.json` keyed by source, page, method, resolution, model, prompt and token limit. `--layout auto|off|regions` reads newspaper-like pages block by block: the model locates blocks (DeepSeek-OCR grounding behind `LayoutParser`), a deterministic reading order keeps columns and articles apart, and each block is read again from a crop. Models: `ocr.model` / `ocr.models` (aliases, or a list of replica endpoints), `--model` with loose names ("deepseek ocr v2"); with no OCR model the tool returns `no_ocr_model` and instructions to report it and ask before trying command-line converters. New `document` feature (part of `coding`); brain catalog entries declare image input for DeepSeek-OCR and DeepSeek-OCR-2; `sven document score` prints a character error rate. The `coding` tool set grows by one tool (`CODING_CEILING` 3,195).
- **sven-harness-spec**, **sven-harness-runtime**: a schema'd `model_only` answer that was cut off at the output limit or does not parse earns bounded repair turns (the task's `repair.attempts`, else `DEFAULT_ANSWER_REPAIRS` = 2) in the same conversation, each naming the truncation or the parse error (origin `repair`, trace `TurnRetried`); `repair` is accepted on a schema'd model-only task without checks. Spent, the failure is the item's inside a `for_each` with `on_item_failure` and the run's (`invalid_answer`, `output_truncated`) otherwise. `PredictStepSpec` gains `repair_attempts`, `repair_limit_input` and `on_unusable_answer`. **Behaviour change**: one malformed answer no longer ends a run on the spot.
- **sven-turn**, **sven-executors**, **sven-tool-registry**, **sven-harness-runtime**: a reply cut off at the output limit keeps what it produced. A tool call cut mid-argument is refused (`StreamedTurn::cut_off_calls`, `ToolRegistry::refuse_truncated`) instead of being closed into valid JSON and run; its name and raw arguments stay in the trajectory step and the agent is told the call was truncated. A failed agent-loop call is answered with its own error rather than a generic refusal.
- **sven-executors**, **sven-session-store**, **sven-sdk**, **sven-bootstrap**, **sven-turn**: a harness conversation step records the response's reasoning as `reasoning_content` (`StreamedTurn::reasoning`, `ThreadStore::record_reasoning`, `ConversationFacts::reasonings`); messages stay text only, so reasoning is never sent back to a model. **Migration**: a literal `ConversationFacts { .. }` needs `reasonings`.
- **build**: `make package/deb/publish` signs the release `.deb` (detached `.asc`, `gpg --verify`) and attaches both to the GitHub release of `v<version>`, creating the release from the tag if needed and replacing an earlier upload; it checks gh, the login, the tag (checked out, clean, on GitHub at the same commit) and the signing key before building and says what to do when one is missing (`scripts/publish-deb.sh`, spec `make test/package`, part of `make test`). **Release flow change**: `release/{patch,minor,major}` now stop at the local tag; `release/publish` pushes HEAD and the tag to `RELEASE_REMOTE` (default `origin`; it replaces the `REPO` variable) and then runs `package/deb/publish`, instead of uploading `dist/` (the tag-triggered workflow attaches those). `release/tag` is gone: `release/{patch,minor,major}` tag.
- **sven-model**, **sven-model-drivers**, **sven-turn**, **sven-executors**, **sven-vocab**: follow-up to fork compaction. A request the server rejects as too long for its context is answered by the fork, calibrated by the server's own "needs N tokens" figure, and asked again once; the model-free trim remains only for a model whose window is unknown (a rejection of the response budget alone lowers it and drops nothing). A batch of parallel tool calls larger than a fork is summarised part by part (calls with their results), not cut or dropped. A first message too large for a fork is clipped alone, to a third of the fork's room, in the copy the model summarises (the message is kept whole in the thread) and the tokens cut are reported. The fork offers the session's tool definitions with `tool_choice: none` (`ToolChoice`, `CompletionRequest::tool_choice`, `ModelProvider::supports_tool_choice_none`, true for the OpenAI-compatible drivers) so it shares the prompt prefix of the main requests; a provider that cannot is sent the fork without tools. The budget line is its own event, `SessionEvent::ContextBudget` (`ContextBudget`, `context_budget_text`), rendered as `[sven:info] context budget: ...`; `TurnLimits` gains `tool_choice`. Renderers that match on `SessionEvent` exhaustively need an arm for `ContextBudget`.
- **sven-turn**, **sven-executors**, **sven-bootstrap**, **sven-vocab**, **sven**: compaction no longer loses the conversation. The model writes notes on a fork of it - the real messages with the same system prompt, then one instruction (`COMPACTION_PROMPT`) asking for the goal, constraints, decisions, files, commands, exact values, state and next steps - capped at `compaction_summary_tokens` (default 10000, at most a quarter of the window) with reasoning switched off, and the notes replace the history as one message; the task and the todo list stay verbatim, and a question not yet answered stays after the notes. A conversation too large for one fork is summarised in pieces (oldest prefix first, never cutting a tool call from its result); a failed or empty reply is retried with the provider's default; only when no notes can be had does the emergency trim run, and it warns with the tokens dropped. The trigger runs before every request and uses the server's token count of the previous request plus an estimate of what was appended (no scale factor), firing at the earlier of the threshold less `compaction_output_reserve` (new, default 0.25 of the window, kept free for the response) and the last size at which the notes request still fits the window. A response that spends its whole output budget thinking is reported with the tokens used, the conversation is compacted and the turn asked again once. One `context budget:` line states the window, the trigger, the reserve and the thinking cap at session start and when they change. New `CompactionStrategyUsed::Fork`; `sven_turn::{plan_fork, apply_summary, estimate_tokens, COMPACTION_PROMPT}`; `StreamedTurn::thinking_tokens`. A live run on a 27B at a 16000-token window had dropped 80% of the history without a summary and ended on a thinking cap of 1600 tokens.
- **sven**, **sven-harness-testkit**: `sven harness run` and `resume` stamp every trace record they write (`--trace`) or print (`[sven:harness]`) with `ts_ms`, the Unix time in milliseconds at which the CLI observed it (`RunRequest::progress` lets a host observe the fixture path's records as they are published); the machine stays clock-free.
- **sven-harness-spec**, **sven-harness-runtime**, **sven-tools-exec**, **sven-harness-testkit**: script gates. A v2 command gate may be written `run:` (a multiline script, or a list of `{name, script}` steps run in order, the first failure stopping the gate) with `shell: bash|sh` (`bash -eo pipefail -c`, `sh -e -c`), and any command gate takes `env: {NAME: template}`. The gate step and the reserved `shell_gate` tool take `steps: [{name, argv}]` and `env` (the single `argv` form is gone) under one deadline for the whole gate; the report adds `failed_step` and `steps: [{name, exit_code, duration_ms}]`, readable as `gates.<name>.failed_step` and `failure.failed_step`. **Plan change**: a gate step's `command` is now `steps` and `env`, so the digests of plans with gates change. `samples/harnesses/verified-task` uses `run:`.
- **sven-harness-spec**, **sven-harness-runtime**, **sven-bootstrap**, **sven-tools-exec**, **sven-sdk**, **sven-harness-testkit**, **sven**: every harness run owns a private scratchpad directory (mode 0700): the host's (`HarnessRun::with_scratchpad`, `sven harness run|resume --scratchpad DIR`), else the one a resumed checkpoint recorded, else `execution.scratchpad` (a template over inputs), else `sven-harness-<run id>` under the temporary directory; one inside the workspace, or holding it, is refused. Templates read `{{ run.scratchpad }}`, command gates get `SVEN_SCRATCHPAD`, the trajectory file lives there, the CLI prints `scratchpad: <dir>` (a `scratchpad` field with `--json`), and a harness run's audit log is `<scratchpad>/audit.jsonl` (`RuntimeBuilder::with_audit_log_path`) instead of `<workspace>/.sven/audit.jsonl`. The trajectory file is removed after the run but its directory is kept.
- **sven-harness-spec**: `agent.system` may be a list of `{when, text}` variants; the first whose condition over inputs holds is the agent conversation's system message, chosen once when the run starts (`branch` and `assign` steps ahead of the first task), so one document serves runs with different standing instructions. The last entry must have no `when`. JSON Schema updated.
- **sven-kernel**, **sven-sdk**, **sven-harness-testkit**, **sven**: `ErasedRuntime::snapshots` taps a runtime's state and context after every dispatch (nothing is cloned while nobody taps), where `capture` waits for the machine to rest, which a run of long model turns never does between steps. A harness run publishes its trace from the tap, so progress is live, and `HarnessRun::on_item_checkpoint` hands the host a checkpoint each time a `for_each` item completes; `harness run --toolset coding --checkpoint-out FILE` keeps the latest one (replaced atomically, removed when the run ends with a verdict) so a killed sweep resumes at the item it was on.
- **sven**, **sven-harness-testkit**, **sven-model-mock**: a `--toolset coding` run reports each tool call (`tool_started`, `tool_finished`) on stderr while a step is still running (`EngineRun::activity`); the trace records only arrive when a step ends. `sven_model_mock::CallbackProvider` is a mock model whose reply is a function of the request.
- **sven**, **sven-harness-testkit**: `sven harness compile` (canonical plan as JSON or YAML), `inspect --graph dot|mermaid` (a workflow's steps grouped by task), `explain [--step ID]` (a workflow in the author's terms, from the plan's source map) and `status --checkpoint FILE` (where a suspended run rests and whether `resume` would accept the checkpoint). `validate` checks version 2 documents.
- **sven**: `sven harness run` and `resume` take `--toolset coding`: a harness driven by a real model with the real file, search and shell tools on `--workspace`, a mandatory `--approvals auto|deny|ask`, a host capability ceiling (`--allow-capability`), `--api-key-file` (kept out of every output and refused inside the workspace) and `--first-byte-timeout`. Progress lines are printed while the run goes. `tests/fixtures/harness/c-repair` is a disposable C repository the agent repairs under a hash-pinned gate (a version 2 workflow). SIGINT and SIGTERM suspend a coding run and leave a checkpoint (`--checkpoint-out`) that `harness resume` continues.
- **sven-sdk**: `EngineBuilder::host_capabilities` caps the capabilities of every harness run on an engine; it narrows a document's declaration and never grants.
- **sven-harness-testkit**: `run_on_engine` and `resume_on_engine` drive a harness on an engine the caller built, with optional live progress, for production assemblies.
- **sven-harness-spec**, **sven-harness-runtime**, **sven-tools-exec**, **sven-vocab**: declarative harness v2 (`api_version: "2"`, [ADR 0005](docs/adr/0005-declarative-harness-v2.md)). A workflow of tasks, named gates (`command`, `artifact`, metric thresholds), bounded `repair`, conditional `follow_ups` and a `success` condition lowers onto the v1 machinery: one machine, no second interpreter, v1 documents and digests unchanged (`v1_compiled_plan_unchanged`). The version is read before deserialization. Plans carry the `harness-plan/2` stamp, the declared tool `profile` and a `source_map` from every generated step to its task, role, check and attempt. New `gate` step (v2 only) calls the harness-only `shell_gate` tool (`GateCommandTool`: argv without a shell, workspace-confined, process group killed at the deadline, last 16 KiB of each stream); the machine alone judges the report and only exit status 0 passes. `GateEvaluated` trace record and `HarnessEvent`. A delegate marked `propagate_failure` fails the parent when its child fails. Loops: `for_each` over a collection read once and frozen in the run state (ids, values, digests, per-item status; the run resumes at the item it was on and never repeats a completed one) and `until` on a freshly measured metric, both via a new `iterate` step (v2 only), with the harness-only `read_json_snapshot` tool (`ReadJsonSnapshotTool`) for file sources, `success.work_items`, and `ItemStarted`/`ItemCompleted` trace records. A workflow's interrupted model turn or verification starts again on resume. Samples: `samples/harnesses/verified-task`, `samples/harnesses/module-sweep`, `samples/harnesses/planner-worker`. Roles: `model_only` tasks (one toolless turn in a conversation of their own, optional `schema` whose fields later tasks template), `agent.system` and task `system` as the model's system message, per-agent and per-task `sampling`, `thinking` and `turn` settings (literals or inputs) recorded per request in the trajectory (`extra.sven.decoding`; `TurnRequest::decoding`, `TurnDecoding`, `CompletionRequest::enable_thinking`), model-only conversations embedded in the trajectory, `HarnessRun::in_workspace`, and the SDK registering `shell_gate` and `read_json_snapshot` on every harness run. `JsonCmpOp` gains `gt`, `gte`, `lt`, `lte`, and `eq`/`ne` compare numbers by value.

- **sven-harness-spec**, **sven-harness-runtime**, **sven-sdk**, **sven-executors**, **sven-vocab**, **sven-turn**, **sven-session-store**: harness v2 for scripted-agent workloads. Gates take `stdin` and expose `gates.<name>.*` to templates; soft checks (`required: false`); `on_failure: return` returns outputs with `status: failed`; follow-ups repeat (`max`) while their `when` holds; per-task `allowance`, `max_repeated_results` and stop statuses (`tasks.<name>.stop`, `calls_left`) that end a turn without failing the run; a `corrections` supervisor loop (check gate, model-only author, accept gate on stdin, `correction` turn, recheck); trajectory user turns carry `extra.sven.origin`; model roles (`agent.model`, task `model`, `EngineBuilder::model_role`, strict, no fallback); per-turn `deadline` (`TurnDecoding::deadline`, `TurnLimits::deadline`). `sven-agent` hosts that build `TurnDecoding` by struct literal need `..Default::default()`.
- **sven-harness-spec**, **sven-harness-runtime**: `checkpoint: each_item` marks a `for_each` task whose completed items are durable checkpoints (delivered by `HarnessRun::on_item_checkpoint`; `--checkpoint-out` keeps the latest), and `for_each: {reconcile: refresh}` merges a changed backlog file by item id and content digest at the first item boundary after a resume (`ItemsReconciled` trace record); the default stays the frozen list.
- **sven-harness-spec**, **sven-harness-runtime**, **sven-bootstrap**, **sven-sdk**, **sven-harness-testkit**: `imports:` and `use:` for version 2 workflows ([ADR 0005](docs/adr/0005-declarative-harness-v2.md), `samples/harnesses/reviewed-change`). A task runs an imported workflow as a child; the call is checked against its interface at compile time; `HarnessBundle` gains `imports`, pinned by compiled-plan digest in the bundle digest; `sven_harness_spec::package` resolves and loads packages (relative paths inside the package, no symlink escape, no cycle, no duplicate name, no unreachable file, no remote import); `HarnessRegistry::register_package` registers a main workflow and its imports atomically; a child's budgets are capped by what its parent had left and its usage is charged to the parent (`Ceiling`, `child_result` envelope for version 2 children). **Migration**: a literal `HarnessBundle { .. }` needs `imports` (or `..Default::default()`); `CompiledBundle` gains `imports`.
- **sven-harness-runtime**, **sven-sdk**, **sven-harness-testkit**, **sven**: a workflow's trace reads in the author's terms: `sourced_trace` / `SourceTracker` attach `source: {task, role, gate, attempt, item_id, result}` to each record from the plan's source map, and `sven harness run` prints and writes (`--trace`) them. `RunResult` gains `plan`.
- **sven-turn**, **sven-executors**, **sven-hsm**, **sven-harness-runtime**: a reply the provider cut off at its output-token limit is no longer a silent success: `StreamedTurn::truncated`, an `InternalEvent::Custom` named `TURN_TRUNCATED` sent ahead of the turn's completion, and in a harness an agent task stops with `tasks.<name>.stop = output_truncated` (a model-only task fails with `output_truncated`).
- **sven-harness-spec**, **sven-harness-runtime**, **sven-tools-exec**, **sven-tools-fs**, **sven-sdk**, **sven**: gates read `{{ run.trajectory_file }}` (the host writes the trajectory so far outside the workspace before the command; `GateCommandTool::with_trajectory_hook`) and may run in a host-named directory outside the workspace (`cwd_input`, refused when the agent can write it); `HarnessRun::corrections()` and `refused_messages()`; `checkpoint: each_item` now gates the checkpoint sink; `for_each.covers` makes a resumed run re-pend completed items whose files changed (`digest_files` tool, `ItemsInvalidated`). A correction loop's step bound now counts its passes.
- **sven**: `samples/harnesses/embedded-hardening`, the whole version 2 pipeline on a disposable embedded C repository (failing tests, a HAL dependency, gcov coverage, clang-tidy, a hash-pinned check) with three mock cases and a documented production path; `tests/embedded_hardening_fixture.rs` holds the fixture to what the sample says. Docs: the harness guide gains a hardening walkthrough, "Verification and the trust boundary", "Resuming a long run" and "Moving from version 1 to version 2"; the README shows a version 2 example; the SDK reference lists the version 2 run API.
- **sven-harness-runtime**, **sven-executors**, **sven-hsm**, **sven-vocab**: an empty model reply in a harness is asked again twice (`TurnRetried` trace record) and then ends the run as `empty_reply`, not `side_effect_failed`; a server failure that may pass is asked again up to four times with a doubling pause (`TurnRequest::delay_ms`) and then ends as `model_unavailable`; a prompt that exceeds the context ends as `context_exhausted`; the executor no longer counts the empty replies of harness-judged turns as one streak. The `embedded-hardening` sample sets `turn.max_output_tokens: 16384` after a live run showed a 4096-token budget spent entirely on thinking.
- **sven-harness-spec**, **sven-harness-runtime**, **sven-tools-exec**: four language gaps. A skipped task reads as an empty output with the stop `skipped`; `repair.attempts` and a follow-up's `max` may be a number input with `at_most` (the plan unrolls to the bound, the run uses what the input says); an empty thinking-budget input is unbounded; a gate's `output_bytes` sets how much of each output stream it keeps (the tool's `tail_bytes`, up to 1 MiB).
- The manual: `docs/` is restructured into getting started, guides, concepts, reference, examples, internals and contributing, ordered by `docs/manifest.yaml` and published at https://swedishembedded.com/docs/sven. `make docs/build` builds the publication into `build/docs` with the pinned publisher in `tools/docs-publisher/` (offline, no Rust build); `make docs/check` builds it twice, compares the results and checks coverage, links and anchors; `make docs/clean` removes the output. `make docs` and `make docs/pdf` cut the manual in the manifest's navigation order.
- **sven-sdk**: `sven_sdk::search`, a generic candidate search beside the state machine. `search(Strategy::BestOfN | Strategy::SimulatedAnnealing { .. }, initial, &proposer, &environment, &budget, seed)` evaluates candidates through a `CandidateEnvironment` that returns a `SearchEvaluation` (terminal verifier verdict, dense utility, signals, tokens, trajectory references); the `SearchReport` holds the best verified candidate (never a partial-credit one), the full trace and `SearchMetrics` (evaluations to first verified, solved per evaluation, tokens, wall, diversity). See docs/reference/sdk.md.
- `benchmarks/sven_agent.py` (Harbor): the run writes its ATIF trajectory to `/logs/agent/trajectory.json` and the trial context's token and cost totals come from it; `benchmarks/requirements.txt` pins `harbor==0.1.45`, the release whose agent base class the adapter is written against (0.24.0 removed `ExecInput`, so a floating `harbor>=0.1.45` installed an adapter that could not import). `make test/benchmarks` tests the trajectory reader.
- **sven-sdk**: `SearchBudget::parallelism` (best-of-N evaluates that many candidates at once, same trace as sequential) and `compile_harness(yaml)`, which checks a harness document offline as loading it would. **Migration**: `SearchBudget` gains a field; set `parallelism: 1`.
- **sven-harness-testkit**: `compare_paired` and `sven harness compare --seed N... --bootstrap-seed N`: baseline and candidate run on identical tasks under identical seeds; per-task pass rates, a seeded bootstrap interval on the mean change, cost totals and a promote / reject / inconclusive verdict (`--fail-on-regression` exits 1 on reject). `by_seed` model fixtures give a case per-seed model behaviour, `sven harness run --seed N` runs one.
- `sven harness bundle DOCUMENT --helper NAME=FILE.wasm` composes a document and its WASM helpers into a bundle (refusing an unused, missing or unloadable helper) and `sven harness helper run` executes a helper on a JSON input under explicit fuel and memory bounds; docs/guides/harnesses.md "Writing a helper" is the authoring workflow.
- `samples/harnesses/repo-repair`: a harness that diagnoses a failing test in a repository, edits with the real shell and file tools, verifies independently and retries once; `cargo test -p sample-harnesses-sdk-runner --test real_tools` runs it on disk with a scripted model and the `repo-repair` binary against a model server you already run.
- **sven-sdk**, **sven-turn**, **sven-bootstrap**, **sven-vocab**, **sven-model**, **sven-session-store**, **sven-executors**, **atif** (training-grade trajectories, docs/internals/trajectories.md): `RunOptions::sampling` and `RunOptions::want_logprobs` put temperature, top-p, top-k, seed and sampled-token capture on every model request of a run and of the children it starts (`sven_turn::Decoding`, `RuntimeBuilder::with_decoding`, `TurnLimits::with_decoding(Decoding)`); the OpenAI-compatible driver also sends `return_token_ids`, reads `prompt_token_ids` and the server's `brain` object (`ResponseEvent::{PromptTokens, Identity}`, `ServedIdentity`) and the step records the prompt ids, the seed the server used, the adapter, base-checkpoint digest, backend and engine (`extra.sven.*`), and each request's own record under `extra.sven.requests` when a step covers several. `Agent::trajectory()` is built from an append-only record of the whole conversation (`AgentState::CURRENT_VERSION` is 4): a context compaction no longer removes the steps it replaced, it is marked where it fired. `Agent::journal_to` / `close_journal` and `atif::persist::{JournalWriter, read_journal}` write the trajectory one record at a time with a flush policy and size bounds, and a journal that was never closed reads back with `extra.capture_status: "incomplete"`. A harness run embeds every finished child as a trajectory in `subagent_trajectories` (`sven_bootstrap::child_records`, `RuntimeBuilder::with_child_records`) and its own steps carry the same request accounts. `ThreadStore::{transcript, transcript_compactions, record_request, transcript_requests}`, `sven_session_store::record_steps`, `sven_vocab::RequestFold`. `make test/e2e/capture` checks the ATIF record of a run against a real brain server's own account.
- **Changed**: a tool call the permission gate refused is answered in the transcript like any other call; the exported trajectory of a run that compacted now holds every step (it used to hold only what survived each compaction), so a consumer that trains on whole conversations still excludes it by the compaction marker.
- **sven-sdk**, **sven-vocab**, **sven-turn**, **sven-session-store**: a run reports what it cost and the trajectory records it. `Usage` (now `#[non_exhaustive]`, `PartialEq` only) gains `cached_tokens`, `cost_usd`, `tool_calls`, `tool_errors`, `turns` and `wall_time`; the harness outcome carries the same. Each agent step in `Agent::trajectory()` carries the prompt (cached included), completion and cached tokens and the cost of the model requests it covers, the answering model as `model_name`, the seed as `extra.sven.seed` and the sampled token ids and log-probabilities; `final_metrics` totals every request the agent made, also those before a compaction, which are then on no step. `SessionEvent::ResponseSampled(Sampled)` reports what served a request; `RequestRecord`, `Sampled`, `StepAssembler::push_request` and `step_request::{record_response, totals}` are the account's types; `TurnLimits::with_decoding` sends sampling controls and asks for the sampled tokens. `AgentState::CURRENT_VERSION` is 3: older states resume, a state written by this build is refused by an older one.
- **atif**, **sven-sdk**: an agent step carries what the permission gate decided and what memory a call read. `extra.sven.gate` (`schema: "sven.gate.v1"`) lists, per gated call, `decision_id`, `call_id`, `capability`, `policy`, `decision` (`approved | denied`), `decided_by` (`auto | human | handler_dropped | policy`), an optional `reason` and the `violations` a deterministic JSON Schema check of the call's arguments found (`path`, `rule`, `message`). `extra.sven.memory` (`schema: "sven.memory.v1"`) lists, per retrieval, the query, spaces, index generation and every result with its unit id, revision, anchor, score, rank and whether it was put into the context. `sven_sdk::tool::record_memory_retrieval` is how a tool reports a retrieval. Both records are filed from the kernel's conversation store, persist in `AgentState` and appear in `Agent::trajectory()` and in the headless runners' trajectories; `validate_trajectory` refuses an unknown schema version, a malformed record and a `call_id` the step did not make. Types: `GateRecord`, `GateDecision`, `GateOutcome`, `GateAuthority`, `ArgumentViolation`, `MemoryRecord`, `MemoryRetrieval`, `MemoryResult`, `MemoryAnchor`. `AgentState::CURRENT_VERSION` is 2: a version 1 state still resumes, a state written by this build is refused by an older one rather than resumed without its records.
- **sven-kernel**: `EffectExecutor::gate_refused` (defaulted), called when the permission gate refuses a call outright. **sven-executors**: `GateJournal`, `GateVerdict` and `ThreadStore::{record_gate_decision, record_argument_violations, gate_decisions, record_memory_retrieval, memory_retrievals}`; `UserExecutor::with_gate_journal`. **sven-tool-api**: `call_records::{CallRecorder, scope, record_memory_retrieval}`. **sven-bootstrap**: `RuntimeHandle::{gate_decisions, memory_retrievals, record_human_decision}`. **sven-session-store**: `StepAssembler::{push_gate_decision, push_memory_retrieval}`; the readers `steps_to_messages`, `steps_to_turn_records` and `steps_to_conversation_records` moved to their own module and keep their paths.
- **atif**, **sven-executors**, **sven-sdk**, **sven-session-store**, **sven-bootstrap**: an agent step carries how long each of its tool calls took to run. `extra.sven.timing` (`schema: "sven.timing.v1"`) lists, per call that ran, `call_id` and `duration_ms` (wall-clock milliseconds of the tool's execution, not including the wait for an approval); `atif::{CallTiming, TimingRecord}`, `ThreadStore::{record_call_timing, call_timings}`, `RuntimeHandle::call_timings`, `ConversationFacts::call_timings` and `StepAssembler::push_call_timing`. `validate_trajectory` refuses a timing that names a call of another step or is negative or not finite. `AgentState` version 5 (`AgentState::CURRENT_VERSION`) holds the durations; states of versions 0 to 4 still resume, with none. **Migration**: a caller that builds `ConversationFacts` sets `call_timings` (an empty slice for none).
- **sven-sdk** (host seams): `Agent::events()` is a numbered stream. Every `RunEvent` carries a `RunId` (one run is a message, or a call, through its conclusion; an answer or a decision continues the run it resumes) and a `seq` that only grows over the life of the agent, also across a suspend and resume. A subscriber that falls behind its buffer, and a run whose kernel observations were outrun, now receive `SessionEvent::EventsDropped { count }` where the events were lost instead of a silent gap. `EventStream` implements `Stream`. `Agent::with_human_gates` gives an agent a gate handler of its own, and `HumanGate::Approval` carries `run_id` and `approval_id` (the kernel's `ApprovalId`, re-exported). `EngineBuilder::park_approvals` parks an approval under manual approval: the run ends `Waiting` with `RunOutcome::approval`, `AgentState::pending_approval` finds it in the stored state, and `Agent::decide(id, Decision::Approve | Decision::Deny { reason })` continues the run after a resume. `AgentState` carries a format `version` (`AgentState::CURRENT_VERSION`); a state written before versioning resumes, a state from a newer format is refused with a reason.
- **sven-executors**: `UserExecutor::with_parked_approvals`, `GATE_DROPPED` and `NO_APPROVER`. **sven-kernel**: `EffectExecutor::parks_approvals` (defaulted); a parked approval is not work in flight, so a capture is served while it is pending. **sven-bootstrap**: `RuntimeBuilder::with_parked_approvals`; a session resumed mid-turn recovers the model's ids of the calls it holds, so a result or a refusal is filed under the call it answers. **sven-hsm**: `Context::refuse`.
- `samples/host/sessions`: two sessions on one engine, a gate handler per session, approvals parked across a restart and decided from the stored state.
- **Instruction disclosure** (docs/internals/instruction-disclosure.md): skills, subagents and knowledge documents may state when they apply in a `sven.activation` block (`paths`, `modes`, `states`, `always`; absent means always, an unknown key or an empty block refuses the file). A conditional instruction is left out of the system prompt and announced in an `## Active Instructions` block of the uncached suffix once a tool call or the task names a file it covers, the mode matches or the machine reaches a state it waits for. **sven-hsm**: `Context::active_instructions` and `Event::InstructionsActivated`, stamped with the emitting state onto every turn request (`TurnRequest::active_instructions` and `state`). **sven-workspace**: `Activation`, `ActivationFacts`, `is_active`, `glob_match` and stable ids (`SkillInfo::id`, `AgentInfo::id`, `KnowledgeInfo::id`). **sven-turn**: `instructions::{Activator, InstructionCatalog}`, `instruction_index`.
- `skills.disclosure`, `subagents.disclosure` and `knowledge.disclosure` (`full | deferred`, and `--skill-disclosure`, `--subagent-disclosure`, `--knowledge-disclosure`): `deferred` lists a short line per entry (package counts above 50) instead of every description. The `skill` tool gains `action: "search"` (BM25, re-ranked by the decision model under `decision.features.skill_selection`) and `task` gains `action: "agents"`. On the 40-skill, 12-subagent, 30-document ledger fixture the three listings cost 1,615 instead of 5,883 estimated tokens per request. `make benchmark/ledger INSTRUCTIONS=full|deferred`, the `catalog` and `catalog_skill` scenarios and `make test/e2e/basic/instructions-deferred`.
- **sven-turn**: a model server that goes quiet no longer hangs a turn. `agent.first_byte_timeout_secs` (default 120, 600 for a local server) bounds the wait for response headers; `agent.first_token_timeout_secs` (300 / 900) and `agent.no_progress_timeout_secs` (600) bound the wait for real output and ignore keepalives, so a server that only sends SSE comments is cut off. Each failure names the driver, the host and the limit. While nothing real arrives, `SessionEvent::ModelWaiting { elapsed_secs, phase }` goes out every 5 s; the TUI shows it in the status bar, headless runs print `[sven:info] waiting for model N s (<phase>)`, and ACP forwards a heartbeat.
- **sven-model-mock**: `StallingMockProvider` (modes `NeverReturns`, `HeadersThenSilent`, `KeepaliveOnly`, `Progressing`) for testing stall handling.
- **sven-turn**: `complete_text`, a one-shot text completion with the same first-byte, first-token and idle limits as a turn; the chat title and the `context` tool's sub-queries use it, so neither can hang on a quiet server.
- **sven-tools-exec**: a shell command that times out, or whose call is cancelled, is killed together with every process it started.

- **sven-vocab**: `SessionEvent::ServedModelChanged { model, from, to, context_window }` (the served adapter changed under the session; `ModelChanged` stays the switch to another model), `SessionEvent::Warning(String)` and the shared `AdapterRef`. **sven-model**: `ModelProvider::take_model_change` and `tool_support` (defaulted) and `ModelChange`. Headless runs print `[sven:info] model changed: ...` and `[sven:warn] ...`, the TUI shows them in the status bar, ACP sends thought chunks. The server's reported `max_output_tokens` caps requests when the configuration sets none, and a model whose server lists capabilities without tool calling is warned about once.
- **sven-turn**: a model server that goes quiet no longer hangs a turn. `agent.first_byte_timeout_secs` (default 120, 600 for a local server) bounds the wait for response headers; `agent.first_token_timeout_secs` (300 / 900) and `agent.no_progress_timeout_secs` (600) bound the wait for real output and ignore keepalives, so a server that only sends SSE comments is cut off. Each failure names the driver, the host and the limit. While nothing real arrives, `SessionEvent::ModelWaiting { elapsed_secs, phase }` goes out every 5 s; the TUI shows it in the status bar, headless runs print `[sven:info] waiting for model N s (<phase>)`, and ACP forwards a heartbeat.
- **sven-model-mock**: `StallingMockProvider` (modes `NeverReturns`, `HeadersThenSilent`, `KeepaliveOnly`, `Progressing`) for testing stall handling.
- `sven harness validate | inspect | schema | run | resume | replay | test | compare`: programmable harnesses from the command line, offline. Runs use mock models and fixture tools, read no configuration and start no model; exit codes 0-5 are listed on `sven harness --help`. `run` writes `--trace` (JSONL), `--record`, `--trajectory` and `--checkpoint-out` files on request and prints `[sven:harness]` progress lines on stderr. A real model (`--model`) needs `--model-endpoint`; `--toolset` accepts only `none`.
- `sven-harness-testkit` (surface tier): case manifests (`cases/*.yaml`) with sequenced, rule-driven, file and failing model fixtures, fixture tools (`ok`, `error`, `block`, workspace writes), expectations (status, output, failure, step counts, tools invoked, forbidden capabilities, token bounds) and a `resume` phase; `run_case`, `run_suite`, `compare`, `validate`, `inspect`, `io_schema`; every case is replay-checked; a leaked fixture call fails the case; a live model is built only under `OptIn`.
- `samples/harnesses`: seven harnesses with their cases (`branching`, `ticket-routing`, `scoped-agent`, `repair-loop`, `parallel-research`, `suspend-resume`, `custom-helper`; the opt-in real-model case is `ticket-routing/cases/live-local.yaml`, never run by default) and `sample-harnesses-sdk-runner`, which runs the cases through `sven-sdk` alone.
- `make test/harness` (every harness suite, mock models only, including a 1000-run concurrent stress test) and the opt-in `make test/harness/local-model`.
- `sven-harness-spec`: `DOCUMENT_SCHEMA`, a JSON Schema for harness documents (`sven harness schema`), and `PRIMITIVES`, the twelve primitive names; a test holds the schema to them.
- `sven-sdk`: `HarnessRun::with_recording` / `recording` and `Harness::replay` (offline replay of the machine's recorded input log, with `HarnessRecording` and `HarnessReplay`), `HarnessRun::trajectory` (ATIF, with the harness trace under `extra.harness`), `HarnessOutcome::step_counts` and `HarnessReplay::step_counts`; `HarnessCheckpoint` is `Serialize` and `Deserialize`; `TraceRecord`, `HarnessEvent` and `harness_plan::*` are re-exported.
- `sven-executors`: `ToolExecutor::with_capability_reconciliation`; `EffectExecutor::bind_cancel`, by which an executor stops the work it started on a run's behalf when the run ends. `sven-bootstrap`: `SdlcChildSpawner::with_verify_root`. `sven-harness-runtime`: `HarnessRunData::{with_delegate_depth, delegate_depth}`, `harness_thread`, `HeldCall`, `HeldGate`.
- Documentation: [docs/guides/harnesses.md](docs/guides/harnesses.md), [docs/reference/harnesses.md](docs/reference/harnesses.md), the "Add a harness primitive" row of AGENTS.md and the "As built" addendum of ADR 0004.
- **sven-turn**: `complete_text`, a one-shot text completion with the same first-byte, first-token and idle limits as a turn; the chat title and the `context` tool's sub-queries use it, so neither can hang on a quiet server.
- **sven-tools-exec**: a shell command that times out, or whose call is cancelled, is killed together with every process it started.
- **sven-memory-api**, **sven-memory-sqlite**: the memory contract and its SQLite adapter. `MemoryStore` records sources as units under opaque string ids, retrieves them under a host-built `AccessContext` that is applied inside the store's query (a result limit counts only what the caller may see), keeps an append-only annotation log with expected-revision checks, and names the index generation a query reads; `Note` files a one-passage source with its entity and origin as exact tags. The `conformance` feature carries the suite every store must pass. The adapter versions its schema in `user_version` and refuses a database written by a newer build. `SqliteMemory::import_legacy` moves the rows of the previous flat `memories` table into a space in one transaction and then drops the table; see docs/concepts/memory.md.

### Removed
- **BREAKING** (configuration, `sven-turn`): `agent.compaction_keep_recent` and `agent.compaction_strategy` (and `CompactionStrategy`, `prepare_compaction`, `finish_compaction`, `compact_session*`, `CompactionPlan`) are removed: a compaction summarises the whole conversation with one prompt. The keys are still accepted and reported at start-up as ignored. `CompactionConfig` loses `keep_recent` and `strategy` and gains `output_reserve` and `summary_tokens`.
- **BREAKING** (harness tooling): harness test cases and the test kit are gone. `sven harness test` and `sven harness compare`, the case manifests (`samples/harnesses/*/cases`), fixture models and tools, `--case`, `--model-fixture`, `--tool-fixture`, `--seed` and `--toolset` on `run` and `resume`, the `sven-harness-testkit` crate, the `sample-harnesses-sdk-runner` sample and the make targets `test/harness/testkit`, `test/harness/samples` and `test/harness/local-model` are removed. `run` and `resume` always use a real model (`--model`, `--model-endpoint`) with the coding tools on `--workspace` and an explicit `--approvals`; the view commands (`validate`, `inspect`, `compile`, `explain`, `status`, `schema`) and `replay` now live in the `sven` binary. The engine stays tested in `sven-harness-spec`, `sven-harness-runtime` and `sven-sdk` with scripted models, and the command line against a loopback server that plays a script; `harness_cli` checks that every sample validates.
- **BREAKING** (harness documents, [ADR 0006](docs/adr/0006-v2-is-the-only-harness-language.md)): `api_version: "2"` workflows are the only harness language. A document with `api_version: "1"` (the step map) is refused with an error that names the removed version; the step language remains only as the internal plan a workflow lowers to. The primitives `tool`, `retry`, `parallel` and `transform`, `delegate` to a registered machine mode, the `children/` directory and the `bundle.yaml` helpers are gone, and with them the `sven-harness-transform` crate (the WASM helper runtime), `sven harness bundle`, `sven harness helper run`, the `RetryScheduled`, `FanOut` and `Joined` events (and the `attempt` of `StepStarted`) and the `RetryAttempt`, `FanOut` and `Joined` trace records. A bundle is a main document plus its `imports`. Plans carry one stamp (`harness-plan/2`), so checkpoints and recordings made before this change are refused. Samples: `custom-helper`, `parallel-research` and `branching` are deleted (their point was a removed feature); the others are workflows.
- **sven-team**: the lead-agent tool layer (`CreateTeamTool`, `LoadTeamTool`, `ListTeamTool`, `SpawnTeammateTool`, `ShutdownTeammateTool`, `RegisterTeammateTool`, `ReadTeammateLogTool`, `MergeTeammateBranchTool`, `CleanupTeamTool`, the six task tools, `TeamConfigHandle`), the orchestrator prompts and the teammate worktree helpers, together with `find_teams_by_lead`, `is_process_alive` and `TeamConfig::is_lead`. No agent of the stock binary registered them: teams run through `sven team` and the member process, which share the task board directly. **Migration**: an embedding application that registered these tools drives the board through `TaskStore` and `TeamConfigStore`.
- `sven mcp serve --tools all`: the keyword is now `default`, and an unknown tool name is an error rather than ignored.

### Changed (BREAKING, harness documents)
- **sven-harness-spec**: an unknown field anywhere in a harness document (top level, `limits`, a step body, a declared input or output) is an error naming the field, and the JSON Schema forbids it; a step no path from `entry` reaches is rejected as unreachable. **Migration**: remove or correct the misspelled keys, delete orphan steps (or make them reachable). **sven-harness-runtime**: a parallel branch whose completion is delivered a second time keeps its first result.

### Changed (BREAKING, build)
- Make targets form a tree: `make <concept>/<subconcept>/.../<action>`, concept first, one segment per directory level, every prefix a target, so `make <TAB>` lists the concepts and each level narrows the one before. The rule is in AGENTS.md ("Make targets"). `make help` prints the tree by `##@` section. There are no aliases for the old names. `scripts/gates/check-make-targets.sh` (`make check/gates/make-targets`, also a pre-commit hook) enforces the naming, that every prefix is a target, that every target is documented and sits in a section, and that bare single-segment names are only areas or `all`/`clean`/`fmt`/`help`.
- Sets that follow from the tree are generated as explicit targets: `check/gates/<gate>` (one per `scripts/gates/check-<gate>.sh`), `test/e2e/<suite>` and `test/e2e/<suite>/<test>` (per bats file), `test/crate/<package>` and `build/crate/<package>` (per workspace package, on demand, not part of `test`/`build`), `samples/<category>/<name>` and its `build`/`run`, `papers/<name>` and `papers/<name>/pdf`. The harness suites are `test/harness/{spec,transform,runtime,sdk,testkit,samples,cli}`; `test/harness` runs them all.
- Old -> new:
  - `release` -> `build/release` (the bare `release` now only lists the `release/*` targets); `release/build` -> `package/dist`
  - `tests/e2e` -> `test/e2e`; `tests/e2e/basic` -> `test/e2e/basic`
  - `harness/test` -> `test/harness`; `harness/test/local` -> `test/harness/local-model`
  - `formal` -> `test/formal`
  - `check/paths` -> `check/gates/no-machine-paths`; `check/deps` -> `check/gates/no-brain-dependency`; `check/scope` -> `check/gates/repo-scope`; `check/samples` -> `check/gates/samples`
  - `deb`, `deb/debug`, `deb/release` -> `package/deb`, `package/deb/debug`, `package/deb/release`
  - `docs-pdf` -> `docs/pdf`; `samples/list` -> `samples`
  - New: `package`, `hooks`, `site`, `papers`, `test/crate`, `build/crate`, and the generated families above

### Changed
- **sven-turn**, **sven-bootstrap**: no default thinking-token cap. The default of 10% of the context window ended agent runs on ordinary reasoning (1600 tokens of a 16k window); thinking is now bounded like the rest of the response, by the output budget (the window less the prompt, for a model on a local server without a configured cap), and `agent.max_thinking_tokens` is an opt-in. A reasoning loop is stopped by a repetition detector on the thinking stream (the latest 400 characters seen three times in the last 16000) and by `thinking_timeout_secs`. `compaction_overhead_reserve` now defaults to 0 (the count of everything already sent is the server's own).
- **sven-harness-spec**, **sven-harness-runtime**, **sven-sdk**, **sven-harness-testkit**, **sven**: the workflow modules are the crate's main path (`steps`, `workflow`, `lower*`, `parse`; no `v2/` directory), the document schema is `harness-document.schema.json` (`DOCUMENT_SCHEMA`) and describes workflows, the runtime machine has ten states, and `sven-harness-spec` has a `testing` feature that lets machine tests write plans in the step language. A harness directory is `harness.yaml`, `lib/` imports, `cases/` and `fixtures/`.
- **sven-tool-api**, **sven-tools-fs**, **sven-tools-web**: `find_file` and `grep` no longer end at a bare `(no matches)`. The reply appends the searched directory's top-level entries and the files near it (at most 40 names each, hidden entries and build or cache directories left out), so a model that guessed a file-name convention from another language sees the real layout. `sven_tool_api::no_match_hint` builds the text.
- **sven-vocab** (**BREAKING**): `SessionEvent` is `#[non_exhaustive]` and gains `EventsDropped`; a `match` over it outside this workspace needs a wildcard arm, and every later variant is then additive. **sven-sdk** (**BREAKING**): `Agent::events()` returns an `EventStream` of `RunEvent` instead of a `broadcast::Receiver<SessionEvent>`; read the event as `delivered.event` and treat `None` from `recv()` as the old `Closed`. A lag is no longer an error to skip: it arrives as `EventsDropped`. `HumanGate` is defined by the SDK (it was `sven_bootstrap::session_handles::HumanGate`, which stays for kernel-level callers): `HumanGate::Approval` gains `run_id` and `approval_id` and is `#[non_exhaustive]`, so a pattern needs `..`. `RunOutcome` gains `approval`. **Migration**: `while let Ok(e) = events.recv().await` becomes `while let Some(delivered) = events.recv().await` and matches on `delivered.event`; add `..` to `HumanGate::Approval` patterns.
- **sven-hsm** (**BREAKING**): `Event::HumanRejected` gains `reason: Option<String>` (defaulted when read, so recorded events still load); a construction or an exhaustive pattern needs the field. The reason reaches the model: a refused call is answered "a human did not approve it: <reason>". A gate whose holder dropped it without replying is now refused with the reason `handler_dropped`; an approval no executor could put to anyone is refused with the reason it could not be delivered.
- **Defaults** (programs that read the configuration file): the skill, subagent and knowledge listings of the system prompt are the short index (`deferred`); set `skills.disclosure: full` (and the same for `subagents` and `knowledge`) for the previous listing. A `Config` built in code stays `full`.
- **sven-workspace** (**BREAKING**): `SvenSkillMeta`, `AgentInfo` and `KnowledgeInfo` gain an `activation` field (a struct literal needs it or `..Default::default()`). `parse_skill_frontmatter` returns the reason a skill file is refused. **sven-vocab**: `TurnRequest` gains `active_instructions` and `state`. **sven-hsm** (**BREAKING**): `Event` gains `InstructionsActivated` and `EventKind` its kind; an exhaustive `match` needs the arm. `Context::stamp_active_tools` is `stamp_request`. **sven-turn**: `PromptContext` and `AgentRuntimeContext` gain `disclosure`.
- **BREAKING** (harness samples): the harness samples are named by what they show instead of numbered, and the `08-local-qwen` sample is gone. `01-decision` is `branching`, `02-model-routing` is `ticket-routing`, `03-tool-agent` is `scoped-agent`, `04-repair-loop` is `repair-loop`, `05-parallel-research` is `parallel-research`, `06-checkpoint-replay` is `suspend-resume` and `07-custom-transform` is `custom-helper`; its smoke case lives on as `ticket-routing/cases/live-local.yaml`, the only case a sample may give a `live` model. **Migration**: update any path under `samples/harnesses/` and run the live case with `sven harness test samples/harnesses/ticket-routing --case live-local --model-endpoint URL`. `sample-harnesses-sdk-runner` reports a live-model case as skipped in a directory run.
- **BREAKING** (harness tooling): environment variables no longer influence `sven harness`. `SVEN_HARNESS_LOCAL_MODEL`, `SVEN_HARNESS_LOCAL_ENDPOINT` and `SVEN_HARNESS_STRESS_RUNS` are gone, and so is `SVEN_BLESS_GOLDEN`. A live-model case now runs only when `--model-endpoint <url>` (with `--model <spec>`) is on the command line, which `sven harness test` and `compare` accept as well as `run` and `resume`; `sven-harness-testkit` builds the opt-in with `OptIn::live(model, endpoint)` and `OptIn::from_env` / `from_vars` are removed. **Migration**: replace `SVEN_HARNESS_LOCAL_MODEL=1 SVEN_HARNESS_LOCAL_ENDPOINT=URL sven harness test DIR` with `sven harness test DIR --model-endpoint URL`; `make test/harness/local-model` now takes `ENDPOINT=URL` (and optional `MODEL=SPEC`). The ignored `local_model` cargo test is deleted, the harness stress test always makes 1000 runs, and the `sample_bundle` and `config_golden` tests are plain binaries that take `--bless`, run by `make generate/harness/sample-bundle` and `make generate/config/golden`.
- `parallel` requires `SpawnChild` in the harness's `capabilities`. A harness that uses `parallel` without declaring it no longer validates.
- **sven-harness-runtime**: `AgentLoop` gains the public fields `open` and `refused` (a struct literal needs them or `..Default::default()`); `HarnessRunData` carries the delegate depth its run sits at (default 1, set with `with_delegate_depth`). `SdlcChildSpawner` is `Clone`.
- An `agent` step's `tools` list is an allowlist. A harness that listed fewer tools than its model proposed now has the other calls refused.
- **sven-sdk**: `Agent::trajectory()` marks each context compaction as a `System` step with `extra.context_management`; after a compaction the agent's history is now the compacted conversation the kernel holds (it used to keep the uncompacted event-folded history whenever the compacted thread was no longer than the seed). `agent.tool_definitions` lists the tools the model was offered in the agent's mode rather than every registered tool.
- **sven-vocab** (**BREAKING**): `SessionEvent` gains `ModelWaiting`; an exhaustive `match` needs the arm. **sven-turn**: `TurnLimits` gains `stall`. **sven-model**: `DriverMeta` gains `local`; `ModelProvider` gains `endpoint_host` and `is_local` (both defaulted).
- **tools**: the coding tool definitions shrink from about 4170 to 2987 estimated tokens per request (research: 3150 to 2321) by dropping descriptions that repeat the schema, and `skill` no longer lists the skills a second time (the system prompt already does). `required` now lists only the parameters a call cannot do without (`read_file`, `write_file`, `grep`, `web_fetch`, `web_search`); `find_file` states its real default of 40 results, `web_fetch` its real default of 20000 characters and no longer claims to refuse private addresses, `shell` no longer says `description` is required. A size ceiling test pins the totals; see docs/internals/tool-definitions.md, which also lists what each built-in tool can reach. **sven-tools-ctx**: `context_open` resolves its path through the session's path scope, and a directory walk skips symbolic links, so a confined session can no longer open files outside its root through it.
- **sven-bootstrap**: `agent.max_run_timeout_secs` defaults to 14400 (four hours) instead of unlimited, so a headless run whose model, tool or approval handler never answers ends with exit code 124; `0` still means no limit. `--run-timeout 0` and `--step-timeout 0` now mean no limit in a workflow run too (they used to time out at once), and the run limit also ends a step in progress. The default stream-idle limit is 1200 s for a local server (300 s hosted); `TurnLimits::stream_idle` is an `Option` (**BREAKING**). `build_context_query_tools` and `ContextTool::new` take the turn limits (**BREAKING**).
- **sven-mcp-client**: an HTTP call's `timeout_secs` now bounds the response body as well as the headers; a server that answers and stalls fails the call instead of holding it open.
- **sven-vocab** (**BREAKING**): `SessionEvent` gains `ModelWaiting`, `ServedModelChanged` and `Warning`; an exhaustive `match` needs the arm. **sven-turn**: `TurnLimits` gains `stall`. **sven-model**: `DriverMeta` gains `local`; `ModelProvider` gains `endpoint_host` and `is_local` (both defaulted).
- **sven-memory** (**BREAKING**): `semantic_memory` runs on `MemoryStore` instead of the SQLite store of its own. Removed: `VectorStore`, `SqliteMemoryStore`, `Document`, `SearchResult`, `DocSummary`, `DocId`, `SessionScope` and the `recall` module (the framing of untrusted text is `sven_memory_api::quote_untrusted`). `SemanticMemoryTool::new` takes the store, an `AccessContext` and the space; `SemanticMemoryTool::personal` is the CLI's. What changes for the model: the `id` of `forget` and `get` is an opaque string, not a number; a memory the agent wrote is recalled as quoted untrusted material; `tag_filter` matches a tag or entity as a whole string (it was a substring match with unescaped `%` and `_`); the space is applied before the result limit, so another space cannot crowd out a recall; and a recall is reported to the trajectory as `extra.sven.memory`. Existing notes move into the `personal` space on the first start and the old table is dropped. A host without a home directory no longer gets a store in the current directory: the tool is not offered. **Migration**: code that implemented `VectorStore` implements `MemoryStore` and runs its conformance suite; a session-confined record was never written by any caller and is kept in a space of its own.
- **sven-bootstrap**: the `memory` feature also builds `sven-memory-api` and `sven-memory-sqlite`; `IntegrationProviders::memory_store` is an `Arc<dyn MemoryStore>`. **sven-bootstrap**: `RuntimeHandle::read_conversation` reads the kernel's conversation store, reporting a poisoned lock instead of dropping what it held.

### Fixed
- **sven-harness-spec**: a command gate's `command` arguments may read `{{ tasks.<name>.* }}` of the tasks that have run (only its `stdin` could), so a `corrections.check` gate is told why the agent stopped with `--stopped {{ tasks.work.stop }}`; `corrections.while` reading the stop status is specified for every stop.
- **sven-sdk**: `HarnessRun::refused_messages()` lists the last message a `corrections` accept gate refused when the block's `retries` were spent (it was not sent back, so it was missing), with the gate's own output as the reason.
- **sven-harness-spec**: a harness whose longest path to a `return` or `fail` exceeded 64 steps was rejected as an unbounded cycle. The reachability check is exact now.
- **sven-turn**, **sven-executors**: a context compaction no longer loses the task. The summary path and `emergency_compact` keep the first user message verbatim ahead of the summary or the kept tail, and the emergency notice no longer asks a user to re-provide requirements (nobody can answer in a headless run). `CompactionPlan` gains `task_msg`.
- **sven-executors**: the compaction trigger acts on the server's token count: the executor scales its chars/4 estimate by the ratio the server reported for the last request (at most 4x), so code-heavy conversations compact before the server rejects a request as too long. A request the server still rejects as too long (`context_length_exceeded`) is retried once after `emergency_compact`; a second rejection fails the turn. `sven_model::budget::is_context_overflow` is the shared test.
- **sven-tools-exec**, **sven-bootstrap**: a shell call cannot ask for more wall time than `tools.max_timeout_secs` (default 300 s; it was a hard 3600 s), the tool schema reports the effective default and ceiling, and a command that runs out of time returns a result naming the limit. **Migration**: a caller that builds `ShellTool` sets `max_timeout_secs` (`DEFAULT_MAX_TIMEOUT_SECS`); a run that needs commands longer than five minutes sets the key.
- **sven-session-model**, **sven-sdk**, **sven-ci**: a run whose last model turn ends on text announcing a call it never made (the closing text ends in a colon) is no longer a success. `RunConclusion::StoppedWithoutConclusion` (`stopped_without_conclusion`) is what the SDK reports, the headless runner exits 6 and stamps reward 0.0 with that outcome, and `OutcomeFold::stopped_without_conclusion` / `announces_unfinished_work` expose the test. **Migration**: a match on `RunConclusion` needs an arm; `conclusion == Success` is false for such a run and its `reply` is not an answer.
- **sven-turn**, **sven-executors**, **sven-ci**: a turn cut short by the thinking-token cap or the thinking timeout is an error that names the limit and the setting that raises it, not a silent success: an `Error` precedes `Aborted`, a headless run exits 1 with outcome `agent_error`, an SDK call fails with the message. A person's cancel is unchanged. The compaction summarisation call is no longer subject to the thinking-token cap. `AbortedError` is a struct (`reason`, `by_user`).
- **sven-ci**: SIGTERM is handled like Ctrl+C by the workflow runner: the trajectory so far is written, stamped `cancelled`, and the run exits 130.
- **sven-executors**, **sven-model**, **sven-bootstrap**: a tool call that repeats an earlier call of the same run and gets the same result carries a note appended to its stored result ("this exact call returned this exact result N times before ... take a different action"; `agent.note_repeated_results`, on by default). Calls are compared without cosmetic differences (a top-level `description`, whitespace, key order); `sven_sdk::model::repeat::{call_identity, earlier_identical_results}` expose the identity so a caller that bounds repetition from outside compares the same way.
- **sven-sdk**, **sven-executors**: a run stopped from outside is labelled with its reason in the trajectory instead of "[aborted: turn cancelled by user]": `CancelToken::cancel_with(reason)`, "run cancelled by the caller", "run deadline reached", "output-token budget reached". `RunConclusion` is unchanged; a person's Ctrl+C keeps its label.
- **sven-turn**, **sven-executors**, **sven-bootstrap**: the goal and the todo list survive every compaction verbatim. The conversation store keeps the `todo` tool's list as structured state (`ThreadStore::{set_todos, todos}`, fed by the tool event forwarder); `CompactionPlan::with_todos` appends it to the summary message, `emergency_compact` takes the list (**BREAKING**: a fourth argument) and puts it in its notice, and the request retried after a server overflow keeps it too. The first user message stays pinned as before.
- **sven-turn**: the structured compaction prompt asks for the assignment, constraints and repo rules, decisions and why, files read and changed with key facts, commands run and their outcomes (failed approaches included, so they are not retried), current state, open questions and next steps (nine sections; it was six: Active Task, Key Decisions, Files & Artifacts, Constraints, Pending Items, Session Narrative). A consumer that parses the old section names reads the new ones.
- **sven-model-drivers**: `model.enable_thinking` is sent by the `brain` provider as `chat_template_kwargs.enable_thinking` (unset sends nothing, as before).
- **sven-tools-exec**, **sven-turn**, **sven-bootstrap**: `tools.max_timeout_secs` defaults to 1800 s (it was 300 s in the previous entry above and 3600 s before); a shell command without `timeout_secs` still gets `tools.timeout_secs` (30 s), the system prompt asks the model to pass `timeout_secs: 600` for builds, test suites and long scripts, and a timeout result names the limit used, the ceiling and the two ways on (a larger `timeout_secs`, or a different approach). The executor's hung-tool watchdog now outlasts the ceiling.

- **sven-session-store**: an exported run has one agent step per model response. `StepAssembler` used to fold every assistant message and tool result of a run into the one open agent step (a run was `user` plus a single agent step holding all calls and results, losing the model's turn boundaries); an assistant text or tool call that arrives after the open step holds a tool result now starts a new step. The calls of one response stay together with their results, and each request's account is on the step of its response. **Migration**: a consumer that read a whole run from one agent step reads one step per response; `steps_to_messages` round trips are unchanged.
- **sven-tools-fs**: `edit_file` no longer applies a hunk that lacks a context line one line late, and no longer shifts the added lines by the one column that a missing diff-prefix space causes; a hunk whose lines disagree on indentation is refused, and an edit that changes nothing is an error instead of "Edit successfully applied". Recorded model edits had turned into Python IndentationErrors.
- **sven-turn**, **sven-tool-registry**, **sven-executors**: a tool call whose arguments were not valid JSON is no longer run on `{}`; the model receives an error naming the parse failure. Parallel calls that the server sent with one id now get distinct ids, so one garbled call no longer marks its siblings unparsed and results pair with the right call. `ToolRegistry::{refuse_unparsed, take_refusal}`.
- **sven-sdk**: the documentation said a human gate dropped without a reply left the turn waiting; it never did (the approval was refused, the question answered "no user"), and now says what happens. A refused approval left its request in `Context::pending_approval`; it is cleared.
- **sven-bootstrap**: a `context` sub-query ended at the first `Usage` event, which Anthropic sends before any text, so its answer came back empty.
- **sven-tools-gdb**: a gdb client that never becomes ready is killed when the connect call gives up.
- **sven-sdk**: `Agent::trajectory()` marks each context compaction as a `System` step with `extra.context_management`; after a compaction the agent's history is now the compacted conversation the kernel holds (it used to keep the uncompacted event-folded history whenever the compacted thread was no longer than the seed). `agent.tool_definitions` lists the tools the model was offered in the agent's mode rather than every registered tool. A tool call with unparseable arguments keeps the model's text in `extra.raw_arguments`, flagged by `extra.unparsed_arguments`, instead of becoming `{}` silently.
- **sven-turn** (**BREAKING**): `stream_turn` returns a `StreamedTurn { text, tool_calls, unparsed_arguments }` instead of a `(String, Vec<ToolCall>)` tuple.
- **sven-sdk**: `Agent::trajectory()` marks each context compaction as a `System` step with `extra.context_management`; after a compaction the agent's history is now the compacted conversation the kernel holds (it used to keep the uncompacted event-folded history whenever the compacted thread was no longer than the seed).
- A harness session under `--approval manual` (or `ApprovalPolicy::Manual`) ran its writes without asking: a machine supplied to the builder skipped the host's approval mode and read-only narrowing. It is now bounded like a registered machine, and `HarnessMachine` implements the approval flow (`RequestHumanApproval`, `HumanApproved`, `HumanRejected`), one held call at a time.
- A harness child could exceed its own document: its policy is now the inherited contract narrowed by its own declared capabilities.
- A tool whose name implied a lower capability than the tool really has no longer runs under the lower one: harness sessions and harness children reconcile each call against the registry. Not applied when a `tool_executor_override` replaces the tool slot.
- An `agent` step's first turn offered no tools, an omitted `tools` list behaved as none, and a proposed call outside a declared list was run. The first turn now offers the list (or the agent-mode tools), the list is an enforced allowlist, refused calls are reported to the model, and a turn of only refused calls continues at once. An agent loop that never continued after a tool settled is fixed with it.
- A `verify` step in a `parallel` branch or a delegated child failed with "no verify executor is configured"; children now verify against the session's verify root.
- A harness child could not delegate or fan out, and its depth was never passed down; children now carry their depth and `max_delegate_depth` bounds the whole chain.
- A `parallel` step without the `SpawnChild` capability compiled and failed at run time; `validate` now rejects it.
- A `retry` body's every attempt is a step start and counted as such, exhaustion continues at `on_exhausted`, and the retry frame ends with its body.
- A run waiting on live child runs was judged quiescent, so a deadline or cancellation could surface as a stall; a run's tool calls, now bound to its cancel scope, also end with the run.

## [3.0.0] - 2026-10-01

### Migrating from 2.0.0
- **An SDK host that never called `.approvals()` now runs shell and delete calls.** 2.0.0's default `ApprovalPolicy::Deny` refused every call the kernel asked about - `ExecuteShell` and `DeleteFile` - and answered questions with nothing. The default is now `ApprovalPolicy::Auto`: every call the agent's mode allows runs. A host that relied on the refusal picks a read-only mode or `Toolset`, or asks a person: `.approvals(ApprovalPolicy::Manual).human_gates(handler)`.
- **sven-sdk**: `ApprovalPolicy` is `Auto` (the default) or `Manual`. `ApprovalPolicy::AutoApprove` → drop the `.approvals(..)` call. `ApprovalPolicy::ask(f)` → `.approvals(ApprovalPolicy::Manual).human_gates(f)` to be asked about each call that is not read-only, or `.human_gates(f)` alone to answer only questions. `ApprovalPolicy::Deny` → a read-only mode or `Toolset`; under `Manual`, a handler that replies `false` refuses every call.
- **sven-sdk**: a question the model asks no longer parks by default: without a handler it is answered at once with `NO_USER_ANSWER`. A host that parks questions and resumes with `Agent::answer` adds `.park_questions()`.
- **sven-tool-api, sven-sdk**: `Tool::kernel_capability` has no default - it used to be `ReadFile`. A tool of your own declares the widest effect any call has (`ToolCapability::ReadFile` for one that only reads); a tool whose actions differ also implements `call_capability`.
- `sven agent step --yes` is gone: a step runs every call its mode allows. Drop the flag; pick a read-only `--mode` where nothing may change.
- `sven acp serve --permission-timeout-secs 0` is rejected: the wait is always bounded. Pass a positive number of seconds.
- `ToolCapability` gains `SpawnChild`, and `Effect::InstantiateSubmachine` now requires it: a machine that spawns children must allow `SpawnChild` in the spawning state, and an exhaustive `match` on `ToolCapability` needs the new arm.
- `ChildSpawner::spawn_child` takes a `run: ChildRun` parameter (the contract and the child's cancel scope).
- New public fields on structs that are not `#[non_exhaustive]`: `ToolsConfig.disabled`, `AgentConfig.child_run_timeout_secs`, `TurnLimits.max_output_tokens`, `IntegrationProviders.approver` (a `ChildApprover`) and `IntegrationProviders.approval_mode`, `TeamMember.deny_tools`, `ShellTool.policy`. A struct literal needs the field or `..Default::default()`.
- `SubagentUpdate` gains `TokensUsed`; an exhaustive `match` needs the arm.
- `TaskState::RunningTools` is gone.
- An approval is for one call: `Context::grant`, `Context::has_granted` and `ToolCapability::is_inherently_dangerous` are gone, `PermissionState::granted_capabilities` is `approved_calls` (`Context::is_call_approved`), and `PendingApproval` gains `call_id` (the call it gates; `None` for a decision). A policy that should ask a person uses `PermissionPolicy::with_manual_approval` or `require_approval`.
- **sven-bootstrap**: `KernelChannels::auto_approve` and `deny_all` are replaced by `answer_unattended`; `SdlcChildSpawner::with_gates` and `TaskTool::with_approver` take the approval mode; `ToolSetProfile::for_selection` takes `park_questions`; `Questions` gains `NoUser`. **sven-tools-agent**: `AskQuestionTool::new`, `new_headless` and `Default` are gone - build it with `new_tui`, `parking` or `no_user`.
- **sven-tool-api**: `PermissionRequester::request_permission` takes the call's `ToolCapability` as a second parameter (`Tool::call_capability`); an implementation decides on it rather than on the tool's name.
- **sven-model** (**BREAKING**): `ModelResolver`, `resolve_model_cfg` and `resolve_model_from_config` moved to `sven-model-drivers`, beside the `from_config` factory they feed. Replace `sven_model::resolve_model_from_config` with `sven_model_drivers::resolve_model_from_config` (likewise the other two); `sven-model` no longer depends on `sven-config`.
- **sven-model** (**BREAKING**): the D-Bus transport moved to `sven-model-drivers`, behind its `dbus` feature, which is no longer on by default. `sven_model::{DbusProvider, DbusOptions, BusKind, ActionClient, ActionInput, ActionOutcome}` and `sven_model::dbus::*` are now `sven_model_drivers::dbus::*`; `sven-model` has no `dbus` feature and no longer depends on `sven-image`, `sven-audio`, `zbus` or `nix`. A crate that enabled `sven-model/dbus` enables `sven-model-drivers/dbus` instead; `provider: dbus` builds a `DbusProvider` only in a build with that feature, and is refused by name otherwise.
- **sven-tools-fs** (**BREAKING**): images and audio are behind the `media` feature (on by default) and speech-to-text behind `asr` (off by default). `AttachFileTool`, `load_attachment`, `AttachOptions`, `AttachError`, `LoadedAttachment` and `classify_attachment` exist only with `media`; `AttachOptions::asr_client`, `AttachError::Asr` and the `asr` module only with `asr` on Unix. A crate that transcribes audio enables `sven-tools-fs/asr`; one that builds `AttachOptions` with a struct literal ends it with `..AttachOptions::default()`. Without `asr`, audio for a model that cannot take it fails with `AttachError::TranscriptionUnavailable`.
- **sven-bootstrap** (**BREAKING**): without default features it is the minimal assembly - no `attach_file`, no images in `read_file`, no `provider: dbus`. A crate that depends on it with `default-features = false` and wants them enables `coding`, `research` or `dbus`. `sven-sdk`'s default features keep 2.0.0's behaviour.
- **sven-machines** (**BREAKING**): `ModeRegistry::default_registry()` (also `sven_sdk::machine::ModeRegistry`) no longer contains `ui-test`; a mode tied to one tool is registered by the assembly that compiles the tool in. Use `sven_bootstrap::mode_registry()` for every mode the build can run, or register `UiTestMachine` yourself.
- **sven-bootstrap** (**BREAKING**): `sven-tools-android` and `ui_test_dispatch` (`dispatch_ui_test_step`, `UiTestDevice`, `UiTestDispatchOverrides`, `StateReporter`) are behind the `android` feature, on by default. A crate that depends on `sven-bootstrap` with `default-features = false` and dispatches UI tests enables `android`.
- **sven-mcp**: `build_mcp_registry` takes the tools configuration and a `PathScope`; `SvenMcpServer::with_permission_requester` is gone.
- **sven-config** (**BREAKING**): the crate finds, layers, `${VAR}`-expands and merges the configuration file and reports the keys no section recognises (`ConfigDocument`, `Schema`, `default_true`); it defines no section any more, and `sven_config::{load, Config}` and every section type are gone. Each section is defined by the crate that reads it - the file format and its defaults are unchanged, and `crates/frontend/tests/config_golden.rs` pins that against every example the configuration docs give. **Migration**: `sven_config::Config` → `sven_bootstrap::Config` (`sven_sdk::config::Config` for an SDK application); `sven_config::load(path)` → `sven_bootstrap::Config::load(path)`, or `sven_frontend::Settings::load(path)` for the file with its `tui:` section; `ModelConfig`, `ModelParams`, `ProviderEntry` → `sven_model_drivers` (`Providers` names the `providers:` map); `AgentConfig`, `ToolsConfig` → `sven_bootstrap`; `CompactionStrategy` → `sven_turn`; `McpServerConfig`, `McpTransport`, `McpOAuthConfig` → `sven_mcp_client`; `AsrConfig` → `sven_tools_fs`; `GdbConfig` → `sven_tools_gdb`; `WebConfig`, `WebSearchConfig`, `LintsConfig` → `sven_tools_web`; `MemoryConfig` → `sven_tools_ctx`; `ContextConfig` → `sven_bootstrap`; `TuiConfig` → `sven_frontend`; `AgentMode` and `ApprovalMode` → `sven_vocab`, where they were already defined. `Config::model_reference()` is unchanged and `sven_model_drivers::config::model_reference` takes the two sections it reads. A program that reads only `Config` leaves the `tui:` section alone: it is not reported as unrecognised, and a `tui:` value of the wrong type no longer discards the rest of the file for it (`sven` itself still ignores the whole file then, with the warning it always logged).
- **sven-model-drivers** (**BREAKING**): `resolve_model_from_config(model, providers, spec)` and `ModelResolver::new(model, providers, spec)` take the `model:` and `providers:` sections instead of a `&Config`; `Config::resolve_model(spec)` is the shorthand. The `model:`/`providers:` types, the detection of an unconfigured model (`config::settle`) and the validation of token limits live in the new `config` module.
- **sven-tool-api** (**BREAKING**): `ToolEvent::McpServerAdded` is `McpServerAdded(String)`, the server's name; it carried a configuration nothing read. The crate no longer depends on `sven-config`.
- **sven-tool-registry** (**BREAKING**): `ToolPolicy::from_config(&ToolsConfig)` is `ToolPolicy::from_patterns(auto_approve, deny)`; `ToolsConfig::policy()` (`sven-bootstrap`) builds the configured one.
- **sven-turn, sven-executors** (**BREAKING**): `TurnLimits::from_agent_config`, `ThinkingBudget::from_agent_config` and `CompactionConfig::from_agent_config` are gone; `AgentConfig::turn_limits()` and `AgentConfig::compaction()` build them, and `TurnLimits::with_stream_idle_secs` sets the idle limit. `sven-executors` and `sven-control` no longer depend on `sven-config`.
- **sven-bootstrap** (**BREAKING**): `build_context_query_tools` and `ContextTool::new` take the `tools.context` section (`&ContextConfig`) instead of the whole `Config`. `sven-tools-gdb` is always linked, for the `tools.gdb` section; the `gdb` feature enables its `mi` feature, which carries the tools and `gdbmi`, so a build without it still loads a file that names the section.
- **sven-tools-gdb** (**BREAKING**): the tools (`GdbTool`, `GdbConnectTool`, ...) are behind the new `mi` feature, on by default; `GdbConfig` is always there. A crate that depends on it with `default-features = false` and uses the tools enables `mi`.
- **sven-commands** (**BREAKING**): `CommandContext<'a>` holds `providers: &Providers` and `mcp_servers: &McpServers` where it held `config: Arc<Config>`.
- **sven-tui** (**BREAKING**): `App::new` takes `sven_frontend::Settings`; the `tui:` section is no longer part of the session configuration.
- **sven-mcp**: `build_mcp_registry` takes `&sven_bootstrap::ToolsConfig`, and the crate depends on `sven-bootstrap`.
- **sven-tools-agent**: the `system` tool needs `sven-mcp-client` for the configuration it writes. **sven-tool-registry**: `ToolRegistry::execute_with_requester` and `execute_unattended` are gone - `execute` applies the tool's policy and the host's requester, if any.

### Added
- `sven_config::{ConfigDocument, Schema}`: the merged document - `load`, `from_yaml`, `decode`, `decode_pair`, `unknown_keys`, `warn_unknown_keys` - and how a section declares the keys it recognises (`Schema::{keys, fields, entries, value, ignored}`). Every section type has a `schema()`; `Config::schema()` and `Settings::schema()` compose them.
- `sven_bootstrap::Config::{load, from_document, settle, resolve_model, schema}`; `sven_frontend::{Settings, TuiConfig}`, the whole file with its `tui:` section (`Settings::load` is what `sven show-config` prints).
- `WebConfig::{fetch_tool, search_tool}` (`sven-tools-web`) and `MemoryConfig::tool` (`sven-tools-ctx`), which build the tool a section configures.
- `sven_frontend::SessionController` (with `SessionOptions`, `SessionSpec`, `Gates`, `SubmitError`, `machine_for`): open a kernel session, post a message under a mode or model that rebuilds it when it differs, resubmit an edited conversation, cancel, close. `KernelAgentSession::{spawn_unattended, detach, join}`.
- `sven_bootstrap::mode_registry()`: every mode this build can run. `sven-bootstrap`, `sven-sdk` and `sven` gain an `android` feature (on by default) for the `android` tool and the `ui-test` mode.
- Cargo features for what a build carries. `sven-bootstrap`, `sven-sdk` and the `sven` binary have the tool presets `coding` (attach images and audio, read images, transcribe speech) and `research` (read images) and `dbus` (brain's D-Bus model transport), all on by default; `sven-tools-fs` has `media` (on) and `asr`. Without default features `sven-bootstrap` and `sven-sdk` are minimal assemblies with no D-Bus; `sven --no-default-features --features minimal` carries no D-Bus either, which `xtask arch --profile minimal` enforces. `make check/features` lints, and `make test/features` (run by `make test`) tests, every feature-gated crate with its features off.
- `sven --approval auto|manual` (`sven_config::ApprovalMode`, in `sven-vocab`). `auto`, the default, runs every call the mode allows without a prompt; `manual` shows each call that is not read-only in the TUI - the tool and its command, path or arguments - and runs it only once approved, one call at a time, a `task` sub-agent's and an SDLC task child's calls included. `--approval manual` fails at start, before anything runs, where nobody could answer: with `--headless` or a PROMPT, when stdin or stdout is not a terminal, with a subcommand, as a team member, or in node-proxy mode.
- `sven-sdk`: `ApprovalPolicy::{Auto, Manual}`, `EngineBuilder::human_gates` (the handler that answers questions and, under `Manual`, approvals) and `EngineBuilder::park_questions`; `sven_sdk::tool::NO_USER_ANSWER`.
- `RuntimeBuilder::with_approval_mode`, `UserExecutor::with_approval_mode`, `KernelAgentSession::spawn_answering`; `sven acp serve --approval auto|manual`, whose manual permission requests name the call's capability under `_meta` `sven.capability` (`CAPABILITY_META_KEY`).
- `NO_USER_ANSWER` (`sven-vocab`, re-exported by `sven-tool-api`), `KernelChannels::{answer_unattended, closed}`, `RuntimeBuilder::with_parked_questions`, `AskQuestionTool::{parking, no_user}`.
- `PermissionPolicy::with_manual_approval`, `ToolCapability::is_read_only`, `Context::is_call_approved`.
- `Tool::call_capability`, `sven_tool_api::capability_by_action`, `ToolRegistry::capability_of_call`.
- `PermissionPolicy::ceiling_in_any_state`; `SystemTool::{with_allowed_modes, without_mcp_management}`.
- `sven acp serve --command-patterns JSON`; `ToolPolicy` is `Default`; `sven_tool_registry::policy::has_shell_operators`; `GdbTool::with_command_policy`; `UserExecutor::with_preapproval`, `GateApprover::with_preapproval`, `sven_executors::Preapproval`.
- `ChildRunContract` (`sven-hsm`): the capabilities, budgets and deadline a child run holds; `narrow` only ever tightens them. `PermissionPolicy::{allows, allows_in_every_state, requires_approval, ceiling_in, ceiling_in_every_state, intersect}`, `ToolCapability::ALL`, `known_capability_for_tool_name`.
- `sven-kernel`: `CancelScope`, `DeadlineTimer`, `ChildRun`, `ErasedRuntime::spawn_child_run`, `Runtime`/`ErasedRuntime::{cancel, cancel_scope}`, `RUN_CANCELLED`, `EventSink::closed`.
- `ToolRegistry::remove`, the `tools.disabled` configuration, `agent.child_run_timeout_secs` (default 3600).
- `sven acp serve --max-tool-rounds / --max-output-tokens / --wall-clock-secs / --disable-tool / --permission-timeout-secs`; its prompt responses report the turn's token usage.
- `sven_team::limits` (`MemberLimits`, `TokenAllowance`, `TeamConfig::{reserve_tokens, settle_tokens}`), `TeamConfigStore::{upsert, reserve_tokens, settle_tokens}`, `TeamDefinition::apply_to`; `GateApprover` and `ChildApprover` in `sven-bootstrap`; `sven_sdk::machine::GatedCall`.

### Changed
- **One controller opens every session.** The TUI, the headless runner (`KernelAgent`, `RuntimeRunner`) and the ACP server open their kernel sessions through `sven_frontend::SessionController` instead of each assembling a `RuntimeBuilder`: the machine for a mode, the permissions, the approval mode, the model, the MCP manager shared across rebuilds and who answers questions and approvals (`Gates::{Unattended, Modal, Host}`) are written once. Behaviour is unchanged: a mode or model change rebuilds the session with the conversation carried over, and a headless run answers its gates at once. `sven-ci`, `sven-acp` and the `sven` binary depend on `sven-frontend`, which depends on `sven-bootstrap` without default features.
- Every configuration file keeps loading exactly as before: the same layering and `${VAR}` expansion, the same warnings, the same defaults.
- **No capability asks a person by itself** (**BREAKING**, sven-hsm, sven-sdk). `ExecuteShell` and `DeleteFile` no longer need an approval wherever they are allowed; a call waits for a person only where the policy requires approval (`PermissionPolicy::with_manual_approval`: every capability that is not `ToolCapability::is_read_only`). An approval lets exactly the call it was given for run - the next call of the same capability is asked about again - instead of granting the capability for the rest of the session. What a state allows is unchanged.
- **Approvals are auto by default, manual on request, in every session kind.** Under auto every call the mode allows runs without a prompt - TUI, headless and CI, SDK, SDLC task children, `task` sub-agents, team members - and the `UserExecutor` approves a machine's decision approval (SDLC `need_approval`) at once. Under manual every call that is not read-only goes to the session's approval channel, one call at a time. The TUI used to ask once per session for `ExecuteShell` and then never again; now it asks nothing unless started with `--approval manual`. The unused projection-driven approval UI (`UiMode`, `App::handle_projection_update`) is gone.
- **A `task` sub-agent is held to its parent's authority and approval mode.** Its permission request names the call's capability under `_meta` `sven.capability`, in either approval mode; a request that does not is held to what its tool's name says but never taken for a read (an MCP server may name a tool `read_file`), and an unknown tool counts as `NetworkAccess`, as in the kernel; a call outside the parent's ceiling is refused without asking anyone. Within it the call runs, unless the parent runs under manual approval - then every call of the sub-agent that is not read-only is shown on the parent's own approval prompt with the tool and its command or path - or is driven by an IDE over ACP, which is asked. The sub-agent is started with the parent's approval mode and command patterns. Sub-agents only start in a mode within the parent's ceiling (an SDLC session starts none), run under the parent's disabled tools and budgets, wait for approvals until their deadline, and are reported as failed when they exit or time out before finishing.
- **An ACP session runs in its mode.** `session/set_mode` rebuilds the session in the new mode, carrying the conversation, working directory, model and MCP servers; it used to change only a label, so a sub-agent started in `research` mode kept the agent-mode tools and policy. It is refused (`Invalid request`) while a prompt turn runs on the session. A model the agent switches to (`system` switch_model) now takes effect in an ACP session from its next turn; it was ignored.
- **Nothing waits for a person who is not there.** In a session nobody is at - headless and CI runs, `acp serve`, team members, `sven agent step`, a supervised session, an SDK host without a handler - a question is answered at once with `NO_USER_ANSWER` ("No user is available to answer this question. Proceed on your best judgement and state the assumption you made."). A question a handler or the TUI drops without replying gets the same answer, instead of leaving the run waiting (the TUI's used to be answered with an empty string). A dispatched ui-test step that needs a person - a value to enter, a secure screen to act on - fails with that reason instead of parking forever. A secure-screen hand-off answered with anything but "Done" ("Cancel") fails the step; it used to advance as if done. `ask_question` never reads stdin.
- **Tools are classed by what they do.** `memory` set/delete and `semantic_memory` remember/forget are `WriteFile`, their reads `ReadFile`; `context` query/reduce is `NetworkAccess`; `system` switch_mode/switch_model is `ReadFile`, remove_mcp_server `WriteFile`, add_mcp_server `ExecuteShell`; `todo`, which changes only the session's list, is `ReadFile`; the team tools declare theirs. So a read-only mode refuses a memory write, and manual approval asks about it but not about the todo list.
- **The model cannot widen its own mode.** `system` switch_mode switches only to a mode that can do nothing, in any of its states, that the starting mode cannot do in one of its own (a research session cannot switch to `sdlc` and write in its Execution state; an `agent` session can); MCP servers are managed only in agent mode, never from a research or sub-agent session.
- **`sven mcp serve` runs every served tool when the client calls it**, since the client applies its own permission UI; it refused `shell`, `write_file` and `edit_file`. Its file tools and shell working directory are confined to the directory it starts in, and its shell applies `tools.deny_patterns`. A tool whose policy is `Deny` never runs from any registry.
- **A permission request to an ACP client is always bounded** (**BREAKING**, sven-acp). `SvenAcpAgent::with_permission_timeout` and `serve_stdio_with` take a `Duration`; a `task` parent passes its sub-agent the time left before the contract's deadline, or nothing (the 60-second default) when the contract has none.
- **Every child run is held to a contract.** A child holds only what its parent holds in the spawning state, narrowed by the spawner's terms; cancelling, aborting or dropping the parent cancels its children; `ErasedRuntime::spawn_child_run` applies the contract's policy and cancels the run at its deadline.
- **Headless SDLC children now follow the session's gates.** A task child's questions go to the parent session's question channel - answered by a person in the TUI, with the no-user answer when nobody is there - and its approvals follow the parent's approval mode (given at once under auto, the parent's approval channel under manual), instead of ending the task. They hold only what the parent holds in `Execution` (no network), take at most `agent.max_tool_rounds` rounds, write at most the session's configured output cap per response, and stop after `agent.child_run_timeout_secs`; their tool calls in flight are aborted with them.
- **The round default for `RuntimeBuilder` sessions now honours `agent.max_tool_rounds`** (default 200); CLI, TUI and ACP sessions previously stopped at the reactive machine's built-in 16.
- A question or approval still pending when its run stops is withdrawn from the frontend.
- Team members are held to their team's limits: `deny_tools`, `max_iterations` and `token_budget`. The budget is reserved per run under the team-config lock and charged with everything the run and its sub-agents used; a member never waits for a person. `sven team start` writes the team config (under the lock) before spawning. Teammates honour `--model` and their definition's instructions, back off and then fail on an unreadable team config, and do not repeat their initial task on a restart. Team-config writes are locked across processes.

### Fixed
- **A typed call describes its schema in the prompt.** `Method` sent its JSON schema only as the request's response format, which a provider that cannot constrain decoding (a local model) ignores, so the model was asked for an object whose fields it was never told. The call's instructions now end with the schema.
- An SDK engine offered the `ui-test` mode in every build, and its agents had no `android` tool, so every step called a tool that did not exist. The mode is offered only where the tool is compiled in, and a `ui-test` session is given the `android` and `ask_question` tools whatever its toolset. A build without the `android` feature lists no `ui-test` mode, refuses to resume an agent in it, and `sven agent-dispatch` answers a `ui-test` request with the reason.
- `tools.deny_patterns` and `tools.auto_approve_patterns` did nothing: nothing read them. They match the command text as written, and are a convenience, not a security boundary. A shell command whose text matches a deny pattern is refused in every approval mode - by the `shell` tool, sub-agents, `sven mcp serve` and the GDB tool's host commands (the shell side of `shell`, `!`, `pipe`, `pipe -d` and `|`, and the debug server, whether given as `server_command` or `command`). Under `--approval manual` a command matching an auto-approve pattern runs without asking, a sub-agent's or SDLC task's included, unless it contains `;`, `|`, `&`, `<`, `>`, a backtick, `$(` or a line break.
- An approval prompt for the shell tool shows its command (`shell_command`), not its raw arguments.
- `gdb` start_server refuses a `target` that is not a device name (letters, digits, `_ - . +`): it was spliced unquoted into the shell command that starts the debug server.
- `spawn_teammate` no longer passes an undefined `--team-lead-peer` flag that made every spawned teammate fail to start.
- A teammate started with a `task_prompt` puts it on the task board as its first task; it was dropped.
- A turn's output-token limit applies even when the model's context window is unknown.
- `agent.stream_idle_timeout_secs` no longer draws an unrecognised-key warning.
- The README gave `chat` as the default mode and documented a `SVEN_MODE` variable that nothing reads; the default is `agent`.

## [2.0.0] - 2026-09-30

### Migrating an SDK application from 1.x
- `Agent::send` returns a `RunOutcome`; read `.reply` where the string was used, and match `conclusion` (`Success`, `Cancelled`, `Timeout`, `BudgetExhausted`, `Waiting`).
- An `Engine` offers no built-in tools unless asked: add `.toolset(Toolset::coding())` (or `research()`) to keep them.
- A question the model asks parks the run (`RunConclusion::Waiting`, `RunOutcome::question`); answer it with `Agent::answer`.
- `SVEN_STREAM_CHUNK_TIMEOUT_SECS` is gone; set `agent.stream_idle_timeout_secs` in the configuration.
- `RunOutcome` and `Question` are `#[non_exhaustive]`: read their fields, do not construct them.
- `HumanGate::Approval` carries `call: Option<GatedCall>` (the tool's name and arguments it gates); a pattern that names the variant's fields needs `call` or `..`.
- `CallError` is `#[non_exhaustive]` and gains `Stopped { conclusion }`; match it with a wildcard arm.
- The learning subsystem is gone (`sven learn`, `/learn`, `tools.memory.learning`, the `AssimilateKnowledge` and `IngestDocument` capabilities); an old `learning:` section loads and is ignored with a warning.
- The built-in file tools are built with a `PathScope` (`::default()` for none); `RuntimeContext`/`AgentRuntimeContext` gain `path_scope`.
- `RunConclusion` serializes as its snake-case name (`"budget_exhausted"`), so a host can store how a run ended.

### Changed
- **BREAKING (sven-tools-fs, sven-tools-web, sven-tools-exec)**: the path-taking tools are built with a `PathScope`. `ReadFileTool`, `WriteTool`, `EditFileTool`, `FindFileTool` and `GrepTool` are no longer unit structs: construct them with `::default()` (unconfined, as before) or `::new(scope)`. `ShellTool` gains a `scope` field (`ShellTool { timeout_secs, ..Default::default() }`), and `AttachFileTool` and `TaskTool` gain `with_scope`.
- **BREAKING (sven-bootstrap, sven-turn)**: `RuntimeContext` and `AgentRuntimeContext` gain a `path_scope` field, which carries the scope to the built-in tools; a struct literal without `..Default::default()` adds it. The CLI and TUI leave it unconfined.
- **BREAKING (sven-sdk)**: typed calls take bounds: `Agent::call_with` and `Engine::call_with` accept `RunOptions` covering the whole call, correction attempts included, and a call a bound stopped fails with the new `CallError::Stopped { conclusion }`. `CallError` is `#[non_exhaustive]`. `sven_sdk::schemars` re-exports the schema crate a method's return type derives `JsonSchema` from.
- **BREAKING (sven-sdk)**: `HumanGate::Approval` carries `call: Option<GatedCall>`, the tool call it gates (name and arguments), so an application can decide per tool rather than per capability. A pattern that names the variant's fields needs `call` or `..`. Underneath, `Effect::RequestHumanApproval` and `ApprovalRequest` carry it too.
- **BREAKING**: the stream idle timeout is configuration: `agent.stream_idle_timeout_secs` (default 300) replaces the `SVEN_STREAM_CHUNK_TIMEOUT_SECS` environment variable, so an embedding application sets it per engine rather than per process. **Migration**: move the value into the config file (`${VAR}` expansion still lets the environment supply it). `sven_turn::stream_turn` takes `impl Into<TurnLimits>` (a `ThinkingBudget` still converts) and `TurnExecutor::with_thinking_budget` is `with_turn_limits(TurnLimits::from_agent_config(..))`.
- **BREAKING (sven-sdk)**: a question the model asks parks the run instead of blocking it. The run ends with `RunConclusion::Waiting` and `RunOutcome::question` (`Question { id, prompt, options }`); `Agent::answer(id, text)` (or `answer_with(id, text, RunOptions)`) continues it, also on an agent suspended and resumed in another process. The answer becomes the result of the `ask_question` call that asked. `Toolset::coding()` and `Toolset::research()` now offer `ask_question`; asking parks the run. `RunOutcome` and `Question` are `#[non_exhaustive]`. **Migration**: handle `RunConclusion::Waiting` where conclusions are matched exhaustively. Underneath: `RunConclusion::Waiting` concludes as an unknown outcome (no reward is stamped), and `sven-ci` maps its needs-a-human exit to it; a parked question records the conversation's id for the call that asked (`PendingQuestion::call_ref`, `Event::QuestionAsked::call_ref`), without which an answer after a restart had no call to attach to; the kernel retires a parked call from its in-flight work, so a run parked on a question reaches quiescence instead of waiting forever; `ToolSetProfile` routes `ask_question` through `Questions::{Answered, Parked, Unavailable}` instead of an optional channel.
- **BREAKING (sven-sdk)**: `ApprovalPolicy` gains `Ask`, built with `ApprovalPolicy::ask(|gate: HumanGate| ...)`: the application answers each approval request and question through the reply channel the gate carries, now or later. `ApprovalPolicy` is no longer `Copy`/`PartialEq`.
- **BREAKING (sven-sdk)**: `Agent::send` returns a `RunOutcome { conclusion, reply, usage }` instead of the reply string, and `Agent::send_with(text, RunOptions)` bounds a run: `RunOptions::cancel(CancelToken)`, `::deadline(Duration)` and `::max_output_tokens(u64)`. `conclusion` is a `RunConclusion` (`Success`, `Cancelled`, `Timeout`, `BudgetExhausted`); a turn wrapped up because the tool-round budget ran out reports `BudgetExhausted`, not `Success`. `Usage` counts are `None` when the provider reported none. A run stopped by a bound is an outcome, not an error, and its history and kernel state are kept. **Migration**: read `.reply` from the outcome where the string was used.
- **BREAKING (sven-sdk)**: an `Engine` gives its agents no built-in tools unless asked. `EngineBuilder::toolset(Toolset)` selects them: `Toolset::none()` (the default: no built-in tools and no MCP servers, only tools registered with `EngineBuilder::tool`), `Toolset::coding()` and `Toolset::research()`. **Migration**: an application that relied on the built-in tools adds `.toolset(Toolset::coding())`. Underneath, `RuntimeBuilder::with_builtin_tools(BuiltinTools)` selects the same sets for any surface (`BuiltinTools::Detect` keeps the application's detected profile), and the reactive agent's clarification post-check only routes a closing question to `ask_question` when the session registers that tool.

### Removed
- **BREAKING (sven-memory, sven-vocab, sven-hsm, sven-executors, sven-bootstrap, sven-config, CLI)**: removed the learning subsystem. sven is an agent execution framework; training a model on what an agent learned belongs to the application that does it, built on `sven-sdk`. Deleted: the `assimilate_fact` and `ingest_document` tools (`AssimilateFactTool`, `IngestDocumentTool`, `ProvenanceIndex`); the pending-facts ledger (`PendingFactsLedger`, `LedgerEntry`, `PendingFactRecord`, `DocumentRecord`, `FrozenProbe`, `LedgerError`); the drain and its submitters (`PendingFactsDrain`, `FactSubmitter`, `FactOutcome`, `FactReport`, `GateNumbers`, `DrainError`, `claim_sole_drain`, `LocalFactSubmitter`, `LocalStudy`, `submitter_from_config` and the `*_PLACEHOLDER` constants); `sven_memory::{diagnose, format_report, DoctorReport, DoctorCheck, CheckStatus}`; the rule expander (`sven_memory::{expand, Instance, Split}`) and `sven_vocab::rule`; `sven learn flush` and `sven learn doctor`; the `/learn` slash command and the `knowledge-extract` persona; `LearningConfig` (`tools.memory.learning`); `ToolCapability::AssimilateKnowledge` and `ToolCapability::IngestDocument`; `KnowledgeApprovals` and `UserExecutor::with_knowledge_approvals`; `ProvenanceSink` and `ToolExecutor::with_provenance_sink`; `LedgerAdmission` and `FactSource::ledger_admission`; the `fact_ledger`, `provenance_index` and `knowledge_approvals` fields of `IntegrationProviders`. **Migration**: a `tools.memory.learning` section still loads and is ignored with one warning; delete it to silence the warning. sven no longer reads or writes `~/.config/sven/memory/pending-facts.jsonl`, its `.cursor.json` or `~/.config/sven/memory/learning/`; keep them for whatever trains on them, or delete them. A match on `ToolCapability` drops the two arms, and a permission policy that listed them drops them; a tool of your own that declared either picks the bucket describing what it touches (`ReadFile`, `WriteFile`, ...), and asks for a human through `ApprovalPolicy` or a policy's `require_approval`. A tool name starting with `assimilate_` or `ingest_` is no longer special in `capability_for_tool_name`. Semantic memory (`semantic_memory`, recall framing of records stamped with provenance or a session scope), parked questions (`QuestionLedger`, `sven questions`), `ContentDigest`, `FactSource` and `ToolOutput::provenance` are unchanged.
- **BREAKING (workspace)**: `sven-machines` depends only on `sven-hsm` and `sven-vocab`. Removed the `sven-llm` crate: `ThreadStore` is `sven_executors::ThreadStore`, `TurnRequest` and `TURN_KIND` are in `sven_vocab` (`sven_executors::turn::TURN_KIND` is gone), and its unused `LlmError` is deleted. `AgentRuntimeContext` moved to `sven_turn`. `sven_machines` no longer re-exports `sven-turn` items (`prompts`, `stream_turn`, `ThinkingBudget`, compaction, ...); import them from `sven_turn`. The unused `sven_machines::{Session, TurnRecord}` are deleted.
- **BREAKING (sven-hsm, sven-executors)**: removed `Effect::CreateCheckpoint`, `Effect::RollbackToCheckpoint` (and their `EffectKind`s), `ToolCapability::Rollback`, `CheckpointExecutor` and `CompositeExecutorBuilder::{with_checkpoints, with_checkpoint_slot}`. No machine emitted either effect, and creating a checkpoint ran `git stash push --include-untracked`, which takes the user's uncommitted work out of the worktree. A match on `Effect`, `EffectKind` or `ToolCapability` drops those arms; a policy that listed `Rollback` drops it.
- **BREAKING (workspace)**: removed the `sven-tools` re-export crate. Import the `Tool` trait and its vocabulary (`Tool`, `ToolCall`, `ToolOutput`, `ApprovalPolicy`, `PermissionRequester`, `events`, `tool_summary`) from `sven-tool-api`, and `ToolRegistry`, `ToolSchema`, `SharedTools`, `SharedToolDisplays` and `ToolPolicy` from `sven-tool-registry`, which also re-exports the common `sven-tool-api` items.
- **BREAKING (workspace, CLI, docs, site)**: removed the P2P node and the managed-agents control plane. Deleted the `sven-p2p`/`sven-node*`/`sven-cloud*`/`sven-companion`/`sven-metering`/`sven-wire`/`sven-tools-p2p` crates, the `sven node`/`sven connect`/`sven peer`/`sven cloud`/`sven share` subcommands, the `--node-url` proxy modes of `sven acp serve`/`sven mcp serve`, the operator console and its `/tenant` and `/share` slash commands, the `docs/08-node.md`/`docs/09-collaboration.md`/`docs/technical/node.md`/`docs/technical/session-room-protocol.md` guides, and the P2P marketing section on the site. Everything sven does locally is unaffected: the TUI, the headless CI runner, workflows, teams and tasks, skills, the knowledge base, GDB debugging, MCP (server and client), ACP, the scheduler, channels, email, calendar, voice, and semantic memory all stay.

### Added
- **sven-sdk**: `EngineBuilder::project_root(path)` makes a directory the agents' world. The built-in file tools (`read_file`, `write_file`, `edit_file`, `find_file`, `grep`, `attach_file`) resolve relative paths against it and refuse any path that resolves outside it, symlinks included; `shell` and `task` start there and refuse a `workdir` outside it; the audit log is `<root>/.sven/audit.jsonl`; skills, personas, knowledge and the project context file are discovered from it. A shell command can still reach outside the root: it confines the file tools and where commands start, not a command. `Engine::project_root` reads it back; `build` fails with `CallError::Precondition` for a root that is not an existing directory. Without a root nothing changes.
- **sven-tool-api**: `PathScope` (and `PathScopeError`), the one path-confinement rule: `..` resolved lexically, symlinks followed through the longest existing prefix, a dangling symlink refused.
- **samples/agent/task**: an application on `sven-sdk` alone that drafts and publishes release notes with three tools of its own, bounded runs, a parked question answered after a suspend and resume, an approval the application decides by checking the draft, an independent check and an ATIF trajectory. `--demo` runs on a scripted model.
- **sven-sdk**: `model::ToolContentPart` is exported, so a multi-part tool result can be read through the facade.
- **sven-sdk**: `Agent::trajectory()` exports the agent's work as an ATIF document (`sven_sdk::atif`), built from the conversation the kernel holds and recording the model and the tool definitions it was offered. `AgentState` records both (older states read back with none).
- **`xtask arch`**: `[[forbidden]]` rules in `architecture.toml`, checked transitively over normal dependencies (`error[ARCH-010]` names the offending path). `sven-machines` may not reach the model, tool, turn, executor, kernel, config or workspace crates, and `sven-hsm` may not reach the model, tool or config crates.
- **`formal/`, `make formal`**: a machine-checked TLA+ model suite for the HSM kernel, modelled on an existing service's suite. `Hsm.tla` states what `crates/hsm/src/dispatch.rs` promises for *every* state and *every* event rather than for the transitions a test author thought of: that between dispatches the set of states the machine is inside is exactly the active leaf and its ancestors, each entered once and exited once; that a transition between two states under a shared ancestor never exits and re-enters it; that every state/event pair ends in a transition, an internal transition or an explicit refusal; and that a dispatch returns. `Submachine.tla` checks that a child hands control back exactly once, and `EffectDelivery.tla` checks what `sven-kernel`'s `run_effects` does with an effect the policy refuses. Ten of the sixteen configurations are *expected to fail* and the runner checks that they do, on a named property: seven pin down a design the engine rejected or a behaviour it had until this change (exiting from the handling state instead of the active leaf, taking the source's parent as the LCA, treating a self-transition as local, the unguarded drill, the unrestricted restore, and the two consequences of not checking a newly installed child), two are tracked gaps the code does not close today (`NoOrphanedChild`, `NoSilentStall`), and one prices a deliberate trade-off (`InnocentEffectSurvivesARefusal`). A suite in which everything passes cannot show it is checking anything. `formal/README.md` says what each model establishes and what it assumes; the `tla2tools.jar` it runs on is pinned and SHA-256-verified by `formal/fetch-tools.sh` and never committed. Not part of `make check` (it needs a JRE and a download); `make formal` runs it in about a minute.
- **`AGENTS.md`, `docs/technical/crate-architecture.md`**: rewritten against the final post-refactor graph (Phase 7.6 of the refactor plan). Both had drifted badly across the refactor's earlier phases - `AGENTS.md`'s crate table and "Making cross-cutting changes" checklist still named pre-split crates (`sven-tools`'s now-deleted `builtin/` directory, the monolithic `sven-model`) and described a `UiEvent`→`AgentEvent` "adapter" that Phase 3 deleted (both are now plain aliases for the same `sven_vocab::SessionEvent`); `crate-architecture.md` was far worse - a hand-drawn 5-layer ASCII diagram and full per-crate writeup describing `sven-core`/`sven-runtime`/`sven-graph`/`sven-input`/a Slint GUI, all renamed or deleted, and actively recommending the dead graph DSL ("prefer authoring a new `Graph` via `GraphBuilder`... over writing a new hardcoded Rust machine") as the preferred way to add a machine - guidance that would send a future agent at a subsystem deleted in Phase 1.3 for being dead *and* broken. `crate-architecture.md` is rewritten to **not** duplicate the per-crate inventory a second time - it now points to `AGENTS.md`'s crate table (one line per crate, organized by the current 10-tier system) and `architecture.toml` (mechanically authoritative, checked by `xtask arch` on every `make check`) instead, keeping only the narrative content neither of those can carry (why tiers, testing strategy per tier, rules for adding new code). This consolidation is itself the fix for how the old version went stale: it was hand-maintained in a third place nothing ever checked against the real graph.
- **`sven`**: `sven migrate-sessions [--dry-run]` (Phase 7.2 of the refactor plan) - one-shot bulk conversion of every legacy `.yaml` chat under `chat_document::chat_dir()` to the ATIF `.json` trajectory format, via a new `sven_session_store::migrate_legacy_chats`. Idempotent (never overwrites a session that already has a `.json` file) and non-destructive (original `.yaml` files are never touched). **Plan correction**: the plan's Phase 7.1/7.2 premise - "port `tui/app/session_manager.rs` to `trace_session`" and "delete `chat_document.rs` + `conversation.rs`" - is stale. Both migrations already happened in earlier phases of this refactor: `chat_document.rs`'s own module doc already states "nothing in sven ever writes a `.yaml` file anymore"; its one remaining reference in `session_manager.rs` is a test pinning the legacy-import path (`from_trajectory_into_legacy_import_produces_working_entry`), and `sven-ci`'s `conversation.rs`/`ConversationRunner` is deliberately kept as the `--resume` path for legacy markdown conversation files (`src/run/ci.rs`, explicitly commented `// Legacy: resume via ConversationRunner`). Deleting either would be a **regression** - it would break resuming/opening any session saved before the ATIF migration - not a cleanup. Both stay as permanent, intentional legacy-read support; only the missing "bulk migrate" tool from 7.2 was real, and is what this entry adds.
- **`sven`**: split `trace_session.rs`'s 1281-line (of 2609) `#[cfg(test)] mod tests` into its own file, `trace_session_tests.rs`, via `#[path]` - shrinking the "real" file from 2444 (its `[[allow.large_file]]` high-water mark) to 1331 lines. Prompted by needing to add the `migrate_legacy_chats` tests above without growing an already-oversized allowlisted file further; `xtask arch --bless` regenerated the allowlist (dropping the old 2444-line entry, adding a fresh 1287-line one for the new test file, still over 800 but a new file with no history to ratchet against).
- **`sven-frontend`**: removed 4 confirmed-dead parameters from `kernel_session_task`/`run_kernel_session_task` (Phase 7.3 of the refactor plan, which cited "14 positional args, 5 unused" - found 4 here, `#[allow(clippy::too_many_arguments)]` still present on both since even trimmed they're at 10/12) - `_shared_tools`, `_shared_tool_displays`, `_buffer_store`, `_mcp_refresh_rx` were already underscore-prefixed (never read in the function body) and are now gone from the signature entirely, along with the matching dead local-variable computations at both call sites in `sven-tui` (`app/run.rs`, `app/session_lifecycle.rs`) and the crate's own test helper. Mechanical and low-risk (grep-verified dead, not a redesign); a full options-struct/builder for the remaining ~10-12 args was considered and not done - this function has exactly 2 call sites, both internal to `sven-tui`, which doesn't clear the bar for a builder abstraction over a plain positional list. Surfaced `sven-tools-fs` as a newly-dead direct dependency of `sven-frontend` (its only use was the now-removed `OutputBufferStore` parameter) - removed.
- **`sven-mcp`/`sven-acp`**: standalone `sven-mcp`/`sven-acp` binaries (Phase 6.2 of the refactor plan) - the same MCP server and ACP agent as `sven mcp`/`sven acp`, buildable and runnable without linking the rest of the monolithic `sven` binary's closure (no TUI, no unrelated protocol servers). Each crate gained a `cli` module carrying its own clap grammar + handler, shared verbatim between its standalone `[[bin]]` and the monolithic `sven` binary's `Commands::{Mcp,Acp}` dispatch (which now just re-exports and calls into it) - avoiding the alternative of two copies of CLI code drifting apart. **Verification**: `cargo build --workspace --all-targets` / `xtask arch` (incl. `--profile minimal`) / `make check` / `make test` / `make tests/e2e/basic` (353/353) all green; `sven --help`/`sven {mcp,acp} --help`/`sven completions bash` diffed identical against pre-split; each new binary's `--help` smoke-tested directly.
- **`xtask`**: implemented the `--profile <name>` forbidden-crate check (Phase 6.3 of the refactor plan; the flag itself and a "not yet implemented" stub had existed since Phase 0.1). `cargo run -p xtask -- arch --profile minimal` shells out to `cargo tree -p sven --no-default-features --features minimal -e normal` and fails with `error[ARCH-007]` if the resolved closure contains any of `slint`/`ratatui`/`git2`/`openssl-sys`/`webauthn-rs`/`portable-pty`/`gdbmi`/`axum`/`teloxide`/`rusqlite`/`nvim-rs`. Wired into `make check/arch` (and therefore `make check`) unconditionally - the check is a `cargo tree` invocation with no compilation, ~1s, so there's no reason to defer it to a separate slow job the way the actual cross-target build below is. Added a `minimal-profile` CI job (`.github/workflows/ci.yml`) that both runs this check and does a real `cross build -p sven --no-default-features --features minimal --target aarch64-unknown-linux-musl` - proving the profile cross-compiles for a real constrained target, not just resolves on the host. **Not verified locally**: this sandbox's rustup install is root-owned, so `rustup target add aarch64-unknown-linux-musl` fails for the non-root build user; the job's structure mirrors the existing (presumably CI-verified) `build-linux-aarch64` release job's `cross`/target pattern, but the actual cross-compile has only been confirmed to type-check via `cargo tree`, not to build.
- **CI**: removed `libfontconfig-dev` from every `apt-get install` in `.github/workflows/{ci,release}.yml` (5 steps in `ci.yml`, 2 in `release.yml`, 3 of them otherwise-empty "Install Linux build dependencies" steps deleted outright). Dead since Phase 1.2 deleted `crates/gui` (Slint) - `Cross.toml`'s comment already noted the same removal for its own `pre-build` step, but the two GitHub Actions workflow files were missed. Confirmed via `cargo tree -e normal | grep -i fontconfig` (no output) before removing.
- **`sven` binary**: `[features]` on the root crate (Phase 6.1 of the refactor plan) - `tui` (`sven-tui` + `ratatui`), `network` (`sven-acp`/`sven-mcp`/`sven-team`), `gdb` (forwards to `sven-bootstrap/gdb`), and `minimal` (none of the above - headless CI/tool/index/map/tee/reduce only). `default = ["tui", "network", "gdb"]`, so the default build's behavior, `--help` output, and dependency closure are unchanged - verified via `cargo build --workspace --all-targets` / `xtask arch` / `make check` / `make test` / `make tests/e2e/basic` (353/353) all green with default features. The gated `Commands` enum variants and their `run::*`/`cli::*` handler modules disappear together under `#[cfg(feature = "network")]` so the dispatch `match` stays exhaustive; the bare-`sven`-with-a-TTY default action falls back to a clear `anyhow::bail!` explaining which feature to rebuild with, rather than failing to compile or panicking. `cargo tree -p sven --no-default-features --features minimal -e normal` confirms `ratatui`/`git2`/`openssl-sys`/`webauthn-rs`/`portable-pty`/`gdbmi`/`axum`/`rusqlite`/`nvim-rs`/`slint` are all absent from the resolved closure. Getting `gdbmi` excluded required `sven-bootstrap`'s dependency edges (from both this crate and `sven-ci`, its only two consumers reachable in a minimal build) to set `default-features = false` and have the root crate's own `gdb` feature forward `sven-bootstrap/gdb` explicitly - Cargo's per-target feature unification means a single un-disabled edge anywhere in the graph re-enables a dependency's default features workspace-wide for that build target, silently defeating the exclusion.
- **`sven-bootstrap`**: new `gdb` cargo feature (default-on, Phase 6.1 of the refactor plan), gating the `sven-tools-gdb` dependency and both `GdbTool` registration sites in `registry.rs`. Previously the GDB/MI tool suite (and its `gdbmi` dependency) was linked into every build on unix targets unconditionally (`#[cfg(unix)]` only); it is now `#[cfg(all(unix, feature = "gdb"))]`, so a build that disables the feature (`--no-default-features`) drops `gdbmi` and its closure entirely, verified via `cargo check -p sven-bootstrap --all-targets --no-default-features`.

### Fixed
- **sven-executors**: the verifier's path jail follows symlinks, so a `FileExists`, `FileHash` or `JsonPredicate` spec can no longer read a file outside its root through a link inside it. A relative path whose `..` stays inside the root is now accepted.
- **sven-tools-web**: `grep` passes its pattern and path to `rg`/`grep` after `--`, so a model-supplied value shaped like an option (`--pre=<cmd>` runs a command) is searched for rather than obeyed.
- **`sven-turn`**: the system prompt sent the model to a `load_skill` tool that does not exist; it now names the `skill` tool and its `load` action, and no longer leaks source indentation into the paragraph. The skill docs said the same and described a per-agent knowledge hint that was never implemented; both are corrected.
- **`sven-executors`, `sven-machines`, `sven-vocab`**: a tool call refused before it ran - a human rejected it, the permission gate forbade it, tools were disabled, no executor could take it - got a `ToolFailed` but no result in the conversation thread, so the next request carried an assistant tool call with no answer, which hosted providers reject. The turn executor now answers every such call in the thread before calling the model (`ThreadStore::answer_open_calls`), with the reason the machine recorded (`TurnRequest::refused_calls`) or a generic one.
- **`sven-machines`, `sven-kernel`**: an approved tool call never ran. `loop_core` granted the capability and started a new model turn instead of issuing the held call, leaving the call in history with no result; it now issues the call exactly as proposed. The kernel also served a quiescence capture while an approval request was waiting for its answer, so an SDK run ended before a host that answers asynchronously could reply; a pending approval now counts as in-flight work like a running tool call. An approval request no executor could put to anyone is answered `HumanRejected` rather than `EffectFailed`.
- **BREAKING (CLI)**: `--load-trace PATH` with no file at `PATH` fails instead of silently starting a fresh session, which ran the task without the history it was meant to continue. `--trace PATH` still starts a new session on a fresh path. **Migration**: use `--trace` where the file is meant to be created on the first run.
- **`sven-bootstrap`, `sven-config`**: a sub-agent spawned by the `task` tool, and the research sub-agent, lost a named `providers:` entry's endpoint, key and mock script and fell back to the driver's defaults; under the mock provider it was handed a model name it could not resolve. Sub-agents are now given the provider alias the active model came from (`Config::model_reference`), so they resolve the same endpoint and key as their parent.
- **BREAKING (CLI)**: `--load-trace PATH` with no file at `PATH` fails instead of silently starting a fresh session, which ran the task without the history it was meant to continue. `--trace PATH` still starts a new session on a fresh path. **Migration**: use `--trace` where the file is meant to be created on the first run.
- **`sven-bootstrap`, `sven-config`**: a sub-agent spawned by the `task` tool, and the research sub-agent, lost a named `providers:` entry's endpoint, key and mock script and fell back to the driver's defaults; under the mock provider it was handed a model name it could not resolve. Sub-agents are now given the provider alias the active model came from (`Config::model_reference`), so they resolve the same endpoint and key as their parent.
- **BREAKING (CLI)**: a headless run with a positional PROMPT no longer reads stdin unless `--stdin` is given. It read any non-terminal stdin to end, so under a CI runner, service manager or tool harness that hands the child an inherited pipe nobody writes to or closes, a run that already had its task waited forever. Whether stdin is read is now decided from the arguments alone (`Cli::reads_stdin`): always without a PROMPT (stdin is the task), and alongside one only with `--stdin`, which appends it to the prompt as before. Migrate `cmd | sven "fix these errors"` to `cmd | sven --stdin "fix these errors"` and `sven 'task1' | sven 'task2'` to `sven 'task1' | sven --stdin 'task2'`; `cmd | sven`, `sven map` and `sven reduce` are unchanged.
- **`sven-hsm`, `sven-kernel`, `sven-executors`, `sven-machines`**: an effect that was not carried out left the machine waiting forever. A `CompositeExecutor` with no slot for an effect (an unrecognised `CallLlm` kind, no turn/tool/user/timer/verify executor, `InstantiateSubmachine` without a spawner) logged and dropped it, and a non-tool batch the permission gate refused went to the audit trail but never back to the machine. Both now answer with `sven_kernel::failure_event`: `LlmFailed` for `CallLlm`, `ToolFailed` for `CallTool`, and the new `Event::EffectFailed { kind, error }` for anything else a machine may wait on. Every machine leaves a waiting state on `EffectFailed` as it does on `LlmFailed`; the verified-task machine ends ungraded when its verifier cannot run. `InstantiateSubmachine` now passes the permission gate with the rest of its dispatch instead of being spawned before validation. `formal/tla/EffectDelivery.tla`'s `NoSilentStall` holds for the shipped configuration; `EffectDeliveryUnanswered.cfg` is the rejected alternative. **API note**: `Event` and `EventKind` gain `EffectFailed`; a downstream exhaustive `match` needs an arm.
- **`sven-hsm`**: `drill_into_composites` had no bound. It re-dispatches `Init` to whatever state it just entered and follows the answer, and nothing in `Machine`'s signature constrains an `Init` target to a descendant - so a machine whose initial transitions name each other spun in that loop forever, inside the runtime's single consumer task, and the agent stopped answering with no error, no log line and no way back. The drill now stops at a state it would enter twice in one drill (and `debug_assert!`s, because a cyclic `Init` is a contract violation): a well-formed machine descends strictly and never revisits, so no legal behaviour changes. Found by `formal/tla/Hsm.tla`, which checks `DispatchTerminates`; `HsmUnguardedDrill.cfg` is the loop as it was.
- **`sven-hsm`**: a snapshot could be resumed into a *composite* state. `Machine::all_states()` enumerates composites because coverage tooling needs them, and `restore`/`restore_in_place` accepted anything it enumerated - so a session could resume into `Session` rather than into the `Idle` or `Generating` beneath it. A running machine never rests there (every dispatch drills past a composite into a substate), so the substate's entry action had not run and every event its substates handle was ignored: an agent sitting in a superstate answering nothing, with a healthy looking state label. Both entry points now refuse with the new `RestoreError::CompositeState`, which names the substates that made it composite, and `ErasedMachine::all_state_labels()` reports only the labels a snapshot can actually name - matching what its doc always claimed. Whether a state is composite is read off the hierarchy the machine already declares, so no machine had to change. **API note**: `RestoreError` gains a variant; a downstream exhaustive `match` on it needs an arm.
- **`sven-hsm`**: `Submachine::instantiate_child` did not notice a child that its own initial transition had already finished. The host looked for completion in exactly one place - after routing an event - which is every way a child can become terminal except the first, so a child built for work that turned out to be done was installed as if it were live, the parent was never told, and the next event (if one ever came) was dispatched into a machine that had already ended. `instantiate_child` now announces it at install time and never installs it. Found by `formal/tla/Submachine.tla`.

### Plan corrections
- **`sven-commands`**: new crate (refactor plan Phase 5.21) carrying the `SlashCommand` trait, `CommandRegistry`/`CommandContext`/`CommandResult`/`ImmediateAction`, the fuzzy-completion engine, the `/command` and `/agent-name` dynamic-command factories (from skill/subagent discovery), MCP-prompt slash commands, and the builtin `/...` commands (`abort`, `clear`, `model`, `mode`, `new`, `provider`, `quit`, `refresh`, `approve`/`reject`/`agents`/`tasks`/`architect`, `skills`/`subagents`/`peers`/`context`/`tools`/`mcp`, `think-limit`) - pulled out of `sven-frontend::commands` (2,838 LOC across 20 files). **Plan correction**: the plan placed `sven-commands` at the `wiring` tier alongside `sven-frontend`; the real dependency floor is `sven-machines` (the `/think-limit` command calls `sven_machines::{ThinkingBudget, thinking_budget_override, set_thinking_budget_override}`), which sits one tier below `wiring`, and the crate needs nothing from `sven-frontend` itself. Assigning `assembly` - the tightest tier that legally holds `sven_config`/`sven_workspace`/`sven_mcp_client`/`sven_model`/`sven_machines` - makes `sven-frontend -> sven-commands` a normal downward edge instead of requiring a same-tier `[[same_layer]]` exception like `sven-tools -> sven-tool-registry`. `sven-frontend` depends on `sven-commands` and re-exports it verbatim at its historical module path (`pub use sven_commands as commands;` in `crates/frontend/src/lib.rs`), so `sven-tui`'s ~10 `sven_frontend::commands::*` call sites and doc-links needed zero changes.
- **`sven` binary (`src/`)**: split `src/main.rs` (2,866 lines) and `src/cli.rs` (1,589 lines) into a maintainable module tree, refactor plan Phase 5.22 - pure mechanical move, **zero behaviour change** (verified below). `src/cli.rs` becomes `src/cli/mod.rs` (the top-level `Cli` struct, `Commands` dispatch enum, `OutputFormatArg`, `print_completions`) plus one submodule per subcommand group's own nested `*Commands` enum. `src/main.rs` shrinks to just `fn main()`'s argument-parsing/dispatch (`mod cli; mod run;` + ~230 lines) and gains `src/run/`, one module per subcommand-group *handler* mirroring `cli`'s grouping; `run::team` also carries the `--team-name` teammate-polling-loop handler (`run_as_teammate`) since it is reached from `main()`, not from `cli::TeamCommands`, but is otherwise a `sven team` concern. All moved functions/structs are `pub(crate)`; the previously single-file cross-references become ordinary `use crate::run::{tui,chats,logging}::...` imports. No file in the new tree exceeds 293 lines (`run::ci`), all comfortably under the 800-line ratchet - `cargo run -p xtask -- arch --bless` drops the two now-stale `[[allow.large_file]]` entries for `src/main.rs`/`src/cli.rs`. **Verification**: beyond the standard `cargo build --workspace --all-targets` / `xtask arch` / `cargo clippy --bin sven --all-targets -D warnings` / `cargo test --bin sven` gate, a stash-based before/after diff of `sven --help`, `sven team --help`, and `sven completions bash` (the most exhaustive single artifact clap can produce from the grammar) against the pre-split binary came back **byte-for-byte identical** on every one.
- **`sven-tools-web`**: new domain-tier crate (5.5 of the refactor plan) carrying information-gathering tools -- internet fetch/search (`web_fetch`, `web_search`) and read-only codebase diagnostics that shell out to an external binary (`grep`, `search_codebase`, `read_lints`) -- split out of `sven-tools`'s `builtin/web/` + `builtin/search/{grep,search_codebase}.rs` + `builtin/system/read_lints.rs`. Verified before committing to the plan's literal "web+search -> web" directory grouping: none of the five files has a code-level cross-ref to any other `builtin/` subdirectory or to each other beyond the kernel-tier `Tool` vocabulary, so unlike the `context+knowledge` and `system` splits (see `sven-tools-ctx`/`sven-tools-agent`, above), this grouping needed no correction -- it really is the plan's original conceptual pairing, not a forced coupling. `search_knowledge.rs`, which did live in `builtin/search/` alongside `grep.rs`/`search_codebase.rs`, had already decoupled from that directory into `sven-tools-ctx` (real `SharedKnowledge` coupling). `read_lints.rs` joins this crate rather than `sven-tools-agent` on shape, not coupling: a read-only, subprocess-backed diagnostic tool with no state and no self-modification of the agent, same as `grep`/`search_codebase`.
- With `sven-tools-web` landed, `crates/tools/src/builtin/` is now fully empty and deleted -- all ~18k LOC of concrete tool implementations the refactor plan targeted have moved to `sven-tools-{fs,exec,web,ctx,agent,gdb}`. `read_image.rs`, the one file left once the other six were carved out, moved to `sven-tools-fs` (it reads a file and produces tool output about its content, the same shape as `ReadFileTool`, and already depended on `sven-image`, which `read_file.rs`'s inline image detection also uses). `sven-tools` itself is reduced to a genuinely thin Phase 5.1 re-export shim over `sven-tool-api`/`sven-tool-registry` (its `Cargo.toml` dropped every dependency `builtin/` needed, down to just `sven-tool-api`/`sven-tool-registry`/`sven-hsm`). **Plan correction**: the `sven-tools -> sven-tool-registry` same-tier `architecture.toml` exception is *not* deleted by finishing the `builtin/` split, contrary to the plan's stated resolution condition -- `sven-tools` depends on `sven-tool-registry` (services tier) for its `ToolRegistry` re-export regardless of how much code `builtin/` holds, which is exactly the same-tier edge the exception exists for. Deleting it requires deleting `sven-tools` outright and repointing every one of its ~20 remaining consumers directly at `sven-tool-api`/`sven-tool-registry`; that consumer-repointing sweep is out of scope for the `builtin/` split and is the tracked follow-up. The exception's `why` text is updated in place to record this rather than deleted.
- **`sven-tools-agent`**: new domain-tier crate (5.6 of the refactor plan) carrying agent self-management tools -- the compound `system` tool (mode/model switching, MCP server add/remove), `todo` (session task planning), `ask_question` (mid-turn human-in-the-loop questions), and `skill` (load/list the agent's own available skills) -- split out of `sven-tools`'s `builtin/system/{system,todo,ask_question,skill}.rs`. The plan's original terse listing named only `system.rs` for this tier and left `skill.rs`/`memory.rs`/`todo.rs`/`ask_question.rs`/`read_lints.rs` as an open judgment call; resolved per-file: `memory.rs` had a real dependency on the knowledge tools that forced it into `sven-tools-ctx` instead (see that crate's Added entry, above); `read_lints.rs` has no cross-refs to anything and stays behind in `sven-tools` pending the `sven-tools-web` split, where it will bundle with `grep`/`search_codebase`; `todo.rs`/`ask_question.rs` have zero cross-refs and group naturally with `system.rs`'s self-modification; `skill.rs` was the closest call (it loads reference content, which reads like the context/knowledge tools) but what it loads is the agent's own operating instructions, not external project reference material -- kept in the "agent introspects/configures itself" category on that distinction, with no code-level coupling forcing either placement. `Question`/`QuestionRequest` (defined in `ask_question.rs`) are used across ~10 consumer crates (`sven-tui`, `sven-acp`, `sven-bootstrap`, `sven-frontend`) as the tool↔UI question-relay vocabulary; all repointed at the new crate.
- **`sven-tools-ctx`**: new domain-tier crate (5.4 of the refactor plan) carrying the memory-mapped RLM context store (`context_open`/`context_read`/`context_grep`), project knowledge (`list_knowledge`/`search_knowledge`), and the compound `memory` tool, split out of `sven-tools`'s `builtin/context/` + `builtin/knowledge/`. **Plan correction**: the plan's literal "context+knowledge -> ctx" directory grouping needed two real fixes on inspection - `search_knowledge` physically lived in `builtin/search/` (bundled with the unrelated `grep`/`search_codebase` codebase-search tools), but it and `list_knowledge` are the only two consumers of `sven_workspace::SharedKnowledge`, so it moved here instead of following its directory into the future `sven-tools-web`; and `builtin/system/memory.rs` - which the prior agent's notes flagged as a candidate for the "agent" grouping - turned out to directly construct and delegate to both `ListKnowledgeTool` and `SearchKnowledgeTool` (`MemoryTool::new` builds both internally), a real dependency forcing it into this crate too. `builtin/context/` itself has zero code-level cross-refs to the knowledge/memory tools; the two subtrees share a crate on the plan's original conceptual grouping ("reference material loaded into the agent's context"), not a forced coupling. `GrepMatch`, shared with `sven-tools-fs`'s `buffer/store.rs`, moved to `sven-tool-api` (kernel tier) in the prior split specifically so this crate wouldn't need to depend on `sven-tools-fs` for it. Two integration test files (`context_integration.rs`, `context_pipeline_test.rs`) had fixture constants hardcoding the old `crates/tools/src/builtin/context` path to read known-content real source files at test time; repointed at the new location (the directory still holds the same 6 `.rs` files, so no assertion values needed to change).
- **`sven-tools-gdb`**: new domain-tier crate carrying the GDB/MI debugging tools (`gdb_connect`, `gdb_start_server`, `gdb_command`, `gdb_interrupt`, `gdb_stop`, `gdb_status`, `gdb_wait_stopped`, the compound `GdbTool`, and server-binary/ELF discovery) split out of `sven-tools`'s `builtin/gdb/` (5.7 of the refactor plan's god-crate splits - done first, as the plan intended, since it was verified to be the cleanest candidate: zero cross-refs into any other `builtin/` subdirectory). Unix only (GDB signal APIs are unavailable on Windows); depends only on `sven-tool-api` (kernel) plus the foundation crates `sven-config`/`sven-hsm`. `sven-bootstrap` now depends on it directly instead of going through `sven-tools`.
- **`sven-tools-fs`**: new domain-tier crate (5.2 of the refactor plan) carrying direct file I/O (`read_file`/`write_file`/`edit_file`/`delete_file`/`find_file`) and the streaming subprocess-output buffer tools (`buf_read`/`buf_grep`/`buf_status`, `OutputBufferStore`) split out of `sven-tools`'s `builtin/file/` + `builtin/buffer/`. The two subtrees were verified to have zero cross-refs into each other or into any other `builtin/` subdirectory before merging them into one crate; `buffer/mod.rs`'s doc comment claiming buffers are "created by the task and (future) shell tools" turned out to be aspirational, not a real dependency. `GrepMatch` - a plain data struct shared by `buffer/store.rs` and (still-unmigrated) `context/store.rs` - moved to `sven-tool-api` (kernel tier) ahead of this split so both future `fs`/`ctx` domain crates can depend on one shared home instead of either owning the other.
- **`sven-tools-exec`**: new domain-tier crate (5.3 of the refactor plan) carrying the free-form `shell` tool and `run_terminal_command`, split out of `sven-tools`'s `builtin/shell/` + `builtin/terminal/`. Confirmed real coupling (`terminal` imports `shell::head_tail_truncate`), so the two subtrees move together as one crate rather than splitting further, exactly as the plan's grouping predicted.
- **`sven-tui-nvim`**: new foundation-tier crate (refactor plan Phase 5, TUI split) carrying the embedded Neovim client pulled out of `sven-tui`'s `src/nvim/` (`NvimBridge`, the redraw-grid model, the nvim-rpc notification handler, and the grid-to-ratatui-`Line` renderer - 2711 LOC, unchanged from the plan's original audit). **Plan correction**: the plan filed this crate at "surface" tier (grouped with `sven-tui`, its only consumer); the real dependency graph puts it at "foundation" - it has zero `sven-*` dependencies (only `nvim-rs`, `rmpv`, `ratatui`, `tokio`, `anyhow`, `tracing`, `async-trait`), confirmed by `xtask arch --bless` independently recomputing the same tier. `sven-tui` now depends on it like any other foundation crate; the nvim-rs/rmpv dependency closure this extraction was meant to isolate is unchanged in this commit (`sven-tui` still depends on `sven-tui-nvim` unconditionally) - the plan's suggested cargo feature flag is left for a follow-up, since wiring `#[cfg(feature = "nvim")]` through `app/mod.rs`, `term_events.rs`, `dispatch_chat.rs`, and `chat_ops.rs`'s `nvim.bridge` checks is a second, separable change or the crate boundary that makes it possible is now in place.

### Changed
- **`sven-tui`**: split the two oversized files the plan flagged (`app/dispatch.rs` 1787 LOC, `app/mod.rs` 1750 LOC - both grown slightly from the plan's original audit, confirmed by direct measurement) into focused modules under `crates/tui/src/app/`, each handling one concern: `construct.rs` (`App::new` + ATIF-record-to-segment conversion), `render.rs` (the `view()` draw function + chat-list/peers scroll-offset helpers), `run.rs` (the top-level async event loop + MCP event forwarding), `session_lifecycle.rs` (new/switch-session, the active-session snapshot, per-session agent spawn), `test_support.rs` (`#[cfg(test)]`-only `App` constructors used by `submit.rs`'s test suite), `dispatch_input.rs` (raw input-buffer editing keybindings + the character/word-boundary helpers + the edit-buffer redirect they share with `dispatch()`), and `dispatch_chat.rs` (chat-segment operations, scrolling incl. the embedded-Neovim bridge, search, and mouse/selection handling). `dispatch.rs` itself shrinks to the top-level `Action` router plus focus/navigation, the message queue, slash-command completion, submit, the team picker, and the chat-list sidebar; `mod.rs` shrinks to the `App`/`AppOptions` type definitions and module wiring. Net: `dispatch.rs` 1787 → 768 lines, `mod.rs` 1750 → 154 lines, `sven-tui` itself stays one crate (this was an in-crate file split, not a new crate). No behavior change - every `Action` variant's match arm body moved verbatim; `xtask arch --bless` regenerated the file-size ratchet from the new tree.

### Added
- **`sven-model-catalog`**: new kernel-tier crate carrying the static model catalog data pulled out of the `sven-model` god crate (refactor plan Phase 5) - `ModelCatalogEntry`, `static_catalog()`, `lookup()`/`lookup_by_model_name()`, and the on-disk live-cache overlay (`load_disk_cache`/`cache_update`/`is_cache_stale`). Zero heavy dependencies (serde/serde_json/serde_yaml/dirs only - no reqwest, no provider SDKs). `sven-model` re-exports it verbatim at `sven_model::catalog` (`pub use sven_model_catalog as catalog;`) so the ~20 existing `sven_model::catalog::*`/`sven_model::InputModality`/`sven_model::ModelCatalogEntry` call sites across the workspace needed no changes. `sven-tools` (whose only use of the old `sven-model` was a single `static_catalog()` call in its own tests) now depends on `sven-model-catalog` directly instead, making the `sven-tools -> sven-model` edge disappear entirely rather than just getting lighter.
- **`sven-model-mock`**: new services-tier crate carrying the `--model mock` test/dev `ModelProvider` implementations pulled out of `sven-model` - `MockProvider` (fixed echo) and `YamlMockProvider` (YAML-scripted responses, used by bats/e2e tests). `sven-model-drivers`'s `from_config()` factory depends on it as a normal (non-dev) dependency for the unconditional `provider: "mock"` match arm; every other consumer (16+ crates across executors/bootstrap/frontend) only needs it as a `[dev-dependencies]` entry, since every existing use site was inside `#[cfg(test)]` or an integration-test binary. The natural seam for Phase 6's "stop shipping mock in release builds" feature flag is exactly that one match arm in `sven-model-drivers::build_inner` plus this dependency edge.
- **`sven-model-drivers`**: new services-tier crate carrying the 34 provider driver implementations (`anthropic.rs`, `aws.rs`, `cohere.rs`, `google.rs`, `openai.rs`, `openai_compat/`) and the `from_config`/`from_config_probed`/`build_inner` factory pulled out of `sven-model` - this is where `reqwest`, SigV4 signing (`sha2`/`hex`/`chrono`), and every provider's own dependency closure now live, so `sven-model` itself no longer pays for any of it. Depends on `sven-model` (kernel) and `sven-model-mock` (services, same-tier exception - see `architecture.toml`). All ~13 call sites of `sven_model::from_config`/`from_config_probed` across the workspace (`sven-bootstrap`, `sven-frontend`, `sven-ci`, `src/main.rs`) now call `sven_model_drivers::from_config`/`from_config_probed` instead.

### Changed
- **BREAKING (`sven-model`)**: shrunk to the kernel-tier vocabulary the plan intended - the `ModelProvider` trait, request/response types (`CompletionRequest`, `ResponseEvent`, `Message`, ...), the pure prompt-size budget gate (`budget`), image-support sanitisation (`sanitize`), the static driver-metadata registry (`registry`), and the `ModelResolver`/`resolve_model_cfg`/`resolve_model_from_config` config-resolution logic - down from ~10,090 LOC (`lib.rs` alone was 1,721 lines) to 713 lines total, with zero heavy dependencies (no `reqwest`, `tokio`, `tracing`, `serde_yaml`, `regex`, `sha2`, `hex`, `chrono`, or `dirs` - down to `sven-config`, `sven-model-catalog`, `anyhow`, `serde`, `serde_json`, `async-trait`, `futures`). The concrete provider drivers moved to `sven-model-drivers`, the catalog data to `sven-model-catalog`, and the `--model mock` providers to `sven-model-mock` (see Added, above). **Plan correction**: the plan's one-line description had `ModelResolver` moving to `sven-model-drivers` alongside the concrete providers ("new: 34 providers, `openai_compat`, `ModelResolver`"); on inspection `ModelResolver`/`resolve_model_cfg`/`resolve_model_from_config` never construct a driver - they only produce a `sven_config::ModelConfig` (via `registry::get_driver` and `catalog::lookup`, both of which also stayed in the kernel crate) - so they have no `reqwest` dependency and correctly belong in `sven-model` with the rest of the pure vocabulary, not in the drivers crate. Every crate that only calls `resolve_model_from_config`/`resolve_model_cfg`/`ModelResolver` (`sven-tui`, `sven-control`, parts of `sven-ci`/`sven-bootstrap`/`sven-frontend`) needed no dependency or call-site changes at all as a result.

### Added
- **`trace`**: new crate (package name `trace`, deliberately without the `sven-` prefix) implementing the [ATIF v1.7](https://github.com/harbor-framework/harbor/blob/main/rfcs/0001-trajectory-format.md) agent-trajectory format end to end - full schema (multimodal content, subagent trajectory embedding/refs, context-management convention, RL-oriented token/logprob fields), spec validation, atomic whole-document JSON persistence with concurrent-modification detection, header-only fast reads for listing, and NDJSON step streaming.
- **sven-input**: `trace_session` module - ATIF-backed session storage (save/load/list) and bidirectional turn assembly between `sven_model::Message` streams and ATIF `TraceStep`s, replacing the previous YAML `ChatDocument`/JSONL `ConversationRecord` formats as the canonical persistence layer for headless runs, the TUI, and the GUI.

### Changed
- **BREAKING (sven-ci, CLI)**: `--jsonl`/`--load-jsonl`/`--output-jsonl` and `--chat`/`--load-chat`/`--output-chat` are replaced by a single `--trace`/`--load-trace`/`--output-trace` flag family backed by ATIF. `--output-format json` now emits the full ATIF trajectory document instead of the old bespoke JSON summary; `--output-format jsonl` streams ATIF `TraceStep` objects (one per line) instead of the old `ConversationRecord` shape. The auto-log path is now `.sven/logs/<timestamp>.atif.json` (a single JSON document) instead of `.sven/logs/<timestamp>.jsonl` (an append-only line stream).
- **BREAKING (sven-tui, sven-gui)**: interactive session storage moved from `~/.local/share/sven/chats/*.yaml` to ATIF trajectory documents under `~/.local/share/sven/sessions/*.json`. Pre-existing `.yaml` sessions are still discoverable and openable (read-only import); once reopened, subsequent saves write the new ATIF format.
- All crate directories dropped the `sven-` prefix (`crates/sven-hsm` → `crates/hsm`, etc.); Cargo package names are unchanged (`sven-hsm` still depends on `sven-hsm = { path = "../hsm" }`), so this does not affect downstream consumers of the published crates.

### Removed
- **sven-ci**: deleted the dead, never-wired `jsonl_export`/`write_jsonl_trace` fine-tuning-export module (zero callers outside its own tests).
- **Audit (sven-hsm/sven-executors)**: the kernel runtime now flushes the hash-chained audit log (`.sven/audit.jsonl`) after **every dispatch**, including the terminal one - machines no longer need to emit `PersistAudit` for records to reach disk.
- **Audit (sven-hsm)**: `ToolAuditRecord` now carries tenant/actor attribution (stamped via the new `Context::push_tool_audit`); `AuditTrailHandle` gained cursor-based `records_from`/`tool_records_from` accessors.

### Changed
- **BREAKING (sven-mcp 2.0.0, sven-acp 2.0.0)**: version bumps corrected from minor to major to reflect the behavior breaks already shipped in this cycle - `call_tool` deny-by-default for `Ask`-policy tools without a wired `PermissionRequester`, and TLS verification on by default in `serve_stdio_node_proxy`. Existing 1.x integrations that relied on unattended shell/write tools or self-signed nodes must opt in explicitly (`with_permission_requester`, `ConnectOptions::insecure_dev`/`extra_ca_pem`).
- **Audit (sven-executors)**: `AuditExecutor` now serializes concurrent writers through an advisory `<log>.lock` file and re-reads the chain tip on every flush, so concurrent sessions on one workspace can no longer fork/corrupt the chain; partial writes are truncated and retried (at-least-once) instead of permanently breaking verification; legacy pre-chain log files are rotated to `<log>.legacy-<timestamp>` so new records remain verifiable; entry hashing uses an explicitly key-sorted canonical JSON form independent of serde_json build features.

### Fixed
- **Audit docs (sven-executors)**: module documentation no longer overclaims tamper-evidence - the hash chain detects accidental corruption and non-adaptive tampering only; an actor with write access can recompute the whole chain (no HMAC/anchoring is implemented).

### Added
- **Workspace**: `xtask` architecture-ratchet checker (`cargo run -p xtask -- arch`, wired into `make check`) plus `architecture.toml`, enforcing crate-tier dependency legality, dead/unused internal dependency detection, and a file-size ratchet across all workspace crates. Method documented at `.claude/skills/programming/rust/architecture.md`.

### Changed
- **Workspace**: all crate `version` fields now inherit `version.workspace = true` instead of drifting independently (was `sven-hsm` 0.5.0 next to `sven-acp` 2.0.0 next to the workspace's own 1.10.2 - nothing is published separately, so per-crate versions carried no information).
- **sven-tools**: `SystemTool::new` takes an extra `Vec<ModelCatalogEntry>` parameter (the `switch_model` fuzzy-search catalog). `sven-tools` no longer depends on `sven-model` in production - that was its only call site (`static_catalog()`, used to fuzzy-match a `/model` query against provider/id/name). `sven-bootstrap` (which already depends on both) builds the catalog and passes it in; `sven-model` moves to `sven-tools`'s `[dev-dependencies]` for the tests that exercise real match scoring.

### Removed
- **Workspace**: removed 11 internal dependencies the architecture checker found with zero real use sites - 1 from a manual audit (`sven-frontend`→`sven-executors`) plus 10 more the checker itself surfaced on its first run: `sven`→`sven-core`; `sven-acp`→`sven-model`; `sven-channels`/`sven-integrations`/`sven-memory`/`sven-scheduler`→`sven-config`; `sven-llm`→`sven-hsm`; `sven-memory`→`sven-model`; `sven-ci`→`sven-frontend`.
- **BREAKING (CLI, sven-gui)**: deleted `crates/gui` (the Slint desktop GUI), the `sven --gui`/`-g` CLI flag, the `sven.desktop` application-menu launcher, and the `.agents/skills/slint-gui` skill. The TUI (`sven` with no flags, in a terminal) is the only interactive local surface; headless (`--headless`/`-H`) is unaffected. `libfontconfig-dev` is no longer required to cross-compile for aarch64 (`Cross.toml`).
- **sven-graph, sven-core**: deleted the graph-machine DSL (`crates/graph` + `core/src/machines/graph/`, 3116 LOC) that `AGENTS.md` had instructed contributors to prefer for new agent behavior. It was never adopted (`GraphMachine::` was constructed only in its own tests, no `.graph` assets ever existed, `ModeRegistry` never registered one) and had active correctness bugs (its template renderer corrupted non-ASCII text; its "final" event pattern matched any completion including timeouts; its timer cancellation cancelled the wrong timer). See `docs/adr/0001-delete-graph-dsl.md`. `core/src/machines/loop_core.rs` (already shared by `ReactiveAgentMachine` and `SdlcMachine`) remains the way to add a new machine.
- **sven-core**: deleted `AgentEventVisitor` (24 methods, `core/src/events.rs`) - a visitor trait written to solve the same "adding an event variant silently drops it in some consumer" problem the parallel `UiEvent`/`AgentEvent` enums have, with zero implementors anywhere in the workspace. Its all-default-no-op-methods shape reproduces the exact silent-drop failure mode it was meant to prevent, just less visibly than a wildcard match arm. `AgentEvent` and its consumers are unaffected; a real fix for the underlying problem is tracked for the event-model-unification phase of the current refactor.
- **sven-frontend**: deleted `frontend/src/control.rs`, a hand-maintained, stringly-typed mirror of the operator control protocol, kept only because (per its own doc comment) `sven-frontend` "cannot import the canonical types" - stale: `sven-control` was extracted as a standalone crate specifically so `sven-frontend` could depend on it directly. The mirror's `SessionInfo.state: String` had forced a third parallel enum (`SessionPhase`, now deleted) to re-parse the wire string that `sven_control::SessionState` already models directly. `sven_control::ControlEvent` gains a `#[serde(other)] Unknown` catch-all (the mirror's resilience property for a real network boundary, now available to every consumer, not just the frontend) so this loses no behavior.
- **Workspace**: merged 10 copies of the same auto-approve `tokio::select!` loop (CI's two headless runners had byte-identical same-named `auto_approve` functions; 8 further test/demo call sites each hand-rolled the same 15-line block inline) into `sven_bootstrap::KernelChannels::auto_approve()`. Every unattended-session call site now reads `tokio::spawn(bundle.channels.auto_approve())`.
- **sven-bootstrap, sven-ci**: fixed two `RuntimeContext` duplication bugs. `RuntimeContext::auto_detect()`'s skill/agent/knowledge/git/CI detection is now reachable at an already-resolved project root via the new `auto_detect_at`/`auto_detect_with`, replacing two hand-written `RuntimeContext { .. }` literals in `sven-ci` that had drifted from the real detection logic: `RuntimeRunner`'s copy hardcoded `knowledge_drift_note: None`, so `--output-trace`/one-shot runs never warned about stale knowledge docs while `CiRunner` runs did (both now share one code path and both warn). Separately, the TUI's `kernel_session_task` accepted `shared_skills`/`shared_agents` parameters and silently discarded them (`_`-prefixed) in favor of calling `RuntimeContext::auto_detect()` fresh - a second full skill/agent discovery pass on every TUI startup. It now reuses what the TUI already discovered via `RuntimeContext::auto_detect_with`. Regression tests added in `bootstrap::context::tests` for both.

### Added
- **sven-bootstrap**: `KernelChannels::auto_approve()` - the canonical unattended-session gate consumer (see above).

### Added
- **sven-chain**: new crate - the sha256 hash-chain primitives (`append_chain`/`read_chain`/`verify_chain`, `ChainedLine`, `ChainError`, `GENESIS_HASH`) extracted verbatim out of `sven-executors`' `audit.rs`, with zero dependencies on other sven crates.

### Changed
- **sven-executors**: `AuditExecutor` now builds on `sven_chain` instead of defining the chain format itself. `sven-executors` drops its now-unused `sha2`/`serde`/`thiserror` dependencies (they backed only the code that moved).
- **sven-vocab**: new crate - `ToolCall`, `ToolOutput`/`ToolOutputPart`, `ToolSchema`, and `OutputCategory` moved out of `sven-tools` into a new zero-dependency crate below it. `sven-tools` re-exports all four at its crate root unchanged, so every existing `sven_tools::ToolCall` (etc.) call site across the workspace needed no changes. `sven-control` - which needed only these pure data types, not the tool-execution/registry machinery - now depends on `sven-vocab` instead of `sven-tools`, deleting the `control → tools` upward-tier edge (the last `[[allow.upward]]` exception in `architecture.toml`; none remain).
- **sven-llm**: `ConversationStore` renamed to `ThreadStore` (`crates/llm/src/conversation.rs` and all 11 call sites) - a "one name, one concept" violation caught during the original audit, where a second, unrelated `ConversationStore` shared the name but not the concept.

### Changed
- **sven-vocab**: `AgentMode` (from `sven-config`), `CompactionStrategyUsed`/`PeerInfo` (from `sven-core`), `TodoItem`/`TodoStatus`/`SubagentUpdate` (from `sven-tools`), and `CollabEvent` (from `sven-core`) moved down into `sven-vocab`, alongside `ToolCall`/`ToolOutput`/`ToolSchema`. Every old location re-exports its type unchanged, so no downstream call sites needed to change. This is the prerequisite for Phase 3 of the refactor plan (unifying `AgentEvent`/`UiEvent` into one `SessionEvent`): that enum has to live in a foundation-tier crate below both `sven-core` and `sven-hsm`, so its payload types have to live there first. `sven-config` gains a `sven-vocab` dependency (a new same-tier `[[same_layer]]` exception in `architecture.toml`: both are leaf "foundation" crates with no dependents at that tier, so it can never become a cycle).
- **BREAKING (sven-core, sven-hsm)**: `sven_core::AgentEvent` and `sven_hsm::UiEvent` are now both re-exports of one type, `sven_vocab::SessionEvent`. These had been two independently hand-maintained enums bridged by a translator pair (`agent_event_to_ui` / `ui_event_to_agent_event`) that had already drifted - `ui_event_to_agent_event`'s catch-all silently dropped any event neither side had gotten around to mapping. `SessionEvent` keeps `AgentEvent`'s typed payloads (so consumers pattern-match on real types, e.g. `ToolCall`, `Vec<TodoItem>`, `AgentMode`, `SubagentUpdate`, instead of opaque `serde_json::Value`/`String`) plus `Transition`, the kernel's per-dispatch trace event that had no `AgentEvent` equivalent. Both translators are now the identity function `Some(ev)` - kept in place rather than deleted outright, per the migration plan's identity-transform pattern for a risky enum merge: land the type unification first with everything still compiling, verify green, delete the now-pointless indirection in a follow-up commit. Every direct consumer of the old shapes was migrated in this same commit: `sven-control`'s `ui_event_to_control`, `sven-executors`' turn/tool/remote-tool emitters, `sven-bootstrap`'s tool-event forwarder, `sven-ci`'s headless runners, and both ACP bridge functions.
- **sven-acp**: `ui_event_to_session_update` now delegates to `agent_event_to_session_update` instead of duplicating it against a separate, already-diverged `UiEvent` shape. The duplicate had a `ModeChanged` handler that pattern-matched on a lowercase-only string (`"research"`, `"plan"`, else `Agent`) - since `ModeChanged` now carries a typed `AgentMode` with no string round-trip at all, this also fixes the live bug where a kernel-driven Research or Plan session reported itself to the IDE as Agent mode.

### Removed
- **sven-executors, sven-bootstrap**: deleted `agent_event_to_ui`/`ui_event_to_agent_event`, the two `AgentEvent`↔`UiEvent` translators, now that both names are re-exports of the same `sven_vocab::SessionEvent` and the previous commit had already degenerated both to `Some(ev)`. Their three call sites (`sven-executors`' turn-stream forwarder, `sven-bootstrap`'s observation bridge, `sven-ci`'s `KernelAgent`) now forward the event directly. Deleted the three `kernel_bridge` tests that only exercised the translator round-trip (`maps_full_turn_ui_event_sequence`, `subagent_started_survives_kernel_round_trip`, `collab_event_survives_kernel_round_trip`) - with no translation happening, they had degenerated into asserting a value equals itself.

### Changed
- **sven-ci**: extracted `tool_output_snippet` (the verbose-only, length-capped ` output=...` snippet on `[sven:tool:result]` lines) into `crate::output` as the one shared implementation. `RuntimeRunner` (`runner/runtime_runner.rs`) had it as a named function; `CiRunner` (`runner/event.rs`) carried a byte-identical copy inlined into its `ToolCallFinished` arm. Both now call the shared version.
- **sven-ci**: `kernel_agent.rs`'s `reduce_history` - which decides which `AgentEvent`s get replayed into a rebuilt session's seed history - named every `SessionEvent` variant explicitly instead of a trailing `_ => {}`, so a future variant that plausibly belongs in history forces a decision here instead of silently landing in the catch-all. Same fix for `kernel_mode`/`mode_to_kernel_mode` (`sven-ci`, `sven-frontend`): the three coding-family `AgentMode` variants that fall back to the `"agent"` kernel machine are now named rather than `_ => "agent"`, so a new mode forces the same explicit "which machine does this run on" decision. (Explored applying `#[deny(clippy::wildcard_enum_match_arm)]` crate-wide per the refactor plan's Phase 3.6, but it fires on every enum in these crates, not just the session-event ones - `ChatSegment`, `MessageContent`, `ControlCommand`, third-party protocol enums, etc. - a ~30-site audit disproportionate to the actual risk; deferred.)
- **BREAKING (sven-control)**: `ControlEvent::OutputDelta`/`OutputComplete`/`ToolCall`/`ToolResult`/`AgentError` are replaced by one variant, `ControlEvent::Session { session_id, event: SessionEvent }`, forwarding the kernel's real event verbatim instead of re-encoding it into a bespoke, lossy shape. This was the last of the `AgentEvent`/`UiEvent` unification's "6 adapters → 1" promise (see the `ui_event_to_control` doc comment) and fixes two live bugs: tool results rendered with a fabricated empty tool name (`ToolResult` never carried one; every consumer did `tool_name: String::new()`), and operators never saw the dozen-plus variants (todo updates, mode/model changes, context compaction, the transition trace, ...) `ui_event_to_control`'s old `_ => None` silently dropped. `ui_event_to_control` is now total (`ControlEvent`, not `Option<ControlEvent>`) - it no longer interprets `TurnComplete`/`Aborted` into `SessionState::Completed`/`Cancelled` itself, so every session-owning drain loop now decides and broadcasts that transition explicitly and unconditionally for both outcomes, rather than relying on the wrapper's old implicit, `Aborted`-asymmetric behavior. `AgentError`'s `session_id: Option<Uuid>` is gone - no production call site ever constructed it with `None`, so session-scoped errors are just `Session { event: SessionEvent::Error(message), .. }` now.

### Added
- **sven-session-model**: new crate - `ChatSegment` (the chat-display entry type) and its segment-slice helpers (`segment_at_line`, `segment_editable_text`, `segment_is_removable`, `segment_is_rerunnable`, `segment_tool_call_id`, `segment_short_preview`, `messages_for_resubmit`), moved out of `sven-frontend` verbatim. Pure, no tokio, no I/O - every frontend (TUI, CI, a future GUI) needs some version of "fold a `SessionEvent` stream into a displayable conversation," and this is the one place it lives. `sven-frontend::segment` re-exports it unchanged, so no downstream call site needed to change. First step of Phase 3.7. `sven-core::prompts::format_collab_event` also moved here (`sven-core` re-exports it unchanged, text preserved verbatim) since it exists purely to format `ChatSegment::CollabEvent` entries. The rest of Phase 3.7 (`SessionFold`, consolidating the three `## User`/`## Sven` codecs, porting TUI/CI to it, extracting `sven-markdown`) is not done in this commit.
- **sven-session-model**: `MachineProjection`/`projection_to_session_state` also moved here from `sven-frontend`, split from the tokio broadcast plumbing (`ProjectionTx`/`ProjectionRx`/`projection_channel`) that carries it, which stays in `sven-frontend` since it genuinely needs a runtime. `sven-frontend::projection` re-exports the pure parts unchanged.
- **sven-session-model**: the `## User`/`## Sven`/`## Tool`/`## Tool Result` markdown conversation codec (`parse_conversation`, `serialize_conversation`/`serialize_conversation_turn[_with_metadata]`, `TurnMetadata`, `ParseError`) moves here from `sven-input`. **Correction to the refactor plan's premise**: the plan's cluster J2 described this as "3 copies of the same codec" (`input/conversation.rs`, `tui/chat/markdown.rs`, `ci/runtime_runner.rs`). Closer reading shows that's wrong for two of the three - `sven-tui`'s `chat/markdown.rs` parses a *different* format entirely (`**You:**`/`**Agent:**` bold-prefix, for round-tripping the live Neovim edit buffer, not a persisted file), and `sven-ci`'s `runtime_runner.rs` only ever *writes* the H2 format by streaming deltas directly to stdout - it never parses its own output back, so there's no parser duplication with `sven-input`'s copy, only a few lines of inline tool-envelope-JSON construction that duplicate what the serializer already does (left as-is; not worth extracting on its own). `sven-input`'s copy was the one real, actively-used implementation (`sven-ci`'s `runner/helpers.rs`/`runner/mod.rs`, `sven-input`'s own `history.rs` legacy chat log, and `src/main.rs`'s piped-stdin parsing), just misplaced in a crate with file-I/O concerns rather than a pure one. `sven-input::conversation` re-exports it unchanged (and keeps the unrelated full-fidelity JSONL format, `ConversationRecord`/`parse_jsonl_full`/`serialize_jsonl_records`, which has no markdown equivalent and stays where it was). `sven-session-model` moves from "domain" to "kernel" tier (a new `[[same_layer]]` exception for `sven-session-model → sven-model`) so `sven-input` (services) can depend on it downward. `tui/chat/markdown.rs` is untouched - porting it to share more with the H2 codec would mean merging two genuinely different formats, not deduplicating one.
- **sven-session-model**: `tool_result_insert_position` - a pure helper that finds where a `ToolCallFinished` result should land in a `ChatSegment` slice (immediately after its matching `ToolCall`, correlated by `call_id`, so streamed text or other segments arriving in between don't separate a call from its result). Extracted after auditing the plan's `SessionFold` idea against the actual codebase: a full pure fold over `SessionEvent` turned out not to be extractable, since every real handler is inseparable from surface-specific async side effects (`sven-tui`'s does terminal rendering, nvim-buffer sync, and history persistence inline; `sven-ci`'s writes directly to stdout) - there's no `ChatModel::apply` that could live in a tokio-free crate without either dragging that plumbing down into it or stripping it out and breaking the surfaces. What *was* genuinely duplicated, and had diverged, was this one piece of correlation logic: `sven-tui` had it copy-pasted byte-for-byte between the foreground handler (`app/agent_events.rs`) and the background-session handler (`app/session_manager.rs`), and a third copy in the subagent-update handler (`apply_subagent_update`) had silently regressed to an unconditional push with no correlation at all - a subagent's tool result could end up appended after unrelated later content instead of next to its call. All three now call the one shared function; the subagent path gained the `call_id` correlation (and matching `expand_level` index shift) the other two already had, fixing that regression. `sven-frontend::segment`/`sven-tui::chat::segment` re-export it unchanged.

Phase 3.7 closes here. **Another correction to the plan's premise, same pattern as the codec cluster**: it called for extracting a `sven-markdown` crate absorbing `frontend/src/markdown.rs` and `tui/src/markdown.rs`, on the grounds that both the TUI and (the now-deleted) GUI needed the shared block parser. With `crates/gui` gone (Phase 1.2, before this refactor branch started touching events), `sven_frontend::markdown::{parse_markdown_blocks, MarkdownBlock}` has exactly one consumer left in the whole workspace: `sven-tui`'s own `markdown.rs`, which is itself irreducibly `ratatui`-specific (`Style`/`Color`/`Line`/`Span`) and could never move to a foundation-tier crate anyway. There is no cross-surface duplication left to deduplicate, so no `sven-markdown` crate is extracted; `frontend/src/markdown.rs` stays where it is - already a pure, dependency-light module one crate above `sven-tui`, a legal downward edge, not a smell.

### Added
- **sven-turn**: new crate (Phase 4.1) - the impure turn-execution primitives moved verbatim out of `sven-core`: the single-turn LLM streaming call (`stream_turn`, `ModelResolver`, `ThinkingBudget`, `to_model_schemas`, `AbortedError`), context compaction (`compact_session[_with_strategy]`, `emergency_compact`, `prepare_compaction`/`finish_compaction`, `smart_truncate`, `CompactionPlan`), tool-argument JSON repair (`tool_slots::attempt_json_repair`), and system-prompt assembly (`prompts::{system_prompt, PromptContext, CollabEvent, ...}`). None of this is part of the pure `Machine` state-transition layer that gives `sven-core` its "types go down, behaviour stays up" shape - `stream_turn` makes the real async `sven_model::ModelProvider` call and `compact` decides what to summarize, both I/O-adjacent turn primitives, not machine transitions. Placed at "domain" tier, directly below `sven-core`/`sven-executors` (both "machines"), so either can depend on it without depending on each other. `sven-core` re-exports everything unchanged (`sven_core::stream_turn`, `sven_core::prompts::*`, `sven_core::ThinkingBudget`, etc. all still resolve), so no downstream call site needed to change in this commit - Phase 4.2 repoints `sven-executors` (the heaviest consumer) at `sven-turn` directly and deletes the `sven-executors -> sven-core` same-tier exception this move was tracked against. `sven-core`'s own remaining code no longer touches `sven-tools`, `anyhow`, or `futures` at all, so those three (plus `tokio`/`tracing`/`async-trait`/`regex`/`thiserror`/`tokio-stream`, none referenced outside the moved files either) drop out of its `Cargo.toml`.

### Changed
- **sven-executors** (Phase 4.2): repointed at `sven-turn` directly (`stream_turn`, `to_model_schemas`, `AbortedError`, `ModelResolver`, `ThinkingBudget`, `prepare_compaction`/`finish_compaction`/`emergency_compact`, `CompactionPlan`, `smart_truncate`) instead of going through `sven-core`'s re-exports; `sven-core` itself moves to `[dev-dependencies]` (`turn.rs`/`tool.rs`'s integration tests exercise a real `ReactiveAgentMachine` end to end, a legitimate dev-only need). This deletes the `sven-executors -> sven-core` same-tier `architecture.toml` exception outright - `cargo tree -p sven-executors -e normal` no longer contains `sven-core` at all. Also collapsed `turn.rs`'s two names for the same event type: it imported both `sven_core::AgentEvent` and `sven_hsm::UiEvent`, which have been the same `sven_vocab::SessionEvent` since Phase 3 - now uses `UiEvent` uniformly (already imported from `sven-hsm`, which `sven-executors` depends on regardless), so `CompactionStrategyUsed` comes from `sven-hsm` too instead of `sven-core`. AGENTS.md's "all I/O happens in executors" claim is corrected to name `sven-turn` as where the real network call physically lives (reached only through an `EffectExecutor`, never from a transition) rather than implying it's inside `sven-executors`' own module tree, and gains a crate-table row for `sven-turn`.
- **BREAKING**: `trace` (the crate) renamed to `atif` (Phase 4.3). It implements the ATIF trajectory format, but the old name read as the `tracing` crate at every call site (`trace::Trajectory`, `use trace::{...}`) - confusing in a codebase that also uses `tracing` extensively for logging. Directory `crates/trace` → `crates/atif`, package name `trace` → `atif`; every consumer (`sven-input::trace_session`, `sven-ci`'s workflow/replay I/O, `sven-tui`'s session save/load) updated. Pure rename, no behavior change - `architecture.toml`'s tier entry and `AGENTS.md`'s crate-table row move with it, and the row's stale "sole consumer" claim (it names three) is corrected while there.
- **BREAKING**: `sven-runtime` renamed to `sven-workspace` (Phase 4.3). "Runtime" already named five other things in this codebase (`hsm::Runtime<M>`, `hsm::ErasedRuntime`, `bootstrap::RuntimeBuilder`, `core::AgentRuntimeContext`, this crate) and this one is none of those - it's project/workspace discovery: root detection, skill/agent/knowledge scanning, git context, CI-environment detection. Directory `crates/runtime` → `crates/workspace`, package `sven-runtime` → `sven-workspace`; all 20 real consumers (`sven-bootstrap`, `sven-ci`, `sven-turn`, `sven-tools`' knowledge/skill/memory builtins, `sven-tui`, `sven-frontend`) updated. `docs/technical/skill-system.md`/`knowledge-base.md` and `.agents/skills/repo-structure/SKILL.md`, which describe this crate's behavior directly, updated too; the large `docs/technical/crate-architecture.md` rewrite stays deferred to Phase 7.6 as planned, to avoid four rounds of churn across this phase's four renames.
- **BREAKING**: `sven-input` renamed to `sven-session-store` (Phase 4.3, third of the four renames). "Input" never described what this crate does - ATIF trajectory-backed session persistence (`trace_session`), legacy YAML chat import, markdown history - and `.agents/skills/repo-structure/SKILL.md` had drifted into describing it as "stdin/file/pipe input handling" (which is `sven-ci`'s job), a real symptom of the name being actively misleading rather than just imprecise. Directory `crates/input` → `crates/session-store`, package `sven-input` → `sven-session-store`; all consumers updated (`sven-ci`, `sven-frontend`, `sven-tui`, the root `sven` binary's own `src/main.rs` and its top-level `tests/{integration,adversarial}_test.rs`). `docs/technical/pipe-composition.md` and the repo-structure skill doc updated in passing; also caught two `trace::` references there that Phase 4.3's `trace`→`atif` rename missed because it only swept `.rs` files, not docs.
- **BREAKING**: `sven-core` renamed to `sven-machines` (Phase 4.3, fourth and last of the four renames, closing Phase 4.3). "Core" undersold what changed about this crate across Phases 4.1-4.2: it used to be a grab-bag of the pure `Machine` impls *and* the impure turn-execution primitives (`stream_turn`, `compact`, prompts), with a name that gave no signal either way; now that the impure half lives in `sven-turn`, what's left really is just the `Machine` impls the "machines" tier is named for - `sven-machines` says that directly. Directory `crates/core` → `crates/machines`, package `sven-core` → `sven-machines`; all 36 real consumers updated (`sven-acp`, `sven-bootstrap`, `sven-ci`, `sven-config`, `sven-executors`' tests, `sven-frontend`, `sven-hsm`, `sven-model`, `sven-tui`, the root binary). `AGENTS.md` updated throughout, including its `core/src/machines/...`-style path references (now `machines/src/machines/...`) - the one doc explicitly kept in sync at every step of Phase 4.3 rather than deferred, since it's the routing guide every agent reads first. Verified with a full `make tests/e2e/basic` run (353 assertions, all green) given this is the widest-reaching of the four renames.

### Added
- **sven-kernel**: new crate (Phase 4.4) - the tokio Active Object runtime extracted out of `sven-hsm`'s `runtime.rs` (1219 lines): `Runtime<M>`/`ErasedRuntime` (the two consumer-loop implementations), `EffectExecutor`/`ChildSpawner` (async traits), `EventSink`, `Clock`/`SystemClock`/`VirtualClock`, `TimerService`. Placed at "services" tier, one above `sven-hsm` (foundation), so `sven-hsm`'s pure vocabulary (`Machine`, `Effect`, `Event`, `Context`, `PermissionPolicy`, `AuditRecord`) has no tokio dependency of its own - only the execution engine that drives it does. `sven-hsm` keeps `tokio` for one thing only: `observation::ObservationSink`'s broadcast channel, the outward event-vocabulary plane, not the active-object engine - moving that too would force a `sven-kernel` dependency onto every one of `UiEvent`'s many consumers for no benefit, so the plan's "sven-hsm becomes tokio-free" is honored in spirit (the execution engine is fully out) rather than literally (one broadcast channel stays, because it's vocabulary, not execution).
- **sven-hsm**: new `report` module - `RuntimeStatus`, `RuntimeReport<M>`, `ErasedReport`, `StateLabel`, `AuditTrailHandle` moved here rather than to `sven-kernel` with the rest of `runtime.rs`, even though the kernel is what publishes them. These are pure data snapshots with no tokio dependency of their own ("types go down, behaviour stays up"), and keeping them at `sven-hsm`'s foundation tier is what lets lower-tier crates that only need to *read* a runtime snapshot - `sven-session-model`'s `MachineProjection::from_status` chief among them - do so without pulling in the whole tokio execution engine, which would have been an illegal upward tier edge (`sven-session-model` sits at "kernel" tier, below "services" where `sven-kernel` lives).

### Changed
- **19 crates** repointed at `sven-kernel` for the moved types (`sven-bootstrap`, `sven-ci`, `sven-executors`, plus their test suites) - each `use sven_hsm::{...}` import split into the parts that stayed (`Context`, `Effect`, `Event`, `Hsm`, `PermissionPolicy`, `ObservationSink`, `UiEvent`, ...) and the parts that moved (`Runtime`, `ErasedRuntime`, `EffectExecutor`, `EventSink`, `ChildSpawner`, `Clock`, `SystemClock`, `VirtualClock`, `TimerService`). `sven-hsm`'s `tests/runtime.rs` and `tests/child_spawner.rs` (454 lines, exercising exactly the machinery that moved) relocated to `sven-kernel/tests/`, along with a copy of the shared `common/mod.rs` Machine-fixture module (Rust integration tests can't share modules across crate boundaries; the fixtures themselves have zero tokio dependency, so duplicating this dev-only file is the pragmatic call over a bigger restructure). `sven-hsm`'s remaining `tests/{engine,permissions,submachine}.rs` - the pure-dispatch tests - keep their own copy of `common/mod.rs` unchanged.
- **sven-bootstrap** (Phase 4.7): `child_spawner.rs::SdlcChildSpawner` - one of the plan's "hand-rolled kernel assemblies" that bypass `RuntimeBuilder` - now builds its machine as a type-erased `Box<dyn ErasedMachine>` and spawns it with `ErasedRuntime::spawn` instead of the generic `Runtime::spawn`. `Runtime<M>`'s consumer loop never emits `Effect::PersistAudit`; `ErasedRuntime`'s does, after every dispatch. The call site does not configure a durable audit sink today (no `.with_audit()`/`.with_audit_trail()`), so this changes no currently-observable behavior - what it fixes is the latent structural gap where this path *could never* get audit persistence even if one were wired up later, unlike every other kernel session in the codebase. Drop-in swap: the call site already only reads `report.ctx` from the join result, which `ErasedReport` provides identically to `RuntimeReport<M>`.

### Fixed
- **Refactor-plan correction (Phase 4.5)**: the plan called for deleting `Runtime<M>` ("production uses only `ErasedRuntime`"), converting `EventSink` to a trait, and making `SessionBundle::runtime` private. None hold up against actual usage, found while working Phase 4.4: `Runtime<M>` is used in production by the same two hand-rolled assemblies Phase 4.7 targets, *and* as the ergonomic statically-typed test harness in ~30 call sites across nearly every executor's own unit tests plus `sven-kernel`'s integration suites - deleting it would force type-erasure boilerplate into simple unit tests for no benefit. `Runtime<M>` vs `ErasedRuntime` isn't a duplicate-implementation smell; it's a legitimate static-type-known vs. runtime-type-chosen pair. No call site or test evidences a need for more than one `EventSink` implementation. `SessionBundle::runtime`'s ~9 call sites are all `drop(bundle.runtime)` (shut down now) or `let _runtime = bundle.runtime` (keep alive) as a partial move *after* the bundle's other fields have already been moved out elsewhere in the same function - the standard `Drop`-based owned-resource-handle pattern (same shape as `std::thread::JoinHandle`), not a leaked implementation detail. None of Phase 4.5 is implemented as a result; Phase 4.6 (`permission_policy()` onto the `Machine` trait) is deferred for a related reason - the policy `runtime_builder.rs` selects depends on `AgentMode` (Plan/Research get a write-restricted policy) as well as machine type, so a plain `Machine::permission_policy(&self)` trait method doesn't cleanly capture the existing behavior without either threading extra context through the trait or making machines mode-aware at construction; revisit alongside a real design for that, not as a mechanical move.

### Added
- **sven-tool-api**: new crate (Phase 5.1, kernel tier) - the `Tool` trait and its full interface split out of the `sven-tools` god-crate (previously ~17,900 LOC, fan-in 21, the highest in the workspace): `Tool`, `ToolDisplay`, `ToolDisplayRegistry`, `ApprovalPolicy`, `PermissionRequester`, the `ToolEvent`/`TodoItem`/`TodoStatus`/`SubagentUpdate` tool→agent-loop event vocabulary, the pure display/summary helpers (`format_tools_list`, `tool_smart_summary`, `shorten_path`, `tool_category`, `tool_icon`), and the typed-parameter extraction helpers every tool implementation uses (`require_str`/`opt_str`/`opt_u64`/`opt_bool`, now `pub` instead of `pub(crate)` since domain-tool crates outside `sven-tools` itself will need them). Depends only on `sven-config`/`sven-hsm`/`sven-vocab` (all foundation tier).
- **sven-tool-registry**: new crate (Phase 5.1, services tier) - the concrete `ToolRegistry` (lookup/execute/schema listing, MCP hot-swap, approval-gated `execute_with_requester`/`execute_unattended`) plus the config-driven policy engines that decide an `ApprovalPolicy` for a command: `ToolPolicy` (glob-pattern auto-approve/deny) and `RolePolicy` (per-role tool denial + the `fs_root` path jail). Builds on `sven-tool-api`'s trait/type vocabulary.

### Fixed
- **Refactor-plan correction (Phase 5.1)**: the plan's one-line split ("sven-tool-registry: `ToolRegistry`, `ApprovalPolicy`, `ToolPolicy`/`RolePolicy`") puts `ApprovalPolicy` at the wrong tier. `Tool::default_policy(&self) -> ApprovalPolicy` is part of the `Tool` trait's own signature, so `ApprovalPolicy` cannot live at a higher tier than the trait without every crate implementing `Tool` needing an illegal upward edge to `sven-tool-registry` (services) from wherever it sits (domain, for the eventual `sven-tools-*` split). `ApprovalPolicy` and `PermissionRequester` (whose `request_permission` signature also names `ToolCall`, already kernel-tier vocabulary) moved to `sven-tool-api` instead; only the config-driven *engines* that decide an `ApprovalPolicy` (`ToolPolicy`, `RolePolicy`) stayed in `sven-tool-registry`, which is exactly the split the plan's own reasoning ("types go down, behaviour stays up") implies once the trait dependency is traced through. The plan's terse listing also omitted four existing `sven-tools` top-level modules with no natural home in either one-liner (`events.rs`, `tool_summary.rs`, `display.rs`, `params.rs`); all four depend on nothing above `sven-config`/`sven-hsm`/`sven-vocab` and are consumed by tools and/or surface-tier crates (never by the registry itself), so they moved to `sven-tool-api` alongside the trait they describe.

### Changed
- **sven-tools**: reduced to the ~18k LOC of concrete built-in tool implementations (`builtin/`) plus a re-export shim at the crate root and at the `tool`/`policy`/`events`/`registry` module paths, so none of the ~20 crates still writing `sven_tools::ToolRegistry`, `sven_tools::ApprovalPolicy`, `sven_tools::tool::ToolCall`, etc. needed to change (same "pure move + re-export, delete the shim later" pattern Phase 2.1 used for `sven-vocab`). `sven-tools -> sven-tool-registry` is a new same-tier (services) `architecture.toml` exception, tracked to be deleted once `builtin/` is carved into the domain-tier `sven-tools-{fs,exec,web,ctx,agent,gdb}` crates (5.2-5.7) and this crate either shrinks to nothing or is deleted outright.
- **sven-mcp-client**: repointed at `sven-tool-api` directly instead of `sven-tools` (it only ever used `Tool`/`ToolCall`/`ToolOutput`/`ApprovalPolicy`/`OutputCategory`/`ToolCapability` - trait-level vocabulary, never the registry). This closes out the `architecture.toml` same-layer exception recorded against this exact edge when the ratchet was first seeded, which named this repointing as its own resolution condition; the exception is deleted.

## [1.9.0] - 2026-03-22

### Added
- **sven-frontend**: shared agent-wiring layer extracted from `sven-tui` for reuse across frontends.
- **sven-gui**: Slint desktop GUI; **`sven-ui` merged into `sven --gui`** (single binary).
- **GUI**: session persistence; **lazy chat loading**; **per-session token usage** persisted; full **markdown** in the chat view; markdown in **thinking and tool result** bubbles; scrollable tool bubbles; **todo** tool results in chat; vertical chat layout; sidebar **search** filter; SearchInput/SearchBar styling; Slint GUI skill.
- **Channels (`sven-channels`)**: `Channel` trait and multi-platform adapters; E2E integration tests for channel → manager → reply.
- **Scheduler (`sven-scheduler`)**: cron, interval, and one-shot jobs.
- **Integrations (`sven-integrations`)**: email, calendar, and voice.
- **Memory (`sven-memory`)**: SQLite store with FTS5 semantic search.
- **Config**: schema for channels, scheduler, email, calendar, voice, memory, and webhooks.
- **Node**: generic **webhook** endpoints; proactive agent integrations wired through bootstrap and tool registry.
- **Skills**: load system-installed skills from `/usr/share` and `/usr/local`; **always reload skill content from disk** when the agent loads a skill.

### Fixed
- **GUI**: nested-runtime panic on `--gui`; Slint layout, interaction, display, ask-question UX, picker, queue, spinners, markdown wrapping, session list busy indicator, completion, errors, clear, highlighting (multiple rounds of fixes).
- **TUI**: markdown aligned with GUI (block quote vs list); first completed todo item no longer shows a stray bullet.

### Changed
- **GUI**: large UI refactor; removed standalone "current tool" display in favor of clearer chat-centric UX.
- **Docs**: README condensed and expanded with accurate feature lists; user guides for channels, scheduler, email, calendar, voice, memory, webhooks, and use cases; **AGENTS.md** updated for sven-frontend, sven-gui, and dual-binary layout.

## [1.8.1] - 2026-03-15

### Added
- **Tests (`sven-model`)**: coverage that the full MCP tool schema is passed through to the model API.

### Fixed
- **MCP**: omit `null` `capabilities` in `initialize` for strict servers; show **disabled** status when `enabled: false` in config.
- **MCP**: wait for tools in headless mode and refresh on `ToolsChanged`.
- **TUI**: compile fixes for **ratatui 0.30**; `CompletionOverlay` viewport now driven by `ListState` (removed fixed `max_visible`).

## [1.8.0] - 2026-03-14

### Added
- **MCP client**: broad client-side MCP server support (SSE, sessions, OAuth integration).
- **MCP OAuth**: PKCE flow with auto-auth, token lifecycle, and **scope discovery** (no manual scope lists).
- **CLI**: `sven mcp` auth flow; default OAuth redirect **`sven://sven.mcp`** with container fallback; **`cursor://`** support.
- **Release**: `make` release targets accept **`--no-confirm`** for non-interactive runs.

### Fixed
- **MCP / OAuth**: RFC-compliant PKCE; stop perpetual auth loops; trigger OAuth on **401**; skip OAuth flows in **headless/CI**; improved SSE and session handling.
- **Config**: recognize `mcp_servers`; fix **SKILL.md** frontmatter parsing.

### Changed
- **Headless**: apply settings on startup; reduce unlabelled noise; show context path.
- **TUI**: focus the input pane when it is clicked.

## [1.7.5] - 2026-03-13

### Added
- **TUI**: **conversation cost** in the status bar.
- **GDB**: `gdb_start_server` Makefile target made target-agnostic.
- **Docs**: `AGENTS.md` added.

### Fixed
- **Tokens / UI**: status bar token display; subagents run at correct depth; restore subagent chat hierarchy on restart with new chat at top; suppress noisy tracing when a subagent runs `acp serve`.
- **Subagents & sessions**: subagent UX, agent error handling, and background session completeness.
- **sven-config**: default model auto-detection priority (**OpenRouter** first) with regression test.

### Changed
- **CLI**: auto-enable **headless** mode when a **positional prompt** is provided.
- **TUI**: focus the chat list on click so keyboard navigation applies immediately.

## [1.7.4] - 2026-03-12

### Added
- **OpenRouter Auto & Free routers**: `openrouter/auto` and `openrouter/free`
  are registered in the model catalog and resolvable via `--model
  openrouter/auto` / `--model openrouter/free`. `openrouter/auto` is the
  default out-of-the-box model (replacing `openai/gpt-4o`) when
  `OPENROUTER_API_KEY` is available. `auto_router_allowed_models` in
  `driver_options` maps to the nested `plugins` structure expected by the
  OpenRouter Auto Router API.
- **Benchmark**: Terminal-Bench 2.0 evaluation via Harbor.

### Fixed
- **TUI drag/resize**: unified system - `SplitPrefs` extracted from `LayoutCache` for durable split dimensions; `anchor_offset` on `ResizeDrag` so borders track the grab point; `PeersSplitBorder` in `HitArea`; single `hit_test()` path.
- **Peers-split border drag**: use `peers_pane.y + peers_pane.height` as the sidebar bottom (fixes upward-drag snap to minimum).
- **Subagents**: inherit the **live model** from the parent.
- **Cache / tokens**: cache hit rate capped near ~49% from double-counted tokens - corrected.
- **CI**: record resolved model in chat output documents.

### Changed
- **Model catalog**: `models.yaml` parsed once per process via `OnceLock` `catalog_ref()`; lookups use the cached slice instead of cloning on every call.
- **Model provider**: `check_api_key_requirement` and `transform_openrouter_options` split into private helpers in `lib.rs`.
- **Repository**: `.gitignore` extended for Python `__pycache__` paths.

## [1.7.3] - 2026-03-11

### Added
- **Compound system tools**: built-in tools consolidated into action-dispatched
  compound tools for cleaner tool surface and fewer tool slots.

### Fixed
- Live timestamp removed from stable system prompt to avoid unnecessary prompt
  churn and improve caching.
- Model and mode transitions now apply immediately in the TUI instead of
  waiting for the next user message.
- OpenRouter: Anthropic prompt caching enabled for Anthropic models.
- `switch_model` takes effect in the next model turn (correct staging behavior).
- Mode upgrades from within a conversation are now allowed (tools no longer
  block mode changes).
- Grey-on-grey rendering artifacts in pager and chat view eliminated.
- Command prompt for `/command` is loaded from disk on each run so edits are
  picked up without restart.
- Modifier+click on chat content is ignored so the terminal can open links.
- OpenSSL cross-compilation for macOS and Linux aarch64 in CI.

## [1.7.2] - 2026-03-11

### Fixed
- E2E tests: replaced hardcoded local paths and forward `context_open` args in CI.

## [1.7.1] - 2026-03-11

### Fixed
- Clippy: remove empty line after doc comment in `task_tool.rs`.
- CI: centralize build commands via Makefile and fix macOS OpenSSL cross-compilation.

## [1.7.0] - 2026-03-10

### Added
- **ACP (Agent Client Protocol)**: full protocol compliance across server and
  client roles; `--model`/`--provider` for `acp serve`, model inheritance.
- **Unified todo tool**: replaces `todo_write` with a single tool supporting
  read/add/update/set actions.
- **Chat tree view**: subagent sessions shown as children in the TUI.
- **ToolDisplay trait**: chat view tool labels and summaries use shared display logic.
- **LLM-generated chat titles** and delete-active-chat; animation updates.
- **Compound tools**: 42 built-in tools consolidated into 14 compound tools.
- **P2P peers pane** in TUI; keyboard-first segment actions (per-line icons removed).
- Website: overhauled copy, SEO, and section SVGs; logo and hero font (JetBrains Mono).
- Comprehensive adversarial test suite (64 Rust + 25 Bats tests).

### Fixed
- Peers pane resize drag, peer list population, and P2P dial noise.
- Subagent exit code, chat pane keybindings, peers-split drag direction.
- Full tool result shown at expand level 2 in TUI.
- Task tool returns result immediately when PromptResponse arrives.
- Thought block display and subagent user message.
- Subagent inactivity timeout during long tool calls (bootstrap).
- Chat display and welcome screen after streaming refactor.
- Tool rendering, shell intent, subagent blocking, and character width (CJK ambiguous).
- Chat title race so LLM-generated title is used when available.
- Merge positional prompt with stdin in CI runner (not in main); workflow only for `-f`.
- File deletion (sven-input); trailing empty lines in segments; delete as default button.
- Build errors: `From<anyhow::Error>` for `FileModifiedError`, `ToolDisplayInfo` export.
- Pre-commit runs clippy only on staged files.

### Changed
- Streaming seasoning/thinking shown without backticks in gray dim text; thinking
  content preview instead of word count; tool scan animation sinusoidal;
  streaming cursor blink ~500ms; timeouts to prevent indefinite hangs.
- ACP used for subagent communication with structured streaming.
- Refactor: eliminate duplication and decouple crate architecture.

## [1.6.0] - 2026-03-09

### Added
- **Multi-session TUI**: run several conversations simultaneously without
  restarting sven. Collapsible chat list sidebar (toggle with `Ctrl+B`) with
  live status; `n` new session, `Enter` switch, `d` delete, `a` archive.
- **Background sessions**: switching away does not interrupt the agent; spinner
  shows running sessions; events buffered when you return.
- **YAML persistence**: sessions saved to `~/.config/sven/history/<id>.yaml`,
  restored on launch; last active session restored on startup.
- Per-session model and mode; mouse drag to resize chat list sidebar.
- **Inspector overlay**: skills, subagents, peers, context; `/tools` inspector
  with node-proxy support.
- **Parallel tool slots** (sven-core): streaming dispatch with multiple
  concurrent tool slots.
- Vim-style pane navigation (focus chat list / main pane).

### Fixed
- `/new` now creates a proper new session in the sidebar with isolated agent
  (no bleed from old session).
- Per-session `/model` and `/mode` state; queued messages and `abort_pending`
  cleared on new session; message-edit state cleared on new session.
- JSONL log path tracked per-session; state leakage on new sessions fixed
  (input, queue, edit state, agent state isolated).
- Chat list click no longer triggers wrong session's segment actions (HitArea
  hit-test); duplicate agent on initial session removed; message loss on exit
  fixed (session state saved).
- `wait_for_message` no longer drops replies when peer responds before waiter
  registers.
- Neovim double-response bug; inspector and pager UX improved.
- TodoUpdate segment ordering in tool output; chat pane selection and
  scrollbar ghost/stuck rendering.

### Changed
- Chat document formatting (sven-input); mouse routing centralized (HitArea);
  inspector overlay dead `kind` field removed; docs for parallel tool slots and
  multi-session TUI.

## [1.5.0] - 2026-03-09

### Added
- **Team orchestration** in sven-node with layered tool architecture (sven-team
  crate + TUI).

### Fixed
- Team tool confusion that caused the model to duplicate work and misuse APIs.
- Teammate task execution and node restart resilience.

## [1.4.0] - 2026-03-08

### Added
- **ACP (Agent Client Protocol) server** for IDE integration (e.g. Zed).
- **Agent team orchestration** (sven-team crate + TUI); multi-agent orchestration
  roadmap.
- Site: install script at install route; install action and package updates.

### Fixed
- ACP bridge: drop TextComplete/ThinkingComplete to prevent double output.
- Chat view display and find_file glob matching; subagent model wiring.
- Team picker keys through dispatch and missing key bindings.
- Clippy lints; pre-commit fails on format changes.
- CI and installation route fixes.

### Changed
- Docs: Zed ACP config snippet (`agent_servers`, not `assistant.provider`);
  README mentions ACP IDE integration.

## [1.3.2] - 2026-03-07

### Added
- `sven tool list` and `sven tool call` commands for direct tool invocation from the CLI
- Support for executing inline `<invoke>` tool calls emitted by MiniMax and similar models
- Subagent streaming via process-based TaskTool (replaces in-process execution)
- `/clear` and `/new` TUI commands for conversation management
- Cache hit percentage displayed inline after token counts in the status bar
- Cumulative session token totals shown instead of per-turn counts
- Context percentage now uses cumulative tokens for accuracy

### Fixed
- Unicode corruption when multi-byte characters span SSE chunk boundaries
- Token tracking for multi-call turns; simplified completion menu
- Correct `ctx%` denominator; exact provider token counts shown in status bar
- Grouped segment rendering and hardcoded test paths in TUI
- `/install` endpoint now served as plain text instead of SPA fallback

### Changed
- Site container runtime switched from nginx to `serve`
- Built-in tools refactored into categorised modules
- Types hardened and boilerplate eliminated across the core agent codebase
- Site placeholder images replaced with real sven SVG illustrations

## [1.3.0] - 2026-03-05

### Added
- **RLM context tools**: memory-mapped large-content analysis with `context_query`, per-sub-query timeouts, and real-time UI drain
- **TUI UX overhaul**: clean hierarchical agentic interface with improved input handling, multiline paste, and rendering fixes
- Clock-driven animations for thinking indicator, tool-scan, and stream cursor in TUI
- Shell-style input history in TUI
- Markdown table rendering in TUI
- Mouse drag selection in TUI
- `max_output_tokens` and `max_input_tokens` config fields per model
- Provider-first config structure with environment variable expansion
- React marketing landing page for [agentsven.com](https://agentsven.com)
- Install script served at `/install` from the site container
- Latest release version injected at site build time
- 70 integration tests for RLM context tools on real data
- 39-test end-to-end suite for `edit_file` tool
- bats end-to-end tests for context tools and error handling

### Fixed
- Garbled welcome logo - normalised row widths and fixed connector colours
- Welcome screen logo colours and tagline URL
- Multiline paste display, completion double-slash, and rendering artefacts
- Mid-turn mode consistency and mode display in status bar
- aarch64 OpenSSL build in CI (non-fatal fallback)

## [1.2.3] - 2026-03-03

### Fixed
- TUI node-proxy mode: connect, stream, and lock model/mode to node correctly
- Node-proxy TUI now forwards Resubmit events to the node (streamed responses)
- Stale waiter slots in the session multiplexer
- Session depth accumulation regression; aarch64 release build

### Changed
- Renamed `gateway` → `node` across the entire codebase for naming consistency

## [1.2.2] - 2026-03-03

### Fixed
- All circular message-loop paths across P2P channels (three separate loop vectors closed)
- Infinite session echo loops and delegation chain corruption in P2P network
- Dual-delivery of messages on the P2P session bus

### Changed
- Removed model auto-nudge from sven-core
- Updated dependency versions across Cargo workspace

## [1.2.1] - 2026-03-03

### Fixed
- Node model defaults, error messages, and CLI ergonomics improvements

## [1.2.0] - 2026-03-03

### Added
- **Agent-to-agent collaboration** via libp2p session messaging and named rooms
- **Browser web terminal** on sven-node with WebAuthn passkey authentication and PTY sessions
- **Plug-and-play TLS** for sven-node using Tailscale and a local CA

### Changed
- Complete overhaul of sven-tui with a modern ratatui architecture

## [1.1.0] - 2026-03-01

### Added
- MCP server support via `sven mcp serve`
- Node-proxy mode for `sven mcp serve` (proxies MCP requests through a remote node)

### Changed
- Updated SPDX licence tags across all crates

## [1.0.4] - 2026-03-01

### Fixed
- macOS OpenSSL build linkage

## [1.0.3] - 2026-03-01

### Fixed
- CI pipeline and release workflow errors

## [1.0.2] - 2026-03-01

### Added
- Initial public release
- Multi-arch release pipeline with CI builds for Linux x86_64/aarch64 and macOS, plus curl-pipe install script
- Codified context infrastructure: three-tier knowledge base for large codebases
- Agent-to-agent task routing over P2P with named rooms
- sven-node heartbeat, separate control-plane configuration, and configurable agent listen address
- Peer allow-list and mDNS local discovery for P2P networks
- `find_file` tool (unified from `glob` / `glob_file_search`)
- Apache 2.0 licence

### Fixed
- 12 P2P security vulnerabilities for hostile network deployment
- Circular delegation false-positive caused by empty peer ID in P2P
- Agent stall nudge firing on legitimate single-tool-call + answer patterns

[Unreleased]: https://github.com/swedishembedded/sven/compare/v4.1.1...HEAD
[4.1.1]: https://github.com/swedishembedded/sven/compare/v4.1.0...v4.1.1
[4.1.0]: https://github.com/swedishembedded/sven/compare/v4.0.1...v4.1.0
[4.0.1]: https://github.com/swedishembedded/sven/compare/v4.0.0...v4.0.1
[4.0.0]: https://github.com/swedishembedded/sven/compare/v3.0.0...v4.0.0
[3.0.0]: https://github.com/bosun-ai/sven/compare/v2.0.0...v3.0.0
[2.0.0]: https://github.com/bosun-ai/sven/compare/v1.9.1...v2.0.0
[1.9.0]: https://github.com/bosun-ai/sven/releases/tag/v1.9.0
[1.8.1]: https://github.com/bosun-ai/sven/releases/tag/v1.8.1
[1.8.0]: https://github.com/bosun-ai/sven/releases/tag/v1.8.0
[1.7.5]: https://github.com/bosun-ai/sven/releases/tag/v1.7.5
[1.7.4]: https://github.com/bosun-ai/sven/releases/tag/v1.7.4
[1.7.3]: https://github.com/bosun-ai/sven/releases/tag/v1.7.3
[1.7.2]: https://github.com/bosun-ai/sven/releases/tag/v1.7.2
[1.7.1]: https://github.com/bosun-ai/sven/releases/tag/v1.7.1
[1.7.0]: https://github.com/bosun-ai/sven/releases/tag/v1.7.0
[1.6.0]: https://github.com/bosun-ai/sven/releases/tag/v1.6.0
[1.5.0]: https://github.com/bosun-ai/sven/releases/tag/v1.5.0
[1.4.0]: https://github.com/bosun-ai/sven/releases/tag/v1.4.0
[1.3.2]: https://github.com/bosun-ai/sven/releases/tag/v1.3.2
[1.3.0]: https://github.com/bosun-ai/sven/releases/tag/v1.3.0
[1.2.3]: https://github.com/bosun-ai/sven/releases/tag/v1.2.3
[1.2.2]: https://github.com/bosun-ai/sven/releases/tag/v1.2.2
[1.2.1]: https://github.com/bosun-ai/sven/releases/tag/v1.2.1
[1.2.0]: https://github.com/bosun-ai/sven/releases/tag/v1.2.0
[1.1.0]: https://github.com/bosun-ai/sven/releases/tag/v1.1.0
[1.0.4]: https://github.com/bosun-ai/sven/releases/tag/v1.0.4
[1.0.3]: https://github.com/bosun-ai/sven/releases/tag/v1.0.3
[1.0.2]: https://github.com/bosun-ai/sven/releases/tag/v1.0.2
