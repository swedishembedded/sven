# Semantic Memory

Sven's semantic memory stores facts, notes, decisions and any information worth
remembering across sessions. It uses SQLite with FTS5 full-text search
(BM25 ranking), making it fast and fully local - no external vector database
needed. By default search is lexical: it matches words, not meaning. Given an
embedder (see [Search by meaning](#search-by-meaning)) it is hybrid: the word
ranking and the vector ranking are fused, inside the caller's scope.

## How It Works

```
User: "Remember that the firmware build needs arm-none-eabi-gcc 13 or newer."
Agent: semantic_memory.remember({ content: "...", entity: "firmware build", source: "user" })
       → Stored with ID n-3f9a1c0e5b7d2a46

User: "What do we know about the firmware build?"
Agent: semantic_memory.recall({ query: "firmware build toolchain" })
       → Returns memories whose words match, ranked by BM25
```

## Two memory tools

A session offers two tools that keep things across sessions:

- `semantic_memory` stores notes in a SQLite store and searches them by words
  (and, with an embedder, by meaning). It is the subject of this page.
- `memory` is a plain key-value store plus read access to the project
  [knowledge base](knowledge-base.md). It is described under
  [The `memory` tool](#the-memory-tool).

## semantic_memory tool

| Action | Description |
|--------|-------------|
| `remember` | Store a fact, note, or observation |
| `recall` | Full-text search for matching memories |
| `forget` | Delete a specific memory by ID |
| `list` | List stored memories, newest first (with optional tag filter) |
| `get` | Retrieve a specific memory by ID |
| `annotate` | Append a note, correction, claim proposal, challenge or link to a memory's annotation log, with evidence quoted verbatim from it |
| `annotations` | Read a memory's annotation log, oldest first, each annotation quoted as untrusted |

IDs are opaque text. The tool hands one out when it remembers and expects it
back unchanged in `forget`, `get`, `annotate` and `annotations`. `recall` returns at most `limit` results
(default 10) and `list` at most 20 unless `limit` says otherwise.

`remember`, `forget` and `annotate` count as writes and `recall`, `list`, `get` and `annotations` as reads
for the permission gate, so a read-only mode can search memory but not change
it. The tool needs no approval of its own. The annotation log is append-only: the
store records what an agent proposes and the evidence behind it and never
decides what is true; admitting a claim is the host's policy.

### remember

```json
{
  "action": "remember",
  "content": "Alice Johnson, VP Sales at Acme Corp. Prefers afternoon calls. Direct: +1-206-555-1234.",
  "entity": "Alice Johnson",
  "source": "email",
  "tags": ["contact", "acme-corp", "sales"]
}
```

### recall

```json
{
  "action": "recall",
  "query": "Alice Acme Corp phone number",
  "limit": 5
}
```

### forget

```json
{ "action": "forget", "id": "n-3f9a1c0e5b7d2a46" }
```

### list

```json
{ "action": "list", "tag_filter": "contact" }
```

`tag_filter` matches a tag, or the `entity` a memory was stored with, as a
whole string; `%`, `_` and `*` mean nothing special in it or in a query.

### What the model is told about the text it gets back

A memory is written by the agent, and the agent may have written it after
reading a hostile page. Recall and `list` therefore show it as quoted material
(`UNTRUSTED agent_written content, quoted verbatim ...`), never as a statement
the agent is making. Only text that a person stated, put into the store by a
host, comes back unquoted.

### Reporting

A recall is reported to the run's trajectory: the step that made the call
carries `extra.sven.memory` with the query, the space searched, the index
generation (`lexical` while no embeddings are used) and every returned unit
with its revision, anchor, score and rank. See
[SDK](../reference/sdk.md#trajectories).

## The `memory` tool

`memory` keeps string values under string keys in one JSON file. Its `action`
is one of:

| Action | Parameters | Effect |
|--------|------------|--------|
| `set` | `key`, `value` | store or replace a value |
| `get` | `key` | return the value; an unknown key is an error |
| `delete` | `key` | remove a key; an unknown key is an error |
| `list` | | the keys, sorted, one per line |
| `list_knowledge`, `search_knowledge` | `query` for search | read `.sven/knowledge/` ([Knowledge Base](knowledge-base.md#tools)) |

The file is `memory.json` in the sven directory of the platform config
directory (`~/.config/sven/memory.json` on Linux). `tools.memory.memory_file`
in the configuration file sets another path
([configuration](../reference/configuration.md#toolsmemory)). `set` and `delete` are
writes for the permission gate; the other actions are reads. The tool needs no
approval of its own.

## Storage Location

`~/.config/sven/memory/memory.sqlite`. It is not configurable;
`tools.memory.memory_file` only moves the `memory` tool's JSON file. The location is an input of the
session, not something it looks up: runtime detection
(`RuntimeContext::auto_detect*`, which every CLI, TUI and ACP session goes
through; it needs the default `memory` cargo feature) supplies the user's home as `memory_home`, and a session built without
one - `RuntimeContext::empty()`, or any session of the embedded SDK - opens no
store and is not offered the tool, rather than writing into the current
directory. A test gives the session a temporary directory as `memory_home` and
never touches the real home. An SDK host that wants memory adds
`SemanticMemoryTool` with `Engine::builder().tool(..)`.

A process that keeps many sessions (`sven acp serve`, `sven rc`) opens a
home's store once and every session shares that connection
(`RuntimeContext::memory_stores`, which sessions built on clones of one context
share); each session no longer holds a connection, a page cache and two file
descriptors of its own.

The SQLite file uses WAL mode for concurrent access and can be backed up with any standard file backup tool.
The tool reads and writes one space of it, `personal`.

### Notes from the previous store

Versions before the memory contract kept notes in a flat `memories` table of
the same file. The first start of this version moves them into the `personal`
space in one transaction and then drops the table, so an interrupted start
leaves the old rows where they were and a repeated start moves nothing. Notes
an agent wrote come across as untrusted material, as above. A note that was
confined to one session goes to a space of its own that the tool does not
read. Embeddings were never computed and are not carried over. A row the
contract cannot hold (more tags than a source may carry) stays in the old
table and is logged. A sven that predates the move recreates an empty
`memories` table and writes there; the next start of this version moves
those notes too.

## The memory contract

Two crates define what a memory store is, apart from the tool above:

- `sven-memory-api` is the contract: scoped sources and units under opaque string
  ids, an `AccessContext` that the host builds and memory never widens, an
  append-only annotation log with expected-revision checks, embedding
  specs and index generations, and the `MemoryStore` trait. It has no storage.
  Its `conformance` feature carries a suite that every implementation must pass;
  a host that stores memory in its own database runs the same suite with
  `memory_conformance_tests!`.
- `sven-memory-sqlite` is the SQLite implementation. The caller's spaces are
  conditions of the query, so a result limit counts only what the caller may
  see; stored text is matched as words, never as a pattern; a damaged row fails
  the query instead of disappearing from it; the schema is versioned in
  `user_version` and migrated on open; and without a home directory it refuses
  to open rather than writing into the current directory.

The `semantic_memory` tool (crate `sven-memory`) runs on `MemoryStore`: it
holds an `AccessContext` and one space, and knows nothing of SQLite. The CLI
opens `sven-memory-sqlite` for it.

## Search by meaning

A retrieval request may carry the query as a vector of an active index
generation (`RetrievalRequest::with_embedding`). The store ranks the units of the
caller's spaces that have a vector under that generation by cosine similarity,
ranks the lexical hits as before, and fuses the two by reciprocal rank
(`sven_sources::reciprocal_rank_fusion`, k = 60); ties fall to the unit id, so the
order is the same every time. A vector without its generation, of the wrong
length or non-finite is refused. Three conformance cases hold every adapter to
this: a unit that shares no word with the query is found by its vector, the
caller's scope applies and the unreadable cannot crowd out the readable, and a
vector must fit its generation.

What computes vectors is the host's choice, behind `sven_memory_api::Embedder`:

- `HashingEmbedder` (crate `sven-memory`) is the local fixed model: words and
  letter trigrams hashed into signed buckets, scaled to unit length. It needs no
  server, gives the same vectors everywhere and sees spelling, not meaning.
- `OpenAiEmbedder` (crate `sven-model-drivers`) calls `/v1/embeddings` of any
  OpenAI-compatible server, `brain serve` with an embedding model among them. A
  different checkpoint behind the same model name is not noticed.

A change of embedder is a new index generation (its id derives from the embedding
spec and the segmenter version), not a migration. `SemanticMemoryTool::with_embedder`
registers the generation; a new one first takes the vectors of the notes the
tool's space already holds (embedded in batches of 32), so notes made before an
embedder was given are found by meaning too. It then activates the generation,
embeds what is remembered and the query that recalls, and the trajectory's memory
record names the generation that answered.

## Segmentation and anchors

`sven-sources` cuts a source into units deterministically (`segment`: text,
markdown with heading paths and whole fenced blocks, code by top-level item), each
a verbatim slice by byte and character range. An anchor is a heading path, an
ordinal and a fingerprint of the text; after an edit `reanchor` answers
`Unambiguous` only for a unique verbatim match, `NeedsReview` for a unit in the
same place with other words or a passage that occurs twice, and `Gone`; it never
guesses. `redact` removes what looks like a credential before text is stored.
`SEGMENTER_VERSION` is part of the identity of an index generation.

## Hosting memory

An embedding application gives each agent its own scoped store:
`agent.with_memory(MemoryScope::new(store, access, "space")).await?`, with
`MemoryScope::with_embedder(..)` to give the scope an embedder. The agent's `semantic_memory` tool then reads and writes
exactly that space under exactly that access, in place of any other memory; two
agents on one engine and one store see only what each was granted.
`sven_workspace::workspace_identity(dir)` names the repository a directory
belongs to (the same for every worktree of it and for clones of one `origin`) and
its checkout, so memory about a codebase can be kept under the repository and not
under the path it was checked out in; it reads only the directory it is given.

## Evidence and state of a unit

Whether a unit helps is measured, not assumed from how often it is repeated.
Every unit has an append-only evidence log and a state its host decides.
Whoever measured a run that used the unit (an evaluation, a verifier, the
learning side) appends evidence with `append_unit_evidence`: the outcome
(`helped`, `hurt`, `neutral`), how strong the verdict is (`verified` by a check
the agent could not influence, `judged` by a person or a model, or only
`observed`), the trajectory it was measured on and a fingerprint of the
environment. That needs `Permission::RecordEvidence`.

The state (`candidate`, `provisional`, `active`, `stale`, `retired`) changes
only through `set_unit_state`, which needs `Permission::Curate`, a permission
a host keeps for itself. Every evidence record and state change moves the
unit's lifecycle revision on, and a state change names the revision its
author read (`unit_lifecycle`), so a decision made before new evidence arrived
is refused with the current revision. `retired` is final. A unit whose source
an agent wrote, or which was imported, becomes `active` only while the newest
verified verdict says it helped; what a person stated needs no verdict.
Deleting a source deletes its units' evidence and state. A frozen snapshot
reads both and refuses to change either.

## Freezing memory for an evaluation

What a retrieval-assisted agent answers depends on what its memory held, so an
evaluation reads a frozen snapshot. `memory_snapshot_id` names the content a
caller can read in some spaces (every source's space, id and content revision,
sorted, and the index generation when one is named): the same memory built twice
has the same name, and an added, changed or removed source changes it.
`FrozenMemory::freeze` pins a store to that name: it reads through, refuses every
write, and refuses to answer once the store it wraps has moved (the name no
longer matches). Every recall through a frozen memory carries the snapshot id in
the trajectory's memory record (`snapshot_id`), so the units an answer was built
from, and the memory they came from, are in the record.

An embedding application gets the same through the SDK:
`MemoryScope::new(store, access, space).frozen().await?` pins the agent's scope,
and `snapshot_id()` names what it was pinned to.
The bundled store is `sven_sdk::memory::SqliteMemory` (feature `sqlite-memory`,
on by default; the minimal SDK leaves it out and takes any `MemoryStore`).

## Measuring retrieval

`cargo run --release -p sven-memory --example retrieval_quality -- --docs docs
--queries crates/memory/examples/retrieval_quality_queries.json` ingests every
markdown file under `--docs` as one source and scores 30 hand-labelled paraphrase
queries by whether a unit of the labelled file is in the top `k`. Adding
`--embed-url`, `--embed-model` (and `--api-key`) also scores a served embedding
model. On sven's own documentation (38 files):

| mode | hit@1 | hit@3 | hit@10 | MRR |
|------|------:|------:|-------:|----:|
| words only (BM25) | 0.47 | 0.57 | 0.80 | 0.545 |
| words + hashing embedder | 0.37 | 0.50 | 0.77 | 0.470 |
| words + Qwen3-Embedding-0.6B (served by brain) | 0.40 | 0.77 | 0.87 | 0.569 |

The hashing embedder is a fixed lexical hash, so it adds no meaning and costs a
little ranking quality here; it exists to make the semantic path testable
without a model, not to improve search. The queries are few and hand-labelled,
so these numbers compare modes on this corpus and are not a benchmark. The served
model finds the right document in the top three far more often (0.77 against 0.57)
but puts it first less often (0.40 against 0.47); passages and queries were embedded
alike, without the model's query instruction. Embedding the 38 documents took about
10 minutes because the client sends one request per batch of units.
