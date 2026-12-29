---
name: plan
description: Procedure to turn a goal into an ordered, verifiable plan of changes. Use it before a change that touches more than one file or one behaviour.
translations:
  sv:
    description: "Arbetssätt för att göra om ett mål till en ordnad plan av ändringar som går att verifiera. Använd det före en ändring som rör mer än en fil eller mer än ett beteende."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
  outcome: An ordered plan - each step with its files, its test and its exit condition
---

# Plan a change

## Procedure

1. State the goal in one sentence. State what is outside the goal.
2. Read the code that the goal touches, its callers and its tests.
3. Write the acceptance checks first: the tests or commands that prove the
   goal is met.
4. Split the work into steps. Each step:
   - changes one thing that can be verified alone;
   - names its files;
   - names its test, written before the change;
   - names its exit condition.
5. Order the steps so that each one builds on the steps before it.
6. Name the risks: data that can be lost, behaviour that can change for
   users, protocols that other programs read.

## Report

Give the goal, the acceptance checks, the steps in order and the risks. Say
which facts you could not confirm.
