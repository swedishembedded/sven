<!--
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

SPDX-License-Identifier: Apache-2.0
-->

# Follow and correct a headless run

A headless run can serve its conversation on a local socket while it works.
You watch it from another terminal, send a correction when it goes the wrong
way, and leave; the run goes on with your correction and records it in its
trajectory as yours. A program can follow the same run as a stream of JSON
lines. Nothing listens on the network and no server is involved.

## Serve a run

```bash
sven --headless --control-socket ./attempt.sock --output-trace trace.json "fix the failing test"
```

`--control-socket PATH` makes the run listen on a Unix socket at `PATH` until
it ends; the socket is removed then, also when the run stops on a timeout, a
budget or Ctrl-C. The socket is created `0600` and the run takes connections
only from processes of the user it runs as. The parent directory must exist.
A socket left by a run that ended is replaced; one a running session still
answers, or any other file at `PATH`, is refused.

The run is the socket's one session. Attaching never starts another agent:
what you send goes to this run, and nothing else.

`--control-socket` serves a headless run (`--headless`, or `--stdin`); a goal
run (`--goal-turns`) cannot be served. `sven harness run --control-socket PATH`
serves a harness run the same way: the session is the run, running until it
ends, and each message you send steers its agent steps (the next model turn
reads it; the run's recording keeps it).

## Attach from a terminal

```bash
sven attach ./attempt.sock          # read it live and write to it
sven attach ./attempt.sock --tui    # the same, in the full-screen UI
```

`sven attach` prints the conversation so far and then what happens, one line
per message, tool call and tool result, and a note when the agent starts an
answer. Each line you type is sent as your message:

- While a turn runs, it steers the turn: the agent takes it at its next safe
  point (after the tool calls in flight, before its next model request) and
  goes on with it. It appears in the conversation as `user: ...` once taken.
- When no turn runs, or the turn ends before taking it, it is the run's next
  message, answered before the rest of a workflow's steps.

Ctrl-C or the end of input (Ctrl-D) detaches; the run goes on. When the run
ends, `sven attach` says so and exits.

With `--tui` the run opens in the full-screen UI: the answer streams in with
its tool calls, and a message sent from another terminal appears as yours.
Nothing runs on this machine's side of the socket: the model, tools and
permissions are the run's. A headless run answers its tool permissions by its
own policy, as it does unattended, so no permission question is put to you.

Several terminals may attach at once, and each may send messages: the
protocol has no single writer, and messages are taken in the order they
arrive.

## If the connection drops

When the connection drops while the socket is there, `sven attach` connects
again for ten seconds and continues only if the socket serves the same
session (the id it named when it first connected). Otherwise it says why and
ends:

- `the session ended: its control socket ./attempt.sock is gone`: the run is
  over (exit status 0).
- `./attempt.sock now serves another session (...)`: a different run took the
  path (exit status 1).
- `could not reach the session again within 10 s: ...`: the socket is there
  but does not answer (exit status 1).

## Follow from a program

```bash
sven attach ./attempt.sock --events
```

`--events` prints the run's control events as JSON lines, one per line, and
sends nothing. It ends when the run ends (exit status 0). The first line names
the session, the second holds the conversation so far, and every line after
it is an event of the run as it happens:

```json
{"type":"session_list","sessions":[{"id":"6971e554-41f6-52eb-b5a6-7b370e856d5c","mode":"agent","state":"running","working_dir":"/work","created_at":"2026-12-14T15:25:02.660961300+00:00"}]}
{"type":"history","session_id":"6971e554-...","entries":[{"role":"user","text":"fix the failing test"},{"role":"assistant","text":"[tool_call shell]"}]}
{"type":"session","session_id":"6971e554-...","event":{"ToolCallFinished":{"call_id":"tc-1","tool_name":"shell","output":"...","is_error":false}}}
{"type":"session","session_id":"6971e554-...","event":{"Steered":{"text":"use the fixture in tests/data"}}}
{"type":"session","session_id":"6971e554-...","event":{"TextDelta":"Using the fixture"}}
{"type":"session","session_id":"6971e554-...","event":"TurnComplete"}
{"type":"session_state","session_id":"6971e554-...","state":"idle"}
{"type":"session_state","session_id":"6971e554-...","state":"completed"}
```

- `session` carries one session event (`event`, as the
  [control protocol](remote-control.md) forwards it): the agent's streamed text
  (`TextDelta`, `TextComplete`), its tool calls (`ToolCallStarted`,
  `ToolCallFinished`), each message that starts a turn (`UserMessage`), each
  message that steered one (`Steered`), the turn's end (`TurnComplete`,
  `Aborted`), and the rest of the run's events. `EventsDropped` says the
  follower fell behind and lost `count` events.
- `session_state` says the run is `running` a turn, `idle` between turns, or
  `completed` (it takes no more messages and is about to end).
- After a reconnect, `session_list` and `history` come again.

## The socket's protocol

The socket speaks the control protocol of [remote control](remote-control.md),
one JSON object per line of at most 1 MiB, commands in and events out:

| Command | Answer |
|---------|--------|
| `{"type":"attach","session_id":ID}` | `history`, then every event of the run |
| `{"type":"subscribe","session_id":ID}` | every event of the run from now on |
| `{"type":"unsubscribe","session_id":ID}` | no more events |
| `{"type":"send_input","session_id":ID,"text":TEXT,"steer":true}` | nothing; the message shows as `Steered` or `UserMessage` once taken |
| `{"type":"list_sessions"}` | the `session_list` again |

Every connection starts with the `session_list` naming the one session; `ID`
is its `id`. A `send_input` without `steer` is refused while a turn runs.
Anything else the protocol has (files, shells, approvals, a new session, a
message's attachments or mode) is not offered: it is answered with
`{"type":"node_error","code":400,...}` and changes nothing. Code `404` names
another session's id, `409` a message the run cannot take now (a turn runs and
it does not steer, or the run has ended: it was not delivered), `429` too many
messages waiting. A line that is not a control command is answered with a
`400` and the connection is closed.

The session id is durable: it is the run's trajectory `session_id` when that
is a UUID, otherwise the version 5 UUID of it (URL namespace), so a run that
continues a trajectory (`--trace`) serves the same id again.

## In the trajectory

A message you sent is a user step of the trajectory, as a typed message is,
marked as yours:

```json
{
  "step_id": 5,
  "source": "user",
  "message": "use the fixture in tests/data",
  "extra": {
    "sven": {
      "origin": "human",
      "intervention": {
        "source": "control-socket",
        "delivery": "steer",
        "sent_at": ["2026-12-14T15:25:04.120871+00:00"]
      }
    }
  }
}
```

`delivery` is `steer` when the running turn took it, and `message` when it was
the run's next message. `sent_at` lists when each message the step holds
arrived (a turn takes the messages sent before one safe point together, as one
step). The steps after it are what the agent did with it.
