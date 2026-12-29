---
name: zephyr/build
description: Build a Zephyr application for a board and record the result. Use it when a person asks to build, rebuild or reproduce a build.
translations:
  sv:
    description: "Bygg en Zephyr-applikation för ett kort och spara resultatet. Använd det när en person ber dig bygga, bygga om eller återskapa ett bygge."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file, execute_shell]
    bins: [west]
---

# Zephyr: build

1. Check the board name, the application, the toolchain and the west
   version first. Record them.
2. Use the project's own target when it has one (for example `make
   build/prod`). Use `west build -b <board> <app>` only when the project has
   no target.
3. Use a build directory of its own. A stale build directory of another board
   does not count.
4. Record the command, the exit status, the duration and the digests of the
   output artifacts (`zephyr.elf`, `zephyr.hex`, signed images).
5. A failed build is a result. Explain it with the `zephyr/explain` part.
