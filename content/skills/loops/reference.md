---
license: Apache-2.0
author: Swedish Embedded AB
---

# Loops: the parts of the language outside the profile

A loop is a harness v2 document. The skill's profile has message, command and
for-each steps. These keep working in a loop, and the pane draws each as a
step of its kind.

- `until`: repeat a body until a condition holds.
- `use` and imports: a step that runs another workflow of the package.
- `model_only: true`: a message step with no tools.
- Person gates and `answer_gate`: a formal approval a person gives in the pane.
- `publish` and artifacts: files a step hands on.
- `context: own`: a step run by a separate agent with a conversation of its own.
- `effect: external`: a step with an effect outside the machine (a push, a
  deploy). It is never run again without the person's confirmation.
- `verify`, `repair` and `corrections`: the checks of a step and how many
  repairs it gets.
- `when`: run a step only when a condition holds.

Name the step, give it a `description` (its title) and keep each prompt to the
work of that step.
