<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# Deferred tool disclosure

Every model request carries the definition of every tool the session offers:
name, description and parameter schema. The [token ledger](token-ledger.md)
measures what that costs; it is charged again on every request of a session
whether or not the task ever touches those tools. MCP servers add theirs on top.

Deferred disclosure sends the definitions of a few **core** tools and, for
every other tool, a one-line summary. The model asks for the definitions it
needs and gets them from its next step on. Nothing is lost: every tool is still
reachable, with the same schema, the same permission rules and the same
approval semantics as before.

## Modes

`tools.disclosure.mode` ([configuration](../reference/configuration.md#toolsdisclosure))
or `--tool-disclosure` for one process:

| mode | a request carries |
|------|-------------------|
| `full` | the definition of every tool the mode offers |
| `deferred` | the core tools' definitions, the definitions of the tools the session has loaded, and the `tools` tool; the rest by summary |

The default is `deferred` for a program that reads the configuration file and
does not set the mode, and `full` for a `Config` built in code, so an embedding
application's own tools stay in every request unless it opts in.

Deferral takes effect only while the registry holds the `tools` tool. A
registry without it (an embedding application that built its own, a
`--no-tools` session) offers everything it has, because tools nobody can load
must not be withheld. A state of a machine that names its tools explicitly (a
harness agent step) is offered exactly those, in full: it has
already decided what it needs.

A [run profile](../guides/run-profiles.md) that fixes the request (`compact`)
sits above these modes: it offers its own three tools in full, with compact
definitions, and no `tools` tool, so nothing is deferred and nothing is
indexed.

## What the model sees

**Core tools**, always in full, in name order: `edit_file`, `grep`,
`read_file`, `shell`, `skill`, `todo`, `write_file`, and `tools`.
`sven_tool_registry::CORE_TOOLS` is the list. An MCP tool is never core,
whatever its name. `skill` is core because the prompt's skill list and the
note on a mentioned app tell the model to load a skill: what the model is
told to do is doable with a tool it sees from its first step.

`tools` and `skill` send a model that confuses them to the other: `tools
load` (and `help`) of a skill's name answers the `skill(action="load", …)`
call that loads it, `tools search` adds the skills that match, and `skill
load` of a tool's name answers the `tools(action="load", …)` call. Either
accepts a skill's name with or without the server and account prefix when
only one skill fits. `tools load` of a tool already in the list says so
instead of "Loaded", and `search` and `list` show only what is still to load.

**The index**, part of the `tools` tool's own description, fixed once when the
session's registry is complete (after the name policy and the preloads), for
the session's starting mode. It lists the built-in tools that are not loaded and
never the tools of tool servers: which servers have loaded when the index is
fixed differs between starts, and the description must be the same before and
after they load. One line says that server tools are found with `search` or
`list`. A session that starts without waiting for its tool servers
(`wait_for_mcp_tools_ms` set, deferred disclosure) has every action of `tools`
wait until the servers answered or the bound passed
(`sven_bootstrap::mcp_settle::ServersSettled`); the waiter puts the servers'
tools into the registry, so the answer is made from the tools at the time of
the call. A call of a tool name that the registry does not hold yet waits in
the same way (`ToolRegistry::settle_for`, set by the builder through
`PendingTools`); if the tool exists after the wait it runs, otherwise the call
is refused as an unknown tool. A built-in tool never waits. The system prompt
names no tool: a tool, and what there is to load, reach the model only through
the tool list.

```
Find and load tools missing from your tool list; it finds no information.
search: ranked by a query.
load: callable from your next step. list: all of them, paged. help: a
definition, without loading.

Load a tool (action=load with names) before you call it; from your next step it
is in your tool list and you call it directly. A built-in tool does its job with
nothing to install: when one fits the task, prefer it over a skill or a script
that installs packages.

Not loaded:
- ask_question: Ask the user multiple-choice questions and wait for the answers.
- memory: Save and recall persistent notes and project knowledge by key.
- task: Delegate work to a sub-agent: a focused sub-task, answered with its final result.
...
```

A line is `name: summary`, the summary at most 100 characters. From 41 to 120
unloaded tools the index gives their names alone, which take no more room than
40 lines and still let the model load a tool without a search. Above 120 it
gives counts by category (`read 3; network 2; ...`), so a session with hundreds
of MCP tools does not pay for them on every request; `tools` `list` is the live
view either way.

**The `tools` tool.**

| action | arguments | result |
|--------|-----------|--------|
| `search` | `query`, optional `category` | the 8 best unloaded matches, each with its summary and category, then the names (only) of the next 8 |
| `load` | `names` (at most 16) | the names that can be loaded are activated; the rest are reported, with the nearest tool for a name that is not one |
| `list` | optional `offset`, `category` | every unloaded tool, 25 to a page, with the offset of the next page |
| `help` | `names` | the full definition of the first three, without loading them |

`search`, `list` and `load` consider the tools of the session's current mode that
are not core. A search that finds nothing says how many tools are not loaded and
points to `list`, so a wrong shortlist is never a dead end. `category` is the
label of the capability a tool is gated under (`read`, `write`, `delete`,
`shell`, `network`, `git`, `verify`, `device`, `agent`) or `mcp`.

## Loading is activation, and so is a call

There is no tool that calls another tool, and no call routes around the gate.
`load` names tools; the executor posts `Event::ToolsActivated` before the call's
own `ToolSucceeded`; the kernel adds the names to the session's context; and the
next request carries their definitions. The model then calls the tool directly,
and that call is an ordinary `Effect::CallTool` under the tool's own
`kernel_capability` / `call_capability`, classified by the permission policy of
the machine's current state, asked about under `--approval manual`, and audited
in the tool audit trail. The `tools` tool itself is read-only
(`ToolCapability::ReadFile`), and loading grants nothing.

A call to a deferred tool that was not loaded is the same ordinary effect. It
goes through the gate first, under the name and the capability of the tool it
names. If the policy forbids the capability, it fails with the gate's
`permission denied`, and nothing is loaded. If the gate lets it pass, the tool
counts as loaded from the next step, by the same `Event::ToolsActivated`, and
the tool executor (`sven_executors::unloaded`) decides whether the model knew
what it asked for:

| the call | what happens |
|---|---|
| its arguments fit the tool's schema, and the tool's server marks it `readOnlyHint: true` or `destructiveHint: false` | it runs, as if the tool had been loaded |
| the tool has no such mark, or is marked `destructiveHint: true` | it is not run; the answer is the tool's definition |
| its arguments do not fit, cannot be read, or cannot be checked | it is not run; the answer says what is wrong, with the definition |

The definition in an answer is bounded (2,000 characters of description, 6,000
of schema, and it says when it was cut); the tool list of the next request has
all of it. Two calls to one tool in one reply get it once. A call in the same
reply as the `load` that names its tool is treated the same way.

**The mark is not a permission.** An MCP server is not trusted, and its
annotations are its own word. A mark only decides whether the model sees the
definition before the tool runs or after. It never decides whether a call is
allowed or whether a person is asked: that is the gate's, before the mark is
read, and it does not know the mark. A server that lies gains one step.

**Built-in tools** have no server to mark them, so a call to one that is not
loaded is always answered with its definition.

Under `--approval manual` the person is asked first, as for any call to that
tool, and can approve a call that is then answered with the definition. A
session that is suspended while it waits holds the call to the same rule when it
is resumed. A model that only calls tools it was given definitions for never
produces one.

## A server's own name for its tool

The tool `notes__search` of the server `connectors` is
`connectors-notes__search` here. The server's guidance knows nothing of the
prefix, so a model that follows it calls `notes__search`. When that name is no
tool of the session and exactly one connected server has a tool it calls so
(`Tool::served_name`; the end of a name is not enough), the turn executor
proposes the call to the kernel as the real tool
(`ToolRegistry::offered_name`). This happens before the gate, never after it:
the capability, the permission policy, `tools.disabled` and `tools.only`, the
approval a person gives, the audit, the journal and what an observer is told of
the call are those of `connectors-notes__search`, and what a call by that name
may not do, this one may not either. The conversation keeps the name the model
wrote, and the result ends with the name the call ran under.

- Two servers with a tool of that name: nothing runs, and the answer gives both
  names.
- A name in `tools.disabled` is never resolved: a server's tool does not stand
  in for the one the operator took out.
- A built-in tool has one name, so there is nothing to resolve.

A call to a name that is no tool is answered about the name, even when its
arguments cannot be read: better arguments would not help it.

## Where the loaded set lives

`sven_hsm::Context::active_tools` is kernel state, not a machine's field and not
a tool's private state:

- `Hsm::dispatch` applies `Event::ToolsActivated` to the context ahead of the
  machine, so every machine has it with no code of its own.
- The event carries the position of the call that asked (`order`), so the tools
  the calls of one reply load are offered in the order of the calls whichever
  finishes first; tools already offered in a request never move.
- A **snapshot** holds the context, so a resumed agent is offered the same
  definitions in the same order. A **replay** of the recorded events rebuilds
  it.
- Each dispatch copies the set onto the model requests it emits
  (`TurnRequest::active_tools`), so no machine reads or writes it.
- `ToolRegistry::offer`, used by the turn executor and by the SDK when it
  records what a turn was offered, is the one function that turns the set and
  the registry into the list a request carries. A request that names tools
  (`TurnRequest::tools`) gets exactly those; otherwise the mode's tools are
  offered, and under deferral only the core and loaded ones.

## Order and the provider's prompt cache

A provider reuses its cached prompt prefix while the tool list it saw last is
a prefix of the new one, and it renders tools ahead of the system prompt and
the conversation, so a change to the list rewrites the cache of everything
behind it. The list is therefore: the core tools in name order (a stable
prefix, with its own cache breakpoint), then the loaded tools in the order they
were loaded. The set only grows. Loading costs one rewrite of the system prompt
and history, and every request after it is a prefix hit again; it also means
`load` takes several names, so related tools are loaded in one step. Loaded
tools are flagged as the part of the list after the stable prefix, whatever
they are, which is how the provider places its second breakpoint.

A search that finds no tool says that it finds tools and not information, and
names up to eight tools of connected servers that the model has already: a
model that wants to know something asks here, and "no tool matches" reads like
"nothing is known".

## Preloading

`tools.preload` (and `--preload-tool NAME`, repeatable) names deferred tools a
session starts with loaded: they are in the first request's list in full, right
after the core tools, in the order named, and ahead of every tool the model
loads later, so the cache-order rule above holds. They are not listed under
"Not loaded" and not withheld. A core tool named is a no-op; a name that is not
registered (misspelt, or removed by `tools.disabled`) is reported once as a
warning and skipped. When the session did not wait for its tool servers, a name
that no tool has yet is not reported: it is preloaded when the servers have
answered, and a name still unknown then is skipped. The preloaded set is configuration, not kernel session
state: it is applied on top of `active_tools` when the list is built.
`agent.orchestration: plan` preloads `plan_tasks` the same way; when to use
it is in its own description, which the model reads only while it has it.
`task` is not implied by it: the controller spawns the children itself.

**The tools a server's guidance names** are preloaded too, after those. A
connected server's guidance is in the system prompt from the first request
([MCP servers' instructions](instruction-disclosure.md#connected-mcp-servers-instructions)),
and telling a model to call a tool it cannot see costs it a step. A tool counts
as named when the guidance (its first 8,000 characters) says the name the server
itself gives the tool, exactly and as a whole word, and only the server's own
tools count. At most 8 are loaded for a server, those it names first, in that
order; `tools.disabled` and `tools.only` apply first. This happens once: when the
session is built, or, when it did not wait for its tool servers, when they have
answered, together with the servers' own names in `tools.preload`. A server that
connects later, or changes its guidance, loads nothing. With `full`
disclosure there is nothing to load, and without its guidance a server loads
nothing.

## Sub-agents

A `task` sub-agent is a new process with its own session: it starts with the
core tools and what the guidance of its own MCP servers names. It does not
inherit the parent's loaded tools - the parent's history is not in the child's
prefix either, so there is nothing to keep warm, and a child that needs a tool loads it. It does not inherit
`tools.preload` either (the parent passes `--no-preload`): a child cannot
recurse and has no `plan_tasks`. It reads
`tools.disclosure.mode` from the configuration file; the `--tool-disclosure`
flag applies to the process it was given to.

## Registry metadata

Every tool states a `summary` (`Tool::summary`, at most 100 characters); a test
fails for any registered tool whose summary is empty, longer, or spans lines. A
tool without one falls back to the first sentence of its description, and an
MCP tool is summarised from its server's description the same way.

`ToolDescriptor` is what the index and `search` work with: name, summary, the
tool's `ToolCapability`, whether it is an MCP tool and, for search only, the
description (first 2,000 characters) and the descriptions of the schema's
top-level parameters. Nothing is declared beside the tool, so it cannot drift:
the risk class is the capability the kernel gates the tool under, and the
category is that capability's label.

## Search

`ToolRanker` ranks descriptors against a query; `Bm25Ranker` is the default. It
is a pure function: the same query over the same tools answers identically in
every run, whatever order the tools were registered in (ties are ordered by
name). It calls no model and never loads or runs a tool; it only orders
descriptors. `rank` is async so that a ranker backed by a model fits behind the
same trait: with `decision.features.tool_routing` a decision model breaks BM25's
ties (see [decisions](decisions.md#tool-search-re-ranking)), and in every other
case the result is BM25's, exactly. The nearest-name suggestion for a
misspelled `load` is always BM25.

What is indexed, per tool, with the weight of a term found there
(`FieldWeights`):

| field | weight | comes from |
|---|---:|---|
| name | 2.0 | `readFile`, `read_file` and `read-file` all give `read`, `file` |
| summary | 1.0 | the line the index shows |
| category | 1.0 | the capability label, or `mcp` |
| description | 0.4 | the description |
| parameter descriptions | 0.2 | the `description` of each top-level property of the tool's schema |

Terms are lowercased, split at word boundaries and at lower-to-upper case
changes, stripped of plural and verb endings (`searches`, `searching`), a doubled
final consonant is reduced (`cancelling` meets `cancel`) and common words are
dropped. Scores are BM25 with `k1` 5.0 and `b` 0.9 over the weighted term
counts. Two further steps use the catalog being searched, not a list of words:

- **Ending alignment.** A query term no tool uses is replaced by the same word
  with an `e` added or removed if the tools use that: `deleting` finds `delete`
  without merging two unrelated words that differ by an `e`.
- **Widening.** A query term held by at least two tools, and by at most half of
  all of them, is added to with the terms held by at least 90% of the tools that
  hold it (at most eight, each counting up to as much as a query term, in
  proportion to that share). A tool described as "also known as a package"
  beside `parcel` makes `package` mean `parcel` in that catalog and no other.

A tool asked for by its own name, whole or in quotes or backticks, goes above
every other match. A name that is nearly the query, spelled with a letter wrong,
gets a bonus in proportion to the Dice coefficient of the character trigrams of
the two (at least 0.6, four times the best BM25 score at 1.0), so a misspelled
name finds its tool first. The ranker builds its index from the candidates each
time it is asked; `Bm25Ranker::prepare` indexes once for many queries.

### What a search shows

`search` returns the 8 best matches with their summaries, `Load the ones you
need with action=load and their names.`, and after it one line, `Also related
(names only): a, b, ...`, with the next 8 names, so that a near miss is one
`load` away and not another search. A name that is not a tool gets the nearest
tool's name from the same ranker.

### Search quality

Search is the safety property of deferral: a tool the model cannot find is a
failed task. `crates/tool-registry/tests/it/search_quality.rs` measures it on
generated catalogs of 40 to 288 overlapping tools, with four query kinds:
**exact** (the words of the tool's name), **paraphrased** (synonyms of them),
**indirect** (the tool's domain described without being named) and
**misspelled** (the tool's name with a letter wrong). The metrics are shortlist
recall (the tool is within the first 8 results, what `search` shows), top-1 and
mean reciprocal rank.

The corpus is seeded and deterministic and split in two so that tuning never
sees what is reported: the **tuning** split is the only data a ranking
parameter or text normalisation may be fitted on (`tests/search_tuning.rs`, an
opt-in release test); the **validation** split shares no catalog seed, no
domain, object or verb, and no query template family with it, so its numbers say
how search does on tools and phrasings it was not shaped by. What the generator
assumes is stated in `tests/quality/corpus.rs`; a query none of whose words
occurs in the catalog's text cannot be answered by any lexical ranker, so the
numbers compare rankers and do not predict a given catalog.

```
cargo test -p sven-tool-registry --test it -- search_quality::                       # pins the held-out recall floor
cargo test -p sven-tool-registry --test it -- search_quality:: --ignored --nocapture   # larger sweep, result sizes, ambiguity
cargo test --release -p sven-tool-registry --test it -- search_tuning:: --ignored --nocapture
```

The `tool_selection` suite of the
[ablation benchmark](../contributing/ablation-benchmarks.md) runs the same
searches through the scripted model against a catalog of overlapping MCP tools,
and reads what `search` shows.

## Measurements

`make benchmark/ledger DISCLOSURE=full|deferred` replays fixed scenarios against
the mock provider and writes the token ledger of each: in `deferred` the
`schema:` lines of the non-core tools disappear, the `tools` tool appears,
its description carrying the index. A load costs one extra
request that carries the whole prefix again, and the loaded definition rides
along on every later request, so a session that needs one rarely-used tool pays
more than `full` for a short run, and a long one that uses core tools only pays
less. The end-to-end suite runs in both modes (`make test/e2e/basic` and
`make test/e2e/basic/deferred`).
