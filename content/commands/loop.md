---
description: Make a loop of what we just did, or run a saved loop
translations:
  sv:
    description: "Gör en loop av det vi just gjorde, eller kör en sparad loop"
license: Apache-2.0
author: Swedish Embedded AB
sven:
  references:
    skills: [loops]
---

Load the `loops` skill and follow it. If the person gave text below, it is what they want: a saved loop to run (find it with `loop find`, write it with `from`), a process to turn into a loop, or a change to the loop of this conversation. If they gave nothing, make a loop of the process this conversation followed. Write the plan with one `loop write` and say in at most five lines what it does and which inputs it has. Do not start it until the person says so.
