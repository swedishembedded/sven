---
description: Build a Zephyr application for a board and record the result
translations:
  sv:
    description: "Bygg en Zephyr-applikation för ett kort och spara resultatet"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: ["zephyr/build"]
    agents: [zephyr-engineer]
  needs:
    effects: [read_file, execute_shell]
---

Build the Zephyr application the person names, for the board they name. Use the `zephyr/build` skill, or start the `zephyr-engineer` agent for a larger task. Record the command, the toolchain, the status and the artifact digests.
