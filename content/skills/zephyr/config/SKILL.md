---
name: zephyr/config
description: Explain Kconfig and devicetree precedence and results for each build domain of a Zephyr build. Use it when a setting does not take effect or two settings conflict.
translations:
  sv:
    description: "Förklara företräde och resultat för Kconfig och devicetree i varje byggdomän i ett Zephyr-bygge. Använd det när en inställning inte får effekt eller när två inställningar står i konflikt."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
---

# Zephyr: config

1. Find the build directory and its domains (`domains.yaml` for sysbuild).
2. For each domain, read the generated `zephyr/.config` and
   `zephyr/zephyr.dts`. These show what the build used.
3. List the inputs in order: board defaults, `prj.conf`, extra fragments
   (`EXTRA_CONF_FILE`, `-D` options), sysbuild settings, overlays.
4. Explain which input set the final value. Quote the lines.
5. Mark generated files that are missing. Do not guess their content.
