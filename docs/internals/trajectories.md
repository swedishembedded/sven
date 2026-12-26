# Training-grade trajectories

What a run's ATIF trajectory records so that an application that trains models can
learn from it without re-deriving anything, and so that a run can be checked and,
where the stack allows, reproduced. sven records; applications consume. Nothing here
makes an agent depend on any trainer.

## What a step carries

An agent step is built from the conversation record, never from the compacted view
the model reads (see [Compaction](#compaction-is-marked-never-hidden)). A step usually
covers one model request, and then these are that request's facts. A step that covers
several keeps the step's own figures as the sums of its requests (tokens, cost) and, for
every other row, the first request that reported the fact; each request's own facts are
in `extra.sven.requests` (below), which is authoritative.

| Where | What | Source |
|---|---|---|
| `model_name` | the model identity the server says answered | the response's `model` |
| `metrics.prompt_token_ids` | the prompt as the model read it | server echo (`prompt_token_ids`) |
| `metrics.completion_token_ids` | the sampled tokens, in order | server echo (`token_ids`) |
| `metrics.logprobs` | the log-probability of each sampled token under the distribution it was decoded from | server echo (`logprobs.content[].logprob`) |
| `metrics.extra.sven.seed` | the seed the server reports it used (the requested one when it reports none and the provider honours seeds) | the `seed` of the response's `brain` object, else the request |
| `metrics.extra.sven.sampling_honoured` | the sampling controls the request set that took effect: the provider declares it honours them, or the server echoed the seed asked for | the provider's declaration and the `brain` object |
| `metrics.extra.sven.sampling_unhonoured` | controls the request set that the provider does not declare, sent only because `model.sampling_best_effort` allows it | the same |
| `metrics.extra.sven.adapter` | `{id, digest}` of the adapter that answered | `adapter` of the `brain` object |
| `metrics.extra.sven.base_digest` | `sha256:` of the base checkpoint | `base_digest` of the `brain` object |
| `metrics.extra.sven.backend`, `engine` | the compute backend and engine build that decoded | `backend`, `engine` of the `brain` object |
| `metrics.extra.sven.policy_version` | the version of the policy that decoded, when the server refits one while it serves | `adapter.version` (or `policy_version`) of the `brain` object |
| `metrics.extra.sven.policy_lineage` | which weights that version is, for a version a training run published: `{run, epoch, update, base_digest, adapter_digest}` (the run, the job of it, the optimiser update, the base and the adapter file); the same on every server that serves the file, unlike the version. Kept only whole | `adapter.lineage` of the `brain` object |
| `metrics.extra.sven.tokenizer_digest`, `chat_template_digest` | `sha256:` of the tokenizer and the chat template that made the prompt ids | the same |
| `metrics.extra.sven.logprob_kind`, `logprob_temperature` | `policy` (whole-vocabulary distribution) or `sampler` (after temperature, top-k, top-p), and the temperature the log-probabilities were scored at | the `policy_trace` object, or `logprob_kind` of the `brain` object |
| `metrics.extra.sven.truncated` | `true` when the response ended at the output-token ceiling | the response's `finish_reason: length` |
| `metrics.extra.sven.time_to_first_token_ms`, `latency_ms` | the wall-clock milliseconds from sending the request to the first thinking, text or tool-call content of its response, and to its end; measurements, not facts of the decode | the turn's own clock |
| `metrics.extra.sven.requested_model` | the model the request asked for, as its provider names it; it changes on the first request after the session's model changed (a `/model` switch, a harness task with another role), while `model_name` is the model that answered | the provider the turn sent the request to |
| `metrics.extra.sven.requests` | one entry per request, when the step covers more than one: `model`, `prompt_tokens`, `completion_tokens`, `cost_usd` (what the provider charged for that request, when it says), `prompt_token_ids`, `completion_token_ids`, `logprobs`, and every identity and decoding row above that the request's own response reported (`seed`, `decoding`, `sampling_honoured`, `sampling_unhonoured`, `adapter`, `base_digest`, `backend`, `engine`, `policy_version`, `policy_lineage`, `tokenizer_digest`, `chat_template_digest`, `logprob_kind`, `logprob_temperature`, `truncated`, `time_to_first_token_ms`, `latency_ms`, `requested_model`, and the served-prompt rows below), each in the form of its step row | the same |
| `metrics.extra.sven.prompt_sha256` | the digest of the prompt the request was served ([below](#the-prompt-each-request-was-served)) | the turn, from the messages and tools it sent |
| `metrics.extra.sven.system_prompt`, `tool_digests`, `tool_definitions` | the texts of the request's system messages and the digests of its tool definitions in request order, each only where it differs from the thread's previous request (the first request, a rewritten system prompt or tool list), and the definitions of tools sent for the first time | the same |
| `metrics.extra.sven.support_cap`, `generation_sampler_log_probs`, `generation_support_offsets`, `generation_support_ids` | with `RunOptions::sampler_support(N)` / `--sampler-support N`: the most ids asked per position, and for each generated token its log-probability under the distribution the sampler drew it from and that distribution's support (the survivors of the top-k / top-p / min-p cut, best first): position `i`'s support is `generation_support_ids[offsets[i]..offsets[i + 1]]`, an empty range where the sampler cut nothing (the whole row); concatenated over a step's requests like `logprobs` (the offsets continued); present on a `requests[]` entry beside its `logprobs` | brain's `policy_trace` with `support` |
| `metrics.extra.sven.generation_top_ids`, `generation_top_log_probs` | with `RunOptions::top_logprobs(K)` / `--top-logprobs K`: for each generated token, the K most probable ids at its position (most probable first) and their log-probabilities under the same distribution as `logprobs`; parallel to `completion_token_ids`, concatenated over a step's requests like `logprobs`; present on a `requests[]` entry beside its `logprobs` | brain's `policy_trace` `generation_top_ids`, `generation_top_log_probs` |
| `final_metrics.extra.sven.policy_version_span` | `[oldest, newest]` policy version over every request of the run (a trainer reads staleness from it); absent when no request reported a version or a version is not a whole number | `policy_version` of every request |

Two non-standard members of the response frames come from a
[brain](https://swedishembedded.com/docs/brain) server. The `brain` object names what decoded
(`seed`, `adapter {id, digest, version}`, `base_digest`, `backend`, `engine`); the adapter's
`version` is read as the policy version. When a run asks for the capture, a request to a brain
server carries `policy_trace: true` and nothing else of the capture, and the terminal chunk answers
with a `policy_trace` object: `prompt_token_ids`, `generation_token_ids` (the stop token included),
`generation_log_probs` (`log softmax(logits / log_prob_temperature)` over the whole vocabulary,
scored by the serving model) and `log_prob_temperature`. With a top list wanted the request carries
`policy_trace: {"top_log_probs": K}` (over D-Bus `policy_trace` and `policy_trace_top_log_probs`) and the
trace adds `generation_top_ids` and `generation_top_log_probs`, one row of K per generated token; a reply
that lacks them, or whose rows do not cover every generated token, fails the turn, and a provider other than
brain refuses the request. With a support wanted the request carries `policy_trace: {"support": N}` (beside
`top_log_probs` when both are asked; over D-Bus `policy_trace_support`) and the trace adds `support_cap`,
`generation_sampler_log_probs`, `generation_support_offsets` and `generation_support_ids`; a reply with some of
them, none of them, offsets that do not frame the ids, a support above the cap or one that does not hold its drawn
token fails the turn, and a provider other than brain refuses the request. Those are recorded as the policy's own
log-probabilities (`logprob_kind` `policy`, with the temperature they were scored at). The D-Bus provider asks for and reads the same capture, and a contract test serves one reply over each
transport and compares the per-request record field by field. Any other
OpenAI-compatible server is asked for `logprobs` and `return_token_ids`, and the sampled ids and
`logprobs.content[]` are read as the sampler's.

A step covers more than one request when a tool call and the answer after its result
share a step: the step's own `prompt_token_ids` are then the first request's and the
sampled ids of all of them run together, and a fact reported by the second request alone
(the policy version of an adapter refit between them) would be hidden by the first's, so
`extra.sven.requests` is the authority for per-request training data and identity. Every field is absent when the server does not report it;
none is guessed. Sampling that was asked for goes on every request: `RunOptions::sampling`
(temperature, top-p, top-k, seed) and `RunOptions::want_logprobs` for the SDK, and
`--temperature`, `--top-p`, `--top-k`, `--seed` and `--logprobs` for a headless run, the
same for every child the run starts.

## What an observation result carries

An observation result's `content` is the tool message the model was shown: the tool's
output truncated to the history's cap (`agent.tool_result_token_cap`) and a failure framed
as `error: ...`, exactly as the next request carried it. Where the tool's own output differs
from that, it is kept beside it in `extra.sven.raw_output`. In a trajectory made from a
conversation's journal that is everything a command wrote, also in the background
([the journal](journal.md#the-whole-output-of-a-command)). A call that failed carries
`extra.is_error: true`: the tool reported a failure, the watchdog aborted it, or the call
was answered without running (refused by the gate, not approved, stopped by the run's end).
A result without the mark did not fail. The SDK (`Agent::trajectory`, a harness run's
trajectory and its children), the headless runner and the terminal's saved sessions record
both. The executor tells every surface what the model was shown of a result
(`SessionEvent::ResultShown`, just before the call's `ToolCallFinished`, which carries the
tool's own output for people), so a step the headless runner streams while the turn runs
already holds it; the terminal keeps it for the session it saves while its chat shows the
tool's output. A `task` sub-agent's steps embedded in a headless trajectory are folded from
the updates it streams over ACP: its `sven acp serve` sends, just before each call finishes, a
`tool_call_update` whose `_meta` `sven.result_shown` holds `{is_error, shown, raw}`, so its observations
are what its model was shown, with the tool's own output in `raw_output` where it differs. A child
of an earlier release sends none, and its observations are the tool's own output. A continuation that runs the loaded trajectory's calls again (`--rerun-toolcalls`) rewrites both marks from the new
result. `validate_trajectory` refuses an `is_error` that is not a boolean and a
`raw_output` that is not a string.

What each tool call cost in time is on the step that made it: `extra.sven.timing` holds the
wall-clock milliseconds of each call's execution (see the SDK reference, "Tool durations"). A
call that never ran has no entry.

The log-probability is the sampler's: the temperature-scaled, top-k and top-p truncated
softmax a token was drawn from, and `0.0` under greedy decoding. It is not the untruncated
model distribution; a consumer that needs that scores the tokens with a forward pass.

## The session's working directory

Every session the terminal and the headless runner save, and every trajectory the SDK exports
(`Agent::trajectory`, a harness run's), carries `extra.sven.working_directory`: the directory
its tools were rooted in, as an absolute path. For the SDK that is the run's workspace
(`HarnessRun::in_workspace`) or the engine's project root, else the process's working
directory; the terminal and the headless runner record the process's working directory. An
application that learns from many sessions keeps one project on one side of its evaluation
by it. A session saved before the field existed reads back without it
(`sven_session_store::working_directory`).

What the directory held is `extra.sven.workspace_revision`: `{"head": "<commit id>", "dirty":
<bool>}`, the commit its repository's HEAD named when the session started and whether the
working tree differed from it (any change `git status` reports, untracked files included), so
two sessions in one directory at different revisions are told apart; a `dirty` revision is not
identified by its head alone. It is read from a bounded source, two git commands each with a
timeout and a cap on what is read (`sven_workspace::workspace_revision`), never by hashing the
tree, and taken once: by the SDK at an agent's first run (kept in its saved state), by the
terminal when a session is created, by the headless runner when it starts (a continued trace
keeps the one it loaded). A directory outside a git repository, a repository without a commit
or a git that does not answer records none; nothing is guessed. A harness run reads it when `execute` starts, before a task acts (a resumed run reads what
its directory holds then), and a `task` sub-agent's session in a headless trajectory reads it when the
parent is told the sub-agent started, from the directory the sub-agent works in (also recorded as its
`working_directory`; a worktree-isolated child names its worktree). Children a harness run starts share
the run's directory and record neither.

## The prompt each request was served

Every request records the digest of the prompt it was served (`prompt_sha256`), and the
trajectory holds what rebuilds that prompt: within a segment a request's history is the
previous request's followed by every message filed since (the users' words, the runtime's
notices, the replies with their reasoning and the server's `sampled` record, and the results as
the model was shown them); the system texts and tool digests are recorded where they change.
A request that does not extend the one before is a `System` step (`extra.sven.segment`,
`rewritten`: `system`, `tools` or `history`). When the history is what did not extend, the step
also holds how many leading messages of the previous request's history were kept (`kept`), the
digest of the span after them (`replaced_sha256`) and the history that followed them instead
(`replacement`: the compaction notes, a recap or what a trim kept, and every message after it).
A compaction is its own step where it fired (`extra.context_management`); the rewrite of the
next request holds its notes.

The digests are SHA-256 in lowercase hexadecimal over a provider-neutral form of each message
(`sven_vocab::served_prompt`, pinned by its tests): a message is digested as its JSON
(`{"role":"user","text":...}`, `{"role":"assistant","text":...}`,
`{"role":"call","id":...,"name":...,"arguments":...}` with the argument text exactly as written,
`{"role":"result","call_id":...,"text":...}`, a reply's first message adding `reasoning` and
`sampled`); the system part as the JSON array of its texts; the tools as each definition's digest
followed by a newline; the prompt as `system:<system>\ntools:<tools>\n` followed by each history
message's digest and a newline. `sven_session_store::served_prompt::rebuild_served_prompts`
rebuilds every request's prompt from a trajectory and compares it with the recorded digest
(`crates/sdk/tests/it/served_prompt.rs` does so across a compaction).

`atif::validate_trajectory_strict` is the opt-in check that a trajectory can be rebuilt: every
request has `prompt_sha256`, the first request and the first after a `system` or `tools` rewrite
name the system texts or tools, and every history rewrite has `kept`, `replaced_sha256` and
`replacement`. `validate_trajectory` is unchanged, so a trajectory written before this was
recorded stays valid; only the strict check refuses it.

What does not rebuild: an image or a sound is digested by its data, which a trajectory does not
hold, so a request that carried one does not rebuild; and an agent whose events were lost has its
record replaced by the kernel's thread, which drops the rewrites of that run. A harness run's
conversations and children keep their rewrites in the conversation store beside its compactions
(`ThreadStore::record_rewrite`, written when the request is built), so their prompts rebuild too.

## Every run of an agent keeps its metrics

An `Agent` driven through several runs keeps every request on the step it produced, whatever
ended a run. Requests are placed by where their response ended in the record, so the record
must hold exactly the messages the run observed. Two things keep it so:

- Every result in the kernel's thread is observed. A call the machine answers itself (refused
  by the gate, not approved by a person, not loaded, garbled arguments) gets its result from
  the turn executor, which emits a `ToolCallFinished` (`is_error: true`) for it; a history
  folded from observations otherwise holds one message fewer than the thread.
- A run stopped from outside (cancel, deadline, output budget) answers the calls it left
  without a result, in its own history and record, with `The call was not run: <reason>.`
  The record then reads in the order things happened, and the next run's thread starts valid.

If observations are lost anyway (a lagging subscriber), only the stopped run's own part of the
record is replaced by the thread, and its requests keep their steps up to the first message
where record and thread part ways; earlier runs are untouched. Only a compaction in a run that
also lost events replaces the whole record and takes every request off its step.

## Capture, evaluation, reward and the training record are four things

- **Capture** is the trajectory: what was said and done, and how it was decoded.
- **Evaluation** is a verifier's verdict on the work. It is produced outside the agent and
  is not in the capture.
- **Reward** is derived from a verdict. `SessionOutcome` returns `Unknown` for a claimed
  success that no verifier backs, and a trajectory without `final_metrics.extra.reward`
  means the outcome is unknown, never "good".
- **The training record** is a consumer's projection of capture plus verdict. An application
  decides what it admits; a trajectory that marks itself incomplete or compacted is not
  something a projection of whole conversations can use.
- **Permission** to use a record travels with it. A harness run whose host knew what the
  party it worked for allowed carries it in the root `extra.sven.usage_record`:
  `{"training": true|false, "terms": "<the host's reference for the terms>"}`, written from
  what the host gave the run when it executed (`HarnessRun::with_usage_record`). A trajectory without one grants nothing: an
  application that trains models admits it only where `training` is `true`.

## Compaction is marked, never hidden

A context compaction shrinks what the model reads next, not what happened. The agent keeps
an append-only record of every message beside the history the model reads, and the export is
built from the record: every step stays, and the compaction is a `System` step with
`extra.context_management` where it fired. A child run's store keeps the same transcript. A
consumer that trains on whole conversations excludes a trajectory that holds a compaction
marker, because what the agent saw after it is not the steps before it.

## Crash-robust capture: the journal

`Agent::journal_to(path, policy, limits)` appends the trajectory to a new file as it is
produced, one record per line ([`atif::persist`](../../crates/atif/src/persist/journal.rs)):
a header, one record per settled step, and an end record written only by
`Agent::close_journal`. A step is written once it can no longer grow; a run parked on a
question holds its last step back. The writer hands each record to the kernel in one write,
so a killed process leaves every record that finished, and the `FlushPolicy` (every record,
every n records, or on close) says how much a power loss may take. The record size and file
size are bounded; a bound that is hit, or a write that fails, stops the journal, raises a
warning and is reported by `journal_error` and `close_journal`; it never fails the run.

`read_journal` returns the trajectory with `extra.capture_status` set to `complete` or
`incomplete`, tolerates a record cut short at the end (counted in `torn_tail_bytes`) and
refuses damage before the last record. A journal without its end record was never finished
and its trajectory says so; a consumer that admits only finished runs refuses it by reading
that field. The kill test (`crates/sdk/tests/it/journal_kill.rs`) runs a real second process,
SIGKILLs it inside a model request and reads the journal back.

## Children

A harness run's parent trajectory embeds every finished child as a trajectory in
`subagent_trajectories` (each with a `trajectory_id`) and lists them in
`extra.harness.children`. A child's trajectory is built from the store it ran in:
every message, the tool calls with their results, each request's account including its
seed and token ids, and its compactions. Calls the permission gate refused are answered in
the transcript like any other. Nested children are listed flat, each with its descriptor
(harness, entry, depth).

## Reproducibility

- With a scripted mock provider a run is exactly reproducible: the same scripts, tools and
  sampling give the same event stream and the same trajectory (`crates/sdk/tests/it/reproduce.rs`),
  and a trajectory alone holds what is needed to rebuild the model's side of the stream.
  The measurements of a run, its timestamps, each tool call's `duration_ms` and each request's
  `time_to_first_token_ms` and `latency_ms`, differ from run to run and are the only fields that do.
- The seed recorded is the one the server reports it used, also for a request that
  carried none (the server draws one and echoes it); only a server that reports none
  leaves the step with the requested seed, and only when the provider honours seeds.
  "Seeded" means `seed` is in `sampling_honoured`, not that one was sent.
- Whether a decode repeats for the same seed is a property of the server, not of sven.
  The trajectory therefore records what lets a difference be explained rather than
  prevented: the seed, the sampled token ids and their log-probabilities, the answering
  model, the base checkpoint and adapter digests, the backend and the engine build, each
  when the server reports it.
- A continuation that runs the loaded trajectory's calls again (`--rerun-toolcalls`) can be
  given a result for some of them instead (`--pinned-results`, see the
  [CLI reference](../reference/cli.md#headless-output)): such a call is not run, and its
  observation result carries `extra.sven.pinned: true`, so a supplied result (an injected
  fault, say) is told apart from one the call produced. An executed result never carries
  the mark.
