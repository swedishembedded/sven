<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# memory

Scope: Agent memory: the `sven-memory-api` contract, the `sven-memory-sqlite` adapter, the `semantic_memory` tool, and what an embedding application needs to learn from which memory units and skills were in play.

## Status

Built and described in `docs/concepts/memory.md`: the `sven-memory-api`
contract and its conformance suite, `sven-memory-sqlite` (FTS5 BM25, optional
vectors), the `semantic_memory` tool, hybrid retrieval with reciprocal rank
fusion, the `Embedder` seam (a local fixed model and an OpenAI-compatible
one), `sven-sources` (segmentation, explicit reanchoring, redaction), stable
repository and worktree identity, a scoped store per agent
(`Agent::with_memory`), annotations through the tool (`annotate`,
`annotations`), frozen scopes for an evaluation
(`MemoryScope::frozen`), each loaded skill's revision in the trajectory
(`extra.sven.skill`, `docs/reference/sdk.md`), and retrieval quality measured with a served
embedding model. Sven owns the memory semantics; hosts implement storage
behind the same traits and decide policy.

## Needs a GPU run or hardware

- Embed in parallel batches and offer the query instruction, then re-measure
  retrieval quality with a served embedding model.

## Not started (outside this release)

- A model override per agent.
- **CL-S1** Unit evidence and lifecycle: append-only evidence revisions
  (outcome, verdict strength, trajectory id, environment fingerprint, state
  candidate/provisional/active/stale/retired, use and withhold counters),
  state changed only by the host with an expected revision, active refused for
  an untrusted unit. Conformance cases for each.
- **CL-S2** Retrieval and withholding recorded in the trajectory (unit ids,
  revisions, scores, whether each was put in context or withheld by a
  host-seeded hook).
- **CL-S3** Skills with origin and a lifecycle: `skill propose` writes a
  candidate package with its origin, outside default discovery, which the
  host activates or retires.
- **CL-S3b** Skill origin and trust: `SkillInfo` keeps where a skill was
  found (system, home, project, a directory above the project, served,
  proposed) and the origin is added to `extra.sven.skill`; an embedding host
  chooses which origins are listed and loadable (`discover_skills_anchored`
  only chooses roots today); a skill's declared needs only narrow what the
  session already may do. Acceptance: a host that allows only system and
  project skills lists and loads no home or ancestor-directory skill, and a
  proposed skill (CL-S3) is never loadable until the host activates it.
- **RS-S4** A cap on recalled units and skills injected per turn, with the
  injected tokens per unit and the dropped candidates recorded.
- **RS-S5** A test that an agent run leaves the workspace unchanged apart from
  its own edits (sven writes no summary files on its own), and the docs say so.

Invariants: sven records, hosts decide; the agent's own words never count as
evidence for a state change; untrusted retrieved content stays quoted and
never becomes an active unit.
