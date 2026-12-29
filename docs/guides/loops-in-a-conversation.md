<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Loops in a conversation

A **loop** is a plan of ordered steps that drives the conversation you are
in. Each step is a prompt for the agent you are already talking to, a command
that runs, or a list of items that a group of steps is run for, one by one.
After each step a check decides whether it is done, so a long process (refactor
every file that matches a rule, with a test and a commit for each) goes on to
its end without you typing "continue", and rests with a reason when it cannot.

A loop is not a [goal](goals.md). A goal keeps one objective going until a
check you trust is met; a loop is a plan with a shape you can read, change and
save. A conversation has one driver at a time: while a loop runs, rests Blocked
or is paused, `/goal` and the model's `set_goal` are refused, and a loop cannot
be started while a goal is active.

This page is for the person using a loop. The language is in
[Programmable harnesses](../reference/harnesses.md), the tool the agent uses is
[`loop`](../reference/tools.md#loop).

## Make a loop

Any of these gives the conversation a plan. It is shown, not started:

- **Ask for one.** "Make this a loop" after you have done a process by hand,
  or "refactor every file that calls the old parser, with a test and a commit
  for each". The agent loads the `loops` skill, writes the plan with one
  `loop write`, and says in a few lines what it does and which inputs it has.
- **`/loop`**, with nothing after it, makes a loop of the process the
  conversation followed. `/loop <text>` is what you want: the name of a saved
  loop to run, a process to turn into a loop, or a change to the loop the
  conversation has.
- **A saved loop or a template.** `loop find` lists those the session can read;
  `sven` carries two: `each-item` (change each item of a list the same way,
  check and commit each one, then validate the whole) and `plan-build-check`
  (plan, wait for your approval, build, check, sweep for what went stale).
- **A YAML document** of the harness language (`context: conversation`), given
  to the agent to write with `loop write`.

The agent fills in what the plan needs (its **fields**: inputs you give and
variables the run finds) from the conversation and the repository, and says
where it found each value. It does not invent one: a field it cannot find is
named, and you answer it.

## Run it

You start a loop; the agent does not (a call that starts it is refused unless
you asked for it in the turn). While it runs:

1. Each step is put to the agent as a prompt that begins with a short header: the
   loop's name, `step 2 of 5`, the item in a for-each, what is true when the step is
   done, and the titles around it. The prompt is marked in the conversation as the
   loop's, not yours.
2. A prompt of a loop carries no authority of yours. The turn it starts cannot
   use the tools that only you may use, cannot start, resume, cancel, close or run
   again a loop, and cannot touch a goal. It can pause the loop.
3. When the agent thinks the step is done it calls `loop report` with
   `status: done` and the evidence, or `status: blocked` and what it needs. A
   step with checks (a `verify` command, a command step) is decided by them. A
   step with neither is decided by the report; when the agent ends its turn without
   one, it is asked once for a verdict in a fixed form; an answer that is not valid is
   asked again at most two times, and then the step is Blocked with "the model gave no
   valid verdict". An answer is never taken as done because it says so.
4. A failing command is given back to the agent to repair, as many times as the
   step allows (`repair`); after that the step is Blocked.

A message of yours while it runs is answered after the turn in flight ends and
before the next prompt of the loop, which then says that you wrote.
Pause lets the turn or command in flight end and then rests the run;
resume continues at the step it was in. A restart of the host finds the same state
and carries on from it.

To run a loop without a conversation open, `sven harness run <file>` runs
a document with `context: conversation` on a conversation the run makes; it needs
no account.

## Blocked

A step the loop cannot decide rests the whole run as **Blocked** instead of
failing it, and keeps your place. The causes are: repairs that did not work, a
field with no value that the agent cannot find, a `blocked` report, a turn that
failed for a reason outside the step (an error of the model's service, no
credit), and a step that asks for you (`plan-build-check` asks you to approve
its plan this way). Nothing runs and nothing is sent while it rests. The reason,
and the evidence, stay with the step.

You choose:

| Action | Does |
|--------|------|
| Try again | Runs the step again as a new attempt |
| Mark done | Takes the step as done and goes on after it |
| Skip | Goes on without it |

A restart of the host finds a Blocked loop still Blocked.

### Stop here

To end a step that is going the wrong way without waiting for it, press **Stop here**
on the step that runs (`S` in the terminal's work view). The turn in flight ends and the
step rests Blocked with the reason "stopped by you"; the loop does not pause. Try again,
Mark done and Skip then decide as for any Blocked step. Stop here is offered only for
a step that is taking a turn of the conversation (a step that runs a command has no turn
to end), and the turn a loop prompt started cannot use it. To rest the whole loop
between steps, pause it instead.

## Run a step again

You can run a step that is done, skipped or Blocked again. It is a new attempt, and
the earlier ones stay in the record. Steps after it that used its result are marked
**stale**; the loop never runs them again on its own. Run the stale steps too, or leave them as
they are. A step with an effect outside the machine (`effect: external`, such as
a push) asks you to confirm first. Write commands so that a second run is safe
(commit only when there is a change). One item of a for-each cannot be run again yet:
run the for-each step again.

## Change the plan

Ask in words ("add a lint step after the tests") and the agent edits the plan by
step name (`add`, `change`, `move`, `remove`), or edit it where your client shows
the plan. The rules:

- A step that has started cannot change. A new step goes after it.
- A step you wrote, a step that came from a saved loop or a template, and every
  command and check is **protected**. The agent cannot change one in a turn that
  a loop prompt started, and in yours it needs your approval to remove or weaken it.
- An edit that does not compile changes nothing, and says why.
- A plan has at most 200 steps.

## Keep a loop

- **Save.** `loop save` writes the plan as a new revision of a saved loop (earlier
  revisions are kept), or a new loop. It goes to the project's `.agents/loops/<name>/`
  when the project has an `.agents` directory (sven never creates one), else to
  `.sven/loops/<name>/` in your home. When a loop completes, the agent says once that
  it can be saved. It saves only when you ask.
- **Save as template.** A template is a loop with no value filled in. Saving as
  a template drops every filled value and is refused, naming the literal and the step,
  while a prompt, command or check still contains a value that was filled in. Ask the agent to make
  it generic ("make a reusable template of this loop"): it turns the specific file
  names, repository names and numbers into inputs with a description, and rewrites the
  steps to use them. A literal you want kept stays when you say so. A template is a new
  loop and never replaces the one it came from.
- **Copy as YAML.** `loop read` with `as_yaml` (and **Copy as YAML** where a client
  shows the plan) gives one harness document that `sven harness compile` accepts, in
  every state of the plan. Every field that has a value is written as the default of its
  input, so a copy with all values filled runs with `sven harness run` and asks for
  nothing. A plan that does not compile shows why and copies nothing.

## In the terminal

Every conversation the command line starts is local: it is kept on this machine, signed in
or not, and nothing of it, loops included, goes to a server unless you share it. Share one
for a run with `--share`, a running session with `/share`, a saved one with `sven share`, or
every interactive session with `tui.record: true` (off by default). `--local` is accepted and
does nothing. The status bar says `local` or `shared` from the start. A conversation holds its
loop on its own journal, with no account. When
a plan becomes ready, the work view opens beside the chat one time (`tui.loops.open:
never` turns that off; if you close it, it does not open again for that conversation).
It shows a header line (the loop's name, its state, the step it stands at, and the main
control), a line of values with where each came from, and the steps with their states.
The status line says `loop 3/5 ▶ Refactor each file` while it runs, `⏸` when paused, and
"Loop needs you" when a step is Blocked.

| Key | Does |
|---|---|
| `p` | play the loop, or pause it (also "Play the loop" in the palette) |
| `t`, `d`, `n` | on a Blocked step: try again, mark done, skip |
| `R`, `f` | run a step again; leave a stale step as it is |
| `S` | stop here: block the step that runs |
| `e` | change the step: tell sven what to change |
| `c` | copy the loop as one YAML document |
| `a`, `A` | save the loop; save it as a template |
| `m` | ask sven to make the loop generic, when a template still holds literal values |
| `C` | remove the loop from the conversation |

## In a client

A client that attaches to the conversation through `sven rc` or the Agent Client
Protocol and whose host lists the capability `conversation-loops` can show the plan
as rows of steps with their states, the fields with their values and where each came
from, and the stale marks, and can send the commands open, start, pause, resume, fill,
run again (`rerun`), leave a stale step (`keep_stale`), stop the running step
(`stop_step`, "Stop here"), close and the answer to a Blocked step. It can also save the
plan (`save`: as a loop, as a new revision of the loop it came from, or as a template,
with the checks above) and list the loops and templates the conversation may read
(`library`; names, descriptions and inputs, never conversation data). The record is the
conversation's journal: nothing of a loop is kept anywhere else. The commands are in
[Remote control](remote-control.md) and the [ACP reference](../reference/acp.md); a host without
the capability refuses them, and a client then shows the plan read-only.

A client reads a conversation of a server from its journal, the way the terminal does,
so a sven older than this release cannot show a server's conversations or their loops: it
is told to update.

## Agents and steps with a context of their own

A subagent the agent starts, and a step that takes its turns in a context of its own
(`agent`, `predict` and `delegate` steps), work on a **nested thread** of the conversation.
The journal opens it with a `thread_opened` entry (`what: agent` or `step`, naming its
parent and, for a step, the run, step, item and attempt). A client folds it into one card
that opens in place, read-only, and marks it running, done or failed; the main thread
holds none of its entries. A separate agent's thread was opened by a `thread_forked`
entry before; it is `thread_opened` now ([journal](../internals/journal.md)).
`sven rc export` and `sven chats export` write a directory for each nested thread, and no
`runs/<run>/trajectory.json` for a run whose steps took their turns on nested threads.

## Archived chats

A chat on a server can be archived: out of the default list, kept, never deleted by that. The
terminal's library lists **Chats** (the archived ones left out), **All chats** and **Archived**,
and `a` archives or unarchives the conversation under the cursor. A client over ACP
lists with `_meta["sven.archive"]` (`active`, `all` or `archived`) and archives with
`sven/conversation/archive` and `sven/conversation/unarchive`; the state is the server's, and a
conversation that only lives on this machine has none.

See also: [Programmable harnesses](../reference/harnesses.md#conversation-steps),
[Goals](goals.md), [`loop` tool](../reference/tools.md#loop).
