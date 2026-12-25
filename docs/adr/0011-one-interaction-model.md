<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements one consistent view of agent work across
terminals, browsers and editors for its clients. If your team needs expertise
in event-sourced agent interfaces then you can procure our services by sending
an email to info@swedishembedded.com.
-->

# ADR 0011: Every surface folds one record with one interaction model

## Status

Accepted. Amends [ADR 0009](0009-loop-language-extensions.md) (person gates
gain a subject), beside [ADR 0010](0010-person-gate-names-a-role.md), which
names the role that decides. Each part is described in the reference from the commit that
implements it.

## Context

One conversation is shown in several places at once: the terminal, a
browser, an editor, a program that follows a headless run. Each of them
derived what to show from the session events by its own code: which part of
an answer a streamed word belongs to, whether a completed reply replaces the
words already shown, which step a gate waits at, which actions a person can
take. The derivations differed, so the same conversation looked different in
different places, and a reconnect could show an answer twice.

Four facts were also missing from the record:

1. A streamed word did not say which answer, which part of it and which
   position it has. A client that joined during an answer, or got a
   duplicate, could only guess.
2. A change of the conversation's model or mode was not an entry, so a
   client rebuilding from the journal could not tell which model answered.
3. A tool could return text and files, but not typed objects (a loop, a
   run, a result) that a client shows as a card with actions.
4. A person gate could ask a person to judge, but could not name what is
   judged (a set of changes, an artifact, a physical item), and its findings
   were one text, not comments on lines.

## Decision

**One model.** `sven-interaction` is a pure crate: it folds journal entries
and live frames into a snapshot of one conversation, and answers the entities
to show, the actions a person can take now (with the reason an action is not
available), where a composed message goes, and a one-line summary. The
terminal uses it natively. Other clients use its WebAssembly build, which the
package of `packages/loop` carries. No client derives these itself.

**Frames name their place.** A streamed session event of an answer carries
`part` (the part's index in the answer, from 0) and `offset` (the position of
its first character in the part, in Unicode scalar values). A part is a run
of text, a run of reasoning, or one tool call. The host stamps the fields
with the model's `PartTracker`, the same rule the model applies to an
unstamped stream, and says so with the capability `stream-identity`. A
completed entry replaces the frames of its part; a later frame for a
completed part is ignored; a duplicate frame changes nothing.

**Settings are entries.** `settings_changed` records the conversation's
model and mode after a change, and who changed it.

**Tools return entities.** A tool result can carry entities beside its text:
kind, id, title, summary, state, a bounded set of fields, actions and links.
The bounds are constants in code. An entity whose kind a client does not know
is shown as a reference card with its title and link, never dropped.

**A person gate names its subject.** A person gate can name what is judged:
the changes of a step execution, an artifact version, or a description of a
physical item with its evidence. A verdict can carry comments, each tied to a
file and lines or to a part of the artifact. A changed subject cancels a
verdict given for an earlier version of it. This is how a loop asks a person
to review work; it adds no second approval path.

**Commands name the attempt.** A steer, a goal control and a resolution name
the step execution, the item and the attempt they are for, so a repeated task
or a task name used again in another run is never confused.

## Consequences

- A client that reconnects gets the entries after the sequence number it
  holds, the frames of the parts still in flight, and then new frames, and
  computes the same snapshot as a client that never left.
- The old fields stay readable: an unstamped frame is placed by the same
  tracker; an older client ignores `part`, `offset`, entities and subjects.
- The shared conversation document becomes redundant for reading a
  conversation; its readers move to the journal and the live stream, and it
  is removed once none is left.
