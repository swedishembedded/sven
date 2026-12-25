<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

Swedish Embedded AB implements accountable human decisions inside automated
agent workflows for its clients. If your team needs expertise in routing
approvals to the right people then you can procure our services by sending an
email to info@swedishembedded.com.
-->

# ADR 0010: A person gate names the role that decides

## Status

Accepted. Amends [ADR 0009](0009-loop-language-extensions.md) (person gates).
The construct is described in [Harnesses](../reference/harnesses.md).

## Context

A person gate asks a person for a verdict. Some decisions belong to a kind of
person (a release manager, a legal counsel), not to whoever is looking at the
run. A host that shows the question to several people needs to know which of
them may answer, and the document that defines the loop is the place that
knows.

## Decision

A person gate takes an optional `role`:

```yaml
gates:
  release:
    person:
      instructions: "Ship {{ tasks.draft.output }}?"
      evidence: [notes.md]
      role: release-manager
```

- `role` is an identifier: a lowercase letter, then up to 63 lowercase
  letters, digits, `.`, `_` or `-`. Anything else is refused by the compiler
  and the document schema.
- The compiler carries it on the `person` step, and the run records it in
  the `PersonAsked` trace record and in the `person_asked` harness event
  (`role`, omitted when the gate names none), which the journal stores with
  the other run progress. `PersonAnswered` still records who answered (`by`).
- The engine does not enforce it. A role names who should decide, not who
  may: the engine has no notion of people or membership, and an answer that
  arrives through the steering channel settles the gate as before. Routing
  the question to holders of the role and refusing an answer from anyone else
  is the host's job, where identities exist.
- Naming individual deciders is not added: a host maps a role to people, and a
  document that lists people would break when they change.

## Consequences

- A document without `role` compiles to the same plan, with the same digest,
  and its events are unchanged; an event stored before this record reads as
  naming no role.
- A host that builds `PersonAsked` events by hand adds the new field;
  hosts that read them are unaffected.
