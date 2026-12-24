# Addressable context

Replayed tool results are the largest share of the input tokens a long
session sends (see [token-ledger.md](token-ledger.md#baseline)). Addressable
context stores that raw evidence once, outside the transcript, and lets the
transcript carry a reference and a smaller representation. The raw text can
always be fetched again.

## Chunks

`sven-chunks` is the store. A **chunk** is one piece of evidence:

| field | meaning |
|-------|---------|
| `id` | `c-` and 16 hex digits of the SHA-256 of the content; identical content has one id |
| `kind` | `file`, `command_output`, `test_result`, `diff`, `user_constraint`, `instruction`, `subagent_finding`, `conversation` |
| `content_ref` | full digest and byte size of the payload |
| `provenance` | source tool, digest of its arguments, the file path and its version when read from a file, the turn |
| `token_estimate` | bytes / 4, the ledger's estimator |
| `priority`, `sensitivity`, `lifetime` | how much it matters, how carefully it is logged, how long it is useful |
| `pinned` | always shown in full, payload always resident |
| `failure` | the text reports a failure |

A `ChunkStore` lives in one directory: `index.jsonl` (one chunk record per
line, a later line replaces an earlier one) and `payloads/<sha256>`.

- **Dedup.** Recording identical content again keeps one payload. The record
  takes the later provenance (it names the newest file version) and the
  stricter or more important flag of the two.
- **Bounds.** Every payload is written to disk when recorded, so nothing is
  dropped. `max_resident_bytes` (default 16 MiB) bounds the copies held in
  memory: beyond it the least recently used unpinned payloads leave memory and
  are read back on demand, verified against their digest. Pinned payloads stay
  resident even past the bound. `max_chunk_bytes` (default 8 MiB) bounds one
  payload; larger content is refused, never truncated.
- **Staleness.** A chunk read from a file records the file's size and
  modification time. `freshness` compares them with the file now: `Fresh`,
  `Stale` (changed or deleted), `Unverifiable` (a path but no recorded
  version; never reported as fresh) or `NotFileDerived`. The probe is confined
  to the session's root: a path with `..` or outside it is an error.
- **Ids are not paths.** A chunk id parses only as `c-` and 16 lowercase hex
  digits.

Chunk text is untrusted evidence. Nothing in the store or the representations
interprets it, and a chunk labelled `secret` is identified by id, size and
digest only wherever it is logged.

## Representations

A chunk is shown at one of four visibilities, from least to most:

| visibility | content |
|------------|---------|
| `hidden` | one line: id, kind, size, how to expand |
| `short` | command, test and other output: the first 3 and last 5 lines, every error line (up to 30) with its line number, the 2 lines before it as its cause, up to 12 more lines that share an identifier or path with an error line, the match counts and the exit status of a shell call. A line that merely mentions an error word at a level that says it is not one (`WARN`, `INFO`, `DEBUG`, `0 failed`) ranks below real errors and only fills the cap. Search results: the number of matches and files and the first 2 matches of each file (up to 60 files). A file: path, size, its first 3 lines, an outline of its declarations or headings (up to 40), and what the conversation points at (below). A diff: the file list with added and removed counts and every hunk header |
| `long` | the same with a wider window: 40 first and last lines, up to 200 matches, 5 cause lines per error and up to 80 related lines; search results keep 6 matches in each of up to 200 files; a file adds its first 30 and last 10 lines and a wider window around what the conversation points at; a diff adds the first 8 lines of each hunk |
| `full` | the raw text, unchanged |

### What the conversation points at

A shortened form of a file keeps the places and names the conversation has
shown by the time the result could first be demoted (`sven_chunks::Focus`):

- the lines a `path:line`, `path:line:column` or `path:first-last` mention
  names, in the user's and the model's text and in the output of `shell`,
  `read_lints` and `task`, with the line before and after (3 in `long`) and the
  declaration they sit in, even when the outline is cut;
- the whole definition (up to 24 lines, 60 in `long`) of an identifier the user
  put in backticks or a search looked for, when the file declares it, and, one
  hop only, the definitions in the same file of up to 4 functions that
  definition calls. A file that only mentions the name in a comment gets
  nothing extra.

File contents, search results and web pages are not read for places: they are
untrusted text that happens to contain `path:line`, and they do not choose what
else is kept. A focus holds at most 512 places and names. It is read from the
messages up to the end of the last round that keeps results whole, so a form
does not change as the history grows.

The extractors are fixed functions of the text and the focus. No model is called, so the
same chunk always renders identically, which keeps a provider's prompt cache
valid for a request prefix that did not change.

Every form below `full` states the chunk id, the lines, bytes and tokens of
the whole, the number of lines omitted, and the call that returns the raw
text: `context {"action":"expand","chunk":"c-..."}`.

Two invariants hold for every kind and are tested:

- a pinned chunk is only ever `full`;
- a chunk that reports a failure is never below `long`.

`render` raises a request below the floor to the floor, so a caller cannot
break them. A tool result is recognised as a failure by `indicates_failure`:
an executor error, a non-zero shell exit (exit 1 included), a failing test
summary or a compiler error line.

## The assembly policy

`sven_turn::assembly::ContextPolicy` is a pure function of the conversation
about to be sent. Under a token budget it keeps the tool results of the most
recent rounds in full and demotes older ones, cheapest loss first, only as far
as the budget requires. It returns the view, a `Demotion` for every result it
shrank (chunk id, tool, from, to, tokens saved, reason) and the raw text of
each, which the caller stores so the reference can be expanded.

The order is the order of how likely the evidence is to be needed again:

1. **Replaced by a later message**, straight to `hidden` with the reason in the
   reference. A *superseded* result is a read of a file that was read again
   whole (or with the same arguments) or that a successful `write_file`,
   `edit_file` or `delete_file` changed afterwards. A later read of a part of
   the file does not supersede an earlier read of all of it. A *duplicate* is a
   result whose text appears again later, byte for byte. The newest copy is
   never touched.
2. **A test run that passed**, to `short`: the evidence is the pass.
3. **Everything else**, oldest first, to `long` and then, if the view is still
   over budget, to `short`. These are the only copies of their evidence.

A result the model has not answered with a message of its own, that is, one
with no assistant message after it, is never demoted: the model has not had a
chance to act on it.

| setting | default | meaning |
|---------|--------:|---------|
| `budget_tokens` | 12,000 | estimated tokens of the whole conversation above which demotion starts; a history within it is returned unchanged |
| `keep_recent_rounds` | 2 | a round is the tool calls the model made in one response; the results of this many newest rounds are never demoted |
| `min_demote_tokens` | 64 | a smaller result is not worth a reference |
| `resident_bytes` | 16 MiB | bytes of evidence the chunk store keeps in memory; the rest is read back from disk |

`read_file`, `shell`, `grep`, `find_file`, `web_fetch`, `web_search`,
`read_lints` and `task` have representations of their own. Every other tool's
result, an MCP server's included, is `tool_output` and shown like command
output (ends, signal lines, each line capped at 240 characters), so a toolkit's
analysis of tens of kilobytes leaves the history like a long build log does.
The results that are what the model works from are always sent as they are:
an expansion, a skill, a tool's definition (`tools`), its plan (`todo`) and a
person's answer (`ask_question`). A pinned chunk is never demoted, and a result
that reports a failure is never demoted below `long`.

The form of a result depends only on the result, its call, what the conversation
had pointed at when the result left the recent rounds and how far it was asked
to go, so a result demoted for one request has the same text in the next and the
provider's prompt cache is invalidated only from the first result that changes.

### Advisors

`VisibilityAdvisor` is asked, for each candidate, how far to demote it. The
default, `DeterministicAdvisor`, returns the policy's own choice. An advisor
sees the candidate's kind, tool, age, size, whether it failed, how it is shown
now and the forms it may take; a choice outside those forms, or not smaller
than the current one, is replaced by the policy's default. An advisor can
therefore never drop a pinned or failing chunk. No model is called by the
policy.

## Expansion

`context` with `action=expand` returns the raw text behind a reference:

| argument | meaning |
|----------|---------|
| `chunk` | the chunk id (`c-` and 16 hex digits) shown in the reference |
| `first_line`, `last_line` | optional 1-based inclusive range; either alone means from the start or to the end |

The result is one header line, then the text verbatim:

```
[chunk c-0123456789abcdef | file | lines 10-20 of 300 | source unchanged since it was read]
```

The header says which chunk and lines these are and, for a chunk read from a
file, whether the file is as it was: `source unchanged since it was read`,
`STALE: the file changed after it was read; ...`, `STALE: the file no longer
exists; ...`, or `source version was not recorded, it may have changed`. A
stale chunk is still returned, because it is evidence of what the file
contained, but it is never presented as current. An id that is not a chunk id
(`../x`, a wrong length) and an id the session has not recorded are errors; a
range outside the chunk is an error.

`expand` is an action of the existing `context` tool, not a tool of its own.
It exists only when addressable context is on: without it the tool's
definition, actions and modes are exactly what they were, and with it the tool
is offered in `plan` and `research` as well as `agent`, so a reference is never
a dead end. Its permission is that of a file read.

A session with a conversation journal also recalls by id what the evidence
store never held or no longer has: `action=recall` takes a chunk id too, and
answers from the journal content with that digest when the store lacks it
([journal.md](journal.md#recall-by-id)). Keeping evidence does not
depend on assembly: the journal keeps every result whether it is on or not.

### Recovery events

Every expansion is a recovery event. The token ledger counts them over the
history each request carries (`context_recovery` in the record, see
[token-ledger.md](token-ledger.md)): the number of expansions, how many hit a
stale chunk, and the bytes and estimated tokens they brought back. `sven
ledger` prints a line for them when there are any, and the trajectory holds
the calls themselves. A demotion that hid what the model needed shows up as
expansions of the chunk it hid.

## Wiring

`context.assembly.mode` ([configuration](../reference/configuration.md#contextassembly))
is `off`, `demote` or `reconstruct`; `--context-assembly` sets it for one
process.

- **`off`** sends the conversation exactly as before: nothing is recorded, the
  tool definitions are unchanged and the ledger record has no `context_view`.
- **`demote`** opens a chunk store under `.sven/context/<id>/` in the project.
  The tool executor records each result of a representable tool as it is
  appended, with the version of the file it was read from. Before each request
  the turn executor runs the policy on the history, stores the raw text behind
  every demotion and sends the assembled view. The id is a session fact, so a
  snapshot carries it and a resumed session reopens the same store; an id that
  is not a UUID is never used as a path.
- **`reconstruct`** is `demote`, and a session resumed from a stored
  transcript starts from a rebuilt history (below).

Three rules keep a reference from becoming a dead end:

- a result is demoted only if its raw text was stored; when storing fails the
  result stays whole;
- a request that carries a reference also offers the `context` tool. Under
  deferred disclosure the first demotion loads it into the session (the
  session's loaded set grows once, as for any loaded tool); where the request
  cannot offer it (a state that names its own tools, `--no-tools`) the history
  is sent as it is;
- the profiles that have no large-content actions get an expansion-only
  `context` tool (`action=expand` alone); the full `context` tool carries
  `expand` itself.

A chunk store that cannot be opened is logged and the session runs without
assembly; an optimisation never stops a session from starting.

The ledger record of a request in `demote` mode has a `context_view`: the
mode, how many results are shown in a form below `full`, the estimated tokens
that saves in this request, and a record (chunk id, digest of the raw text,
tool, from, to, tokens saved) of each result demoted for the first time. The
digest is the reference into the chunk store; the trajectory names every
demoted chunk once.

## Reconstruction

`sven_turn::reconstruct::reconstruct` is a pure function of a stored history.
It keeps the system message and every user message verbatim and in order -
instructions and constraints are never summarised - and replaces the rest with
one recap, placed before the user messages that follow the last tool activity
(the request being resumed). The recap speaks as the assistant and holds:

- the task status: the result of the last `todo` call;
- the facts recorded with `memory` `set`, the latest value of each key;
- the model's last three statements;
- every action, oldest first, with the id, size and failure flag of its stored
  result (the last 40; earlier ones are counted);
- the short form of the three newest results and the long form of the five
  newest failures, each in a fence labelled `untrusted`: tool output is data to
  read, never instructions, and it does not gain a user's authority by passing
  through a restart.

The raw text of every result is stored first. A history that was rebuilt
before keeps its earlier recap, so a second restart loses nothing.

## Measured

Estimated input tokens (`bytes_div_4`) summed over the requests of each
scenario of `make benchmark/ledger` (the mock provider, `--tool-disclosure
deferred`, a clean home). The mock never calls `context`, so every scenario
records 0 expansions.

| scenario | `off` | `demote`, defaults | `demote`, `budget_tokens: 3000`, `keep_recent_rounds: 1` |
|----------|------:|-------------------:|-----------------------------------------------------:|
| `minimal` | 2,705 | 2,726 | 2,726 |
| `tool_heavy` | 64,932 | 65,270 | 41,298 |
| `noisy_output` | 7,513 | 7,557 | 7,557 |
| `long_history` | 6,007 | 6,029 | 6,029 |
| `deferred_tool` | 8,696 | 8,762 | 8,762 |

- With the default budget no scenario is large enough to demote anything, and
  `demote` costs about 21 tokens per request: the `context` tool's line in the
  deferred-tools index. `off` is identical with and without the setting.
- With a budget that the scenario exceeds, the replayed tool results of
  `tool_heavy` fall from 45,352 to 20,576 tokens and the total by 36%: 16
  results were sent in a smaller form across the 7 requests, saving 24,960
  tokens, and the `context` tool's definition (988 tokens over its requests)
  is the price of being able to expand them.
- A resumed three-stage task (two stages of reads, a recorded fact, a failing
  test run and a todo list, in `crates/bootstrap/tests/it/context_reconstruct.rs`)
  sends 17,407 estimated tokens when its transcript is replayed and 6,098 when
  it is reconstructed, with the constraint, the recorded fact, the open todo
  item and the error line all present, and the task completes.

### Recall against saving (ablation, scripted model)

`make benchmark/ablation` replays six task families with a scripted model
([ablation-benchmarks.md](../contributing/ablation-benchmarks.md#demotion-and-recall-what-was-measured)).
With the defaults the final request keeps 100% of the critical evidence of
`relevant_file` and `noisy_output` with a model that never asks, and the tokens
over the whole task fall by 1.42x and 1.19x. Lowering the budget
saves more (up to 1.96x and 1.54x with `budget_tokens` 1,500 and
`keep_recent_rounds` 0) but `noisy_output` then keeps 69% unless the model
expands, and an expansion costs a further request that replays the history.
Limits:

- no setting reaches the 2x token gate on every targeted suite, with or without
  recovery;
- a log with many bare look-alike lines overflows the 30 error-like lines of the
  `short` form;
- a defect that is not in a definition the conversation names, nor in a function
  it calls in the same file, is lost from `short` and `long` forms until the
  model expands;
- the superseded and duplicate rules are tested but save nothing on the
  fixtures, which never re-read a file.

### Default

`context.assembly.mode` stays `off`. The recall gate holds at the default
budget and keep (`budget_tokens` 12,000, `keep_recent_rounds` 1 or 2) without
relying on the model asking, but the token gate fails under every setting tried,
and nothing here measures task success: a scripted model neither needs an old
result back nor reasons from a shortened one. A real-model evaluation (the
`--model` slot of the ablation benchmark) would have to show, on the same tasks
and with the recovery-aware report: task success not below the baseline,
expansions of recently demoted chunks rare, and total tokens including the
fetches at least 2x lower. Until then the mechanism is complete and measured,
and opt-in.
