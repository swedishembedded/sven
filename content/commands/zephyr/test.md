---
description: Run a Zephyr project's tests and report what ran
translations:
  sv:
    description: "Kör testerna i ett Zephyr-projekt och rapportera vad som kördes"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: ["zephyr/test"]
    agents: [zephyr-engineer]
  needs:
    effects: [read_file, execute_shell]
---

Run the Zephyr project's tests. Use the `zephyr/test` skill. Report discovered, skipped, built-only and executed tests separately. Zero executed is not a pass.
