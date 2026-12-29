---
name: zephyr
description: Procedures for Zephyr RTOS projects - read a west workspace, explain configuration and build logs, build, test, simulate and reach hardware safely. Use it for any question about a Zephyr application, board, Kconfig, devicetree, sysbuild or Twister.
translations:
  sv:
    description: "Arbetssätt för Zephyr RTOS-projekt: läs en west-arbetsyta, förklara konfiguration och byggloggar, bygg, testa, simulera och nå hårdvara på ett säkert sätt. Använd det för alla frågor om en Zephyr-applikation, ett kort, Kconfig, devicetree, sysbuild eller Twister."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
  outcome: An answer about a Zephyr project, with the file, artifact or test that shows each conclusion
---

# Zephyr

Each part below is a skill of its own. Load the part you need:

| Part | Use it to | Needs |
|---|---|---|
| `zephyr/explain` | explain a build log or an error | the log |
| `zephyr/workspace` | read the manifest, the modules and their revisions | the checkout |
| `zephyr/config` | explain Kconfig and devicetree results per build domain | the checkout, a build directory |
| `zephyr/build` | build an application for a board | a shell, `west`, a toolchain |
| `zephyr/test` | run Twister and read its results | a shell, `west`, a toolchain |
| `zephyr/simulate` | run a build in the vemu emulator | `vemu` |
| `zephyr/device` | flash, erase or debug hardware | a device and a person's approval |

## Rules for every part

1. Identify the application, the board target, the manifest revision and the
   build domain before you conclude anything.
2. Separate the configuration that was requested from the configuration that
   the build used. The generated `.config` and `zephyr.dts` show what was used.
3. Link each conclusion to a file, a generated artifact or a test.
4. Use the project's own make targets and scripts before generic `west`
   commands.
5. Check versions in the project's pinned manifest, not in comments.
6. Stop at any hardware step that has no explicit approval from a person.

Sources read for facts: the Zephyr Project documentation
(docs.zephyrproject.org, "west build, flash and debug", "Twister"). The text
here is our own.
