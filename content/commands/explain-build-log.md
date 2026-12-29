---
description: Explain a build log or error, anchored in its lines
translations:
  sv:
    description: "Förklara en bygglogg eller ett fel, med hänvisning till raderna i loggen"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: ["zephyr/explain"]
  needs:
    effects: [read_file]
---

Explain the build log or error the person gives below. If it is a Zephyr build, use the `zephyr/explain` skill. Quote the lines that show the cause and give the check that proves the fix.
