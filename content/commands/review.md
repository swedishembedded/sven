---
description: Review a change for defects, with evidence for each
translations:
  sv:
    description: "Granska en ändring efter fel, med belägg för vart och ett"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: [review]
    agents: [reviewer]
  arguments:
    - name: scope
      kind: text
      description: The diff, commit, branch or files to review. Empty means the uncommitted changes.
  needs:
    effects: [read_file]
  outcome: A review report with one entry for each defect
---

Review a change for defects.

Start the `reviewer` agent as a subagent, in a mode that cannot write. Give
it the scope below. If the scope is empty, the scope is the uncommitted
changes of the repository.

When the reviewer finishes, show its report to the person. Do not change
files. Do not fix the defects unless the person asks.
