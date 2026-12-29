---
name: zephyr/simulate
description: Run a Zephyr build in the vemu emulator and record the result as simulation evidence. Use it when a person asks to boot or test firmware without hardware.
translations:
  sv:
    description: "Kör ett Zephyr-bygge i emulatorn vemu och spara resultatet som belägg från simuleringen. Använd det när en person ber dig starta eller testa firmware utan hårdvara."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file, execute_shell]
    bins: [vemu]
---

# Zephyr: simulate

1. Use the project's own simulation target when it has one.
2. Record the vemu version, the board model, the image and its digest.
3. Label every result as simulation. It is not evidence about hardware.
4. When the guest does not behave as expected, trace before you guess: use
   vemu's trace options for the device you suspect.
