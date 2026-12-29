---
name: zephyr/device
description: Reach real hardware - flash, erase, debug - only with a device lease and a person's approval. Use it when a person asks to program or debug a board.
translations:
  sv:
    description: "Nå verklig hårdvara (flasha, radera, felsök) bara med ett enhetslån och en persons godkännande. Använd det när en person ber dig programmera eller felsöka ett kort."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file, execute_shell]
---

# Zephyr: device

1. Name the device, the probe and the image. Ask the person to approve this
   exact operation.
2. Do nothing until the person approves. A flash or an erase cannot be
   undone.
3. Have a recovery plan: how to get the board back to a known image.
4. Record the result with the device identity and the image digest.
