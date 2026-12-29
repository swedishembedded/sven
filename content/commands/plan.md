---
description: Plan a change as ordered, verifiable steps
translations:
  sv:
    description: "Planera en ändring som ordnade steg som går att verifiera"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: [plan]
    agents: [planner]
  needs:
    effects: [read_file]
---

Plan the change the person describes below. Start the `planner` agent as a subagent in a mode that cannot write. Show its plan. Do not change files until the person accepts the plan.
