---
name: explore
description: Procedure to learn an unknown repository fast. Use it when a person gives you a project you have not seen, or a downloaded checkout, before you change anything.
translations:
  sv:
    description: "Arbetssätt för att snabbt lära känna ett okänt kodförråd. Använd det när en person ger dig ett projekt som du inte har sett, eller en nedladdad arbetskopia, innan du ändrar något."
version: 1.0.0
license: Apache-2.0
author: Swedish Embedded AB
sven:
  needs:
    effects: [read_file]
  outcome: A short map of the project - purpose, layout, build, tests, rules and entry points - with the file that shows each fact
---

# Explore a repository

## Procedure

1. Read the top-level files: `README*`, `AGENTS.md`, `CONTRIBUTING*`,
   `LICENSE*`, the build file (`Makefile`, `CMakeLists.txt`, `Cargo.toml`,
   `package.json`, `pyproject.toml`, `west.yml`).
2. List the directories two levels deep. Name the role of each one.
3. Find how to build and how to test. Prefer the project's own targets
   (`make help`, scripts in `package.json`) to generic commands.
4. Find the rules: formatters, linters, commit rules, ownership files.
5. Find the entry points: the main program, the public API, the services.
6. Do not run a script of the project to learn about it. Read it.

## Report

Write a map with these sections: Purpose, Layout, Build, Test, Rules, Entry
points, Open questions. Give the file that shows each fact. Say what you did
not read.
