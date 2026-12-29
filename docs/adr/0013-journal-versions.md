<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements durable, replayable records of agent
conversations for its clients. If your team needs expertise in event-sourced
conversation history that every view agrees on, then you can procure our
services by sending an email to info@swedishembedded.com.
-->

# ADR 0013: The journal records versions of a message and withdrawn entries

## Status

Accepted. Extends [ADR 0011](0011-one-interaction-model.md): the interaction
model folds the two entry kinds below. Each part is described in
[the journal reference](../internals/journal.md) and
[the interaction model](../internals/interaction-model.md) from the commit
that implements it.

## Context

A person edits a message, asks for an answer again, retries a failed answer
or removes messages. The journal has no entry kind for any of them; only the
context cause `rewrite` exists, and that records a changed request, not what
the person did. So each surface keeps its own copy of "which version of the
conversation is the current one", and the copies disagree. A reader of the
journal alone (an export, a trace) never sees that an edit happened, and the
interaction model cannot be the one interpretation of a conversation (ADR
0011) while that state lives outside it.

The journal is append-only (JNL-2): an edit cannot rewrite or delete the
message it replaces, and a removal cannot delete what it removes.

## Decision

Two entry kinds, both append-only, both about entries that already exist.

**`version_started`** says that from one entry on, the conversation continues
in a new version.

```json
{"kind":"version_started","from_entry":"c1#7","cause":"edit"}
```

- `from_entry` is the id of the entry the new version replaces from: the
  person's message being edited (`edit`), or the first entry of the answer
  being replaced (`regenerate`, `retry`). Every message of the thread whose
  first entry is that entry or a later one, and that was written before this
  entry, belongs to the previous version.
- `cause` is `edit`, `regenerate` or `retry`. A cause a later release adds
  reads as `unknown` and is kept.
- The edited text is not in this entry. It is the next message entry written
  on the thread, an ordinary `message`, so its content is stored by digest
  like any other (JNL-4) and its `answer_id` names the new answer. For a
  regeneration the new answer is what follows.
- `from_entry` names an entry of the same conversation with a smaller number
  than the entry that holds it. A writer that cannot name one writes no
  entry; a reader never invents a version.

**`entries_withdrawn`** says that a range of entries is no longer part of the
conversation a person reads.

```json
{"kind":"entries_withdrawn","from_entry":"c1#7","to_entry":"c1#12"}
```

- The range is inclusive and in entry numbers: `from_entry` is not after
  `to_entry`, both are of the same conversation and both are before the entry
  that holds the range.
- A message is withdrawn when its first entry is in the range. The entries
  stay in the journal, and an export or a trace still reads them.
- No entry takes a withdrawal back: a person who wants the words again writes
  them again. A range written twice, or overlapping an earlier one, changes
  nothing the first did not.

**Order and identity.** Entries are applied in the order of their numbers,
once each (the rule the model already follows). A fold that sees the two kinds
in that order gives the same conversation however its live frames interleave
(JNL-15).

**A reader that does not know them** reads each as `Body::Unknown` and skips
it (JNL-8), as for every later kind. It shows every message, the replaced
ones and the new ones, in the order they were written. That is the reader
before this ADR, so nothing breaks; the person sees the conversation without
the edit applied.

**Capability.** The capability `journal-versions` is among the capabilities
every host offers (`x-sven-capabilities`). It says: this host writes
`version_started` and `entries_withdrawn` into its journal, and takes them
when a server appends them. A server appends the two kinds only to a host
that offers it (JNL-11); a server that does not know the token stores the
entries a host uploads like any entry, because a journal fact keeps its body
as it was written. A surface needs no capability: it reads what the journal
holds, and a model that predates the kinds skips them.

**The model.** `sven-interaction` folds the kinds (ADR 0011). A
`version_started` hides the messages of the previous version from the shown
conversation and keeps them as an earlier version. The message where the
versions diverge lists them in `Message.versions`, each with the entry it
starts at, its cause and whether it is the chosen one; the chosen version is
the latest. Choosing another version is a later step. An `entries_withdrawn`
removes the messages in its range from the shown conversation.

**Where sven writes them.** The terminal's edit, regenerate and retry write
`version_started` on the conversation's own thread and go on there; the
edited text is the next `message`. They do not fork the thread: the model
folds the conversation's thread only, so a fork would leave every other view
(a server's reader, another terminal, an editor) with the old version and none
of what follows. `thread_forked` stays for real branches (a conversation
forked into a new one, nested threads). A reader that shows or rebuilds a
conversation applies the two kinds as the model does
(`sven_journal::shown_entries`); one that needs every entry (an audit, the
file itself) reads them all. A server that keeps conversations writes the kinds for the
edits it decides, as a fact like any other it decides; a host that replaces
its history on such an edit writes nothing, because it does not know the
cause.

## Consequences

- An export of the journal shows that an edit, a rerun or a removal
  happened, and what it replaced.
- Every surface can draw versions from the model and drop its own copy.
  Until it does, nothing changes for it.
- An old reader shows replaced messages next to their replacements. This is
  accepted: the kinds are additive and negotiated, never a lockstep release.
- A person cannot select a version yet. The chosen version is always the
  latest.
- Versions nested inside an earlier version are not listed: an earlier
  version is a record of what was replaced, not a conversation that goes on.
