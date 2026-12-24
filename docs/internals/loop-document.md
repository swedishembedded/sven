<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements solutions for letting people and agents edit
one agent program at the same time for its clients. If your team needs
expertise in CRDTs for structured documents then you can procure our services
by sending an email to info@swedishembedded.com.
-->

# The loop document

A loop that several people and agents edit at once is a shared document: each
editor holds a replica, replicas exchange updates in any order and any number
of times, and all reach the same document. The merge is Yjs: `yrs` in Rust
(the crate `sven-loop-doc`, kernel tier) and `yjs` in JavaScript. This page is
the encoding both sides use; a JavaScript editor that follows it edits the
same document as sven.

A server that keeps loop documents stores their updates as opaque bytes and
never needs to read them.

## Shared types

A loop document (format `sven-loop-doc/1`) has six root types:

| Root | Yjs type | Holds |
|---|---|---|
| `document` | `Y.Map` | the main document's top-level keys, except `workflow` |
| `tasks` | `Y.Map` | every task, wherever it is written, by its name: name → `Y.Map` of the task's keys |
| `workflow` | `Y.Array` of strings | the names of the top-level tasks, in order |
| `imports` | `Y.Map` | each imported workflow: path relative to the package root → `Y.Text` of its YAML |
| `resources` | `Y.Map` | each skill and script: path → `Y.Map` `{content: Uint8Array, executable: boolean}` |
| `meta` | `Y.Map` | `format`: `"sven-loop-doc/1"`; `header`: `Y.Text` of the comment lines the document opens with |

A task's `Y.Map` holds every key of the task except `name`, which is its key
in `tasks`, and `do`. A loop task with a `do:` body holds `do` as a `Y.Array`
of the names of its body's tasks, in order. A task's name is its stable id
(see [Harnesses](../reference/harnesses.md)), so an edit of a task is a change
inside its map, and moving a task changes only the arrays of names.

## Values

Every other value is encoded by its YAML type:

| YAML | Yjs |
|---|---|
| map | `Y.Map` (keys are strings) |
| list | `Y.Array` of encoded values |
| string under a prose key | `Y.Text` |
| any other string, number, boolean, null | a plain value |

The prose keys are `description`, `goal`, `instructions`, `prompt`, `run`,
`script`, `system`, `task` and `text`, in any map, when their value is a
string. Their text merges character by character: two people who change
different words of one instruction both keep their change. Every other string
(a name, a profile, a gate in a list) is replaced whole, because merging two
edits of a name character by character makes a name nobody wrote. A list item
is never `Y.Text`.

Numbers are JavaScript numbers; a whole number is written back as an integer.
A YAML tag or a key that is not a string cannot be held, and loading such a
document is refused.

Text offsets count UTF-16 code units, as JavaScript strings do.

## Writing

A change is a patch against what the document holds, so it is as small as the
edit: a key set or removed, the characters of an instruction between its
common start and end replaced, a name inserted into or removed from an array
of names (a longest common subsequence, so a moved task is one removal and one
insertion). Loading a bundle into an empty document is the same patch against
nothing.

A loop's document is created once, by one replica; the others start empty and
apply its updates. Two replicas that each load the same bundle hold two
different documents, and their merge lists every task twice.

`LoopDoc::apply_edits` takes the [edit operations](../reference/harnesses.md)
(`set`, `remove`, `insert`, `move`, `rename`), applies them to the document as
it is with the harness compiler's checks, and writes only an edit whose own
result compiles; it returns the change as one update. A rename removes the
task's map under its old name and adds it under the new one, so an edit that
another replica makes to the same task at the same time, under its old name,
is lost.

## Reading

Converting the document back to a harness bundle writes the same text on
every replica: top-level keys in the order `api_version`, `name`,
`description`, `inputs`, `imports`, `variables`, `agent`, `execution`, `gates`,
`workflow`, `success`, `outputs`, then any other by name; a task's `name`
first and its `do` last; every other map's keys by name; the header comment
before them. Comments elsewhere and flow style are not kept.

What a merge can leave is resolved the same way everywhere:

- a name listed twice (two people moved one task at the same time) is written
  once, at its first place, reading depth first;
- a name whose task was removed is skipped;
- a task no array reaches (the loop it was in was removed while someone added
  to its body) is written at the end of the workflow and reported as an error
  at `tasks.<name>`. The next edit of the document places it where it is
  shown, or the person moves or removes it.

## From JavaScript

The npm package `@swedishembedded/sven-loop` (`packages/loop`, built with
`make build/loop`) carries this crate compiled to WebAssembly. Its
`LoopDocument` binds a yjs `Y.Doc`: a replica of the Rust mapping follows
every update of the document, and what it writes (a bundle, edit operations)
is applied to the document as one update, so the document's own provider
sends it to the other editors. Plain yjs edits of the same document, such as
a text editor bound to a task's `Y.Text`, merge with it; the package's tests
show both converging.

## Revisions

The live document may be invalid for a while after a merge: two edits that
each compiled can conflict (one removes a gate another starts to use).
`LoopDoc::validate` gives the document's text and every problem with its path:
what the merge left and what the compiler refuses. `LoopDoc::snapshot` takes a
revision, the bundle and the digest the compiler computes, and is refused
while there is a problem: a run executes only a revision, never the live
document.

Convergence is not authority: who may change a loop is decided by whoever
accepts updates, not by the merge.
