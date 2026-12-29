---
name: zephyr/test
description: Run Twister and report what ran, what was skipped and what passed. Use it to test a Zephyr project on native_sim, an emulator or a board.
translations:
  sv:
    description: "Kör Twister och rapportera vad som kördes, vad som hoppades över och vad som blev godkänt. Använd det för att testa ett Zephyr-projekt på native_sim, en emulator eller ett kort."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file, execute_shell]
    bins: [west]
---

# Zephyr: test

1. Use the project's own test target when it has one (for example `make
   test/twister`).
2. Report four numbers separately: discovered, skipped, built only, executed.
3. Zero executed tests is not a pass. Say so.
4. For each failure, give the test name, the platform and the first error
   line from its log.
5. Keep native_sim, emulator and hardware results apart.
