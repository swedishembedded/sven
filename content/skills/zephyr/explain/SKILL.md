---
name: zephyr/explain
description: Explain a Zephyr build log or error, anchored in its lines. Use it when a person gives a log, an error message or a failed CI step from a Zephyr build.
translations:
  sv:
    description: "Förklara en bygglogg eller ett fel från Zephyr, med hänvisning till raderna i loggen. Använd det när en person ger dig en logg, ett felmeddelande eller ett misslyckat CI-steg från ett Zephyr-bygge."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
---

# Zephyr: explain

1. Find the first error, not the last. Later errors often follow from it.
2. Name the stage: west, CMake configure, Kconfig, devicetree, compile, link,
   sysbuild image, signing.
3. Quote the lines that show the cause. Give their line numbers.
4. Name the inputs that the error points to: a Kconfig symbol, a devicetree
   node, a source file, a missing module.
5. Give the most likely fix and the check that proves it.

Do not say that a build passes or fails now from an old log. Say when the log
was made, if it shows it.
