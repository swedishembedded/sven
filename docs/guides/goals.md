<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Goals

A goal is an objective the session keeps working toward on its own: you set
it once with `/goal`, and sven takes turn after turn until the goal is met,
something blocks it, you pause it, or its turns run out (a goal can also be
given no turn limit). You see one answer
for the whole run, which ends when the goal stops.

The model does the work; it does not decide when the work is done. A check
command you trust decides that, or, without one, the model's own report, which
sven then marks as unverified.

## Commands

| Command | What it does |
|---------|--------------|
| `/goal <objective>` | Set the goal and start working on it now, with 20 turns. Replaces any goal there was. Only at rest: while a turn runs, wait for it or stop it first. |
| `/goal --turns N <objective>` | The same with `N` turns (at most 500). |
| `/goal --turns unlimited <objective>` | The same with no turn limit (the word is read in any case). The goal never stops as out of turns; it still ends when it is met, blocked, paused, cleared or stopped. |
| `/goal --check "<command>" <objective>` | The same, decided by that command (see `/goal check`). The flags go before the objective, in any order. |
| `/goal` or `/goal status` | Show the goal: its status, turns, check and last result, and what blocks it. Without a goal: `No goal is set. Set one using /goal command`. |
| `/goal check [--timeout SECS] <command...>` | Decide completion with a command from now on: the goal is met when it exits with status 0 within its time (default 600 seconds). It is a program and its arguments, run in the project without a shell of its own; quote an argument that holds spaces. |
| `/goal check off` | Remove the check; the model's report decides again. |
| `/goal pause` | Take no further turns. A turn that is running finishes. |
| `/goal resume` | Continue a paused, blocked or out-of-turns goal, with a fresh set of turns (an unlimited goal stays unlimited). |
| `/goal clear` | Drop the goal. A turn that is running finishes as an ordinary answer. |

Stopping the running turn (`Esc`, `/abort`, or stopping the answer from a
server) pauses the goal; `/goal resume` continues it.

You can also ask the agent to set the goal for you: "set the most
appropriately worded goal for this session". It words the objective (and a
check, when a command can decide it) with its `set_goal` tool, and the goal
starts when its reply ends, in the same answer. The agent sets a goal only in
a turn you started: during the goal's own turns it cannot change what it is
working toward, a turn that a notice started (a schedule firing, a case,
another session's message) has its `set_goal` call refused with the reason,
and a session that asks before tool calls asks you first.

## How a goal runs

Each turn starts with an instruction that holds the objective as you wrote
it, how completion is decided, and what the last turn and check showed. After
every turn that settles:

1. With a check set, the check runs. Only a passing check completes the goal,
   and it is marked **verified**. A check that cannot run or reaches no
   verdict pauses the goal; it never counts as a pass.
2. Without a check, the goal completes when the model reports it complete
   with the `update_goal` tool and says what shows it. It is marked
   **unverified**.
3. The model can report the goal blocked (a permission, a credential, a
   service, a decision only you can make). One report is not enough: the goal
   stops as **blocked** only when the same blocker is reported on three turns
   in a row, so the model first looks for another way. Its report says what
   fails, the evidence, what is done, what remains, what it needs from you and
   what must be true to resume.
4. Three turns in a row without any action (no tool call, no report) stop the
   goal as **blocked** with a report sven writes itself.
5. When its turns run out, the goal stops as **out of turns**, never as done.
   A goal with no turn limit never does; it takes turns until one of the
   other rules ends it, so give it a check, or watch `/goal status` (it shows
   "turn 12, no turn limit").
6. Otherwise the next turn starts, with what the check printed when it
   failed.

Repeating work is not a reason to stop: running the same failing test after
every change is how a fix gets made, and only the rules above end a goal.

A goal never widens what the session may do. Its turns and its check go
through the same permission gate as any other turn: the check needs the shell
capability, and a session that asks before running commands asks for the
tools the model calls. The model is told never to work around a permission;
a refused one is something to report.

## Where goals work

The goal always lives in the sven that runs the session, and every surface
speaks to it with the same `/goal` line:

- **The terminal** (`sven`): the status line shows what changed (`goal: ...`)
  and `/goal` shows the details. The goal is saved with the session, and a
  resumed session gets it back. This holds whatever model provider the
  session uses, a hosted one included: nothing about the goal leaves the
  machine.
- **`sven rc`**, on your computer or in a hosted environment: `/goal` is one
  of the commands a connected server can run ([Remote control](remote-control.md)).
  The goal's turns are one answer, every change reaches the server as
  `GoalUpdated`, and the goal is kept beside the conversation, so a host
  that restarts gets it back. A server asks how a goal stands with
  `report_goal`, answered from the running session or from what was kept.
- **A terminal attached to a server's conversation** (`sven rc attach --tui`):
  `/goal` here is sent to the conversation as its line, the `sven rc` that
  runs the conversation carries it out, and the goal it announces shows here
  as it does locally.
- **Headless runs**: a prompt that is a `/goal` line sets the goal and the
  run takes its turns, reporting each as `[sven:goal]` on stderr. The run
  ends as the goal does: exit 0 when it completed, 4 out of turns, 5 blocked
  (it needs a person), 6 paused; a line used wrongly exits 2 before anything
  runs: `echo '/goal --check "cargo test" fix the tests' | sven --headless`.
  A `/goal` line is read word by word (quotes dropped, spaces collapsed), so
  a program that must hand over a task as it is passes it with
  `--goal-turns N` (1 to 500, or `unlimited`): the whole prompt, from the argument or stdin,
  is then the objective verbatim, and the run is the same goal run.
  `--goal-check "<command>"` decides completion as `/goal --check` does and
  needs `--goal-turns`. The prompt must not itself be a `/goal` line, must
  hold at most 4000 characters (a longer one is refused, never cut), and the
  run cannot use the features of the full headless runner (`--artifacts-dir`,
  `--attach`, `--output-format`, a loaded trace and the like): each of these
  exits 2 before anything runs. `--output-trace`
  writes the goal run's trajectory, every turn of it:
  `sven --headless --goal-turns 30 --goal-check "make test" < task.txt`.
- **Editors** (ACP): a prompt that is a `/goal` line sets or steers the goal,
  and `/goal` alone answers with how it stands.
- **Programs** (`sven-sdk`): `Agent::goal` sets or steers the goal and runs
  it until it stops; `AgentState::goal()` reads it ([SDK](../reference/sdk.md#standing-goals)).

A goal that was running when its session stopped (a restart, a resumed
session, a change of mode or model) comes back **paused**: the work it was
doing may or may not have taken effect, so nothing runs again until you say
`/goal resume`.

## Goals of loop steps

A task of a harness workflow can give its agent a goal (`goal:` on the task,
[Harnesses](../reference/harnesses.md#the-language)). The same rules decide
it: a check (a command gate of the workflow) runs after every turn, the agent
reports with `update_goal`, and the goal stops as above. Two things differ:

- A goal that is not met when it stops (blocked, out of turns, or a check
  without a verdict) fails the task's attempt with `goal_given_up` and the
  goal's reason; a met goal lets the run go on to the next task. There is no
  `/goal resume` inside a run.
- The person's control comes through the run's steering channel instead of
  `/goal` lines: change the objective, clear the goal, or mark it met. Marking
  it met completes it unverified, on the person's word, and is recorded as
  their decision; the run goes on once the turn in flight ends. The workflow
  itself never has a goal.

## For integrators

Every change of the goal is a `GoalUpdated` session event: the goal as it
stands (or `null` once cleared) and a sentence saying what happened. It is
sent when a goal is set, takes a turn, is checked, changes status or is
cleared, and in answer to every `/goal` command, so a surface shows what it
last received.

```json
{"GoalUpdated": {
  "goal": {
    "id": "goal-1",
    "objective": "make the parser tests pass",
    "status": "active",
    "check": {"argv": ["cargo", "test"], "timeout_secs": 600},
    "last_check": {"outcome": "failed", "detail": "..."},
    "turns_used": 2,
    "max_turns": 20,
    "verified": false
  },
  "note": "The check fails; turn 3 of 20."
}}
```

`max_turns` is the turn budget, or `null` for a goal with no turn limit (the
note then reads "Turn 3, no turn limit."). A goal saved before unlimited goals
existed, with a number there, loads unchanged. To set one, `GoalCommand::Set`
takes `max_turns` as a number, the string `"unlimited"`, or nothing for the
default of 20 turns.

`status` is one of `active`, `paused`, `blocked`, `completed` and
`budget_exhausted`; a blocked goal carries `blocker` with the fields of the
report, and a stopped one `reason`.

Asked with the control command `report_goal` (a session id), a `sven rc`
host answers with a `goal` event (`{"type": "goal", "session_id": ...,
"goal": ...}`, `goal` null when there is none) that belongs to no answer.

A goal command sent with no answer open is the person's turn: it ends with
`TurnComplete`, or, when it starts work, with the end of that work. A command
sent while an answer is open (`/goal pause` during a goal) only changes what
follows: it never starts work and ends nothing, even if the turn it was sent
during has finished by the time it arrives - setting or resuming a goal that
way is refused, and says so.
The machine's side is described in
[State machines](../concepts/state-machines.md).
