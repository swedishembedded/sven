<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements durable, replayable records of agent
conversations for its clients. If your team needs expertise in event-sourced
conversation history that every view agrees on, then you can procure our
services by sending an email to info@swedishembedded.com.
-->

# ADR 0014: The journal records what a server decides about a conversation

## Status

Accepted. Extends [ADR 0011](0011-one-interaction-model.md) and [ADR
0013](0013-journal-versions.md): the interaction model folds the additions
below into its snapshot, so a surface draws a conversation from the model
alone.

## Context

A server that keeps conversations for many people decides facts that a host
does not know: who of the people a conversation is shared with wrote a
message, which files they attached, a conversation's move to another place,
that a tool call belongs to a service the person connected and sends their
data to a model they must allow. It also knows how full the model's context
window was. None of these was in the journal, so a surface that draws the
model's snapshot still had to read the server's own copy of the messages
beside it, and the two copies had to be joined.

## Decision

Everything below is additive. Existing entries and fields keep their meaning.

**Fields of `message`** (all optional, omitted when unset):

- `by`: who wrote a person's words when it is not the conversation's owner.
  An opaque reference that the server resolves for display. It is never an
  address or a name.
- `files`: the names of the files the person attached, in order. The content
  of a file stays with the server; `attachments` still holds only the images
  and sounds the model was shown.
- `mentions`: what the message names or points at (an app, an item, a file of
  another conversation), each as the label a surface shows.

**Field of `turn_ended`**: `context { used, window }`, how many tokens the
next request reads and the model's window when known. A host writes it from
the token counts of the turn's requests; absent when none reported them.

**Two kinds a server writes** as facts it decides, like any server entry:

```json
{"kind":"approval_details","call_id":"c1","connector":{"service":"...","account":"...","tool":"...","asks":true},"data_sharing":{"model":"p/m","allowed":"once"}}
{"kind":"conversation_moved","from":"This computer","to":"Cloud","initiator":"agent","goal_cleared":true}
```

- `approval_details` names the connected service a call belongs to, and that
  it sends the person's data to a model they must allow, with what they
  allowed (`once` or `always`) after they decided. A later entry of a call
  replaces the fields it names and keeps the others. The host cannot write
  it, because it does not know either fact, and a host's `approval_asked`
  cannot be amended by a server, so these are entries of their own.
- `conversation_moved` is a line of the transcript: the place it was in
  (absent when none), the place it moved to, who asked (`person` or `agent`;
  a later value reads as `unknown`) and whether a goal was left behind.

**The plan mode of a message** needs no new entry: `settings_changed` already
records the mode. The model gives each answer the mode that stood when the
answer's first entry was applied (`Message.mode`).

**Capability.** `journal-facts` is among the capabilities every host offers.
It says: this host keeps the three fields of `message`, and takes
`approval_details` and `conversation_moved` when a server appends them. A
server sends a host the fields and the two kinds only when it announced the
token (JNL-11); to a host that did not, it sends the message without the
fields and sends neither kind. A host that numbers its own journal and
re-reads what it was sent would otherwise drop the fields and the two
entries would differ from what the server stored. A reader that does not
know a field ignores it, and one that does not know a kind skips it (JNL-8).

**What stays with the server by design.** The amount a person was charged
for an answer is money: it is the server's ledger's, never in a public
journal, so a surface reads it from the server beside the conversation. The
breakdown of where a request's tokens went is a per-request diagnostic that
live frames already carry; the journal's `request_context` records what the
requests were sent with.

**The model.** `Message` gains `author`, `files`, `mentions` and `mode`; an
approval card gains `connector` and `data_sharing`; a `conversation_moved`
entry is a message of the role `note` holding the part `moved`; the snapshot
gains `context { used, window }` from the latest `turn_ended` that has one,
and, for a session that runs in this process, from the same fold of the
requests the host's writer uses.

## Consequences

- A surface draws authors, attachments, plan mode, move lines, approval
  variants and context use from the model alone, and the server can stop
  keeping a copy of its messages for the transcript.
- An older host never sees a field or kind it did not offer; an older reader
  shows the conversation without them.
- The context use of a conversation read from the record is known at the end
  of each turn, not while a request runs; the live frames still show that.
