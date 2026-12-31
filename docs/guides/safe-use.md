<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# Use sven safely

sven changes and deletes files and runs commands with your permissions. The
model behind it can misunderstand a task, state something false with
confidence, or follow an instruction that somebody hid in a file or a web page.
No setting removes that risk. These habits make a mistake small.

## Keep a copy

- Work in a repository, and commit before you start. `git diff` then shows
  everything that sven changed, and `git restore` takes it back.
- Files that no repository has, such as photographs, databases and disk images,
  need a copy that sven cannot reach: on another disk, or on another computer.
- A command can change more than files: a database, a device, a service on the
  network. A repository brings none of those back.

## Choose if it asks

At the first start in a terminal, sven asks how it works, and keeps your answer
as `agent.approval`:

| Setting | What happens |
|---|---|
| `manual` | You see each command and each change, and it runs only after you say yes |
| `auto` | sven works without a question, and can change or delete files |

`--approval manual` or `--approval auto` decides it for one run. A run without a
person, for example in a pipe, asks nobody and works as `auto`. See
[Agents and modes](../concepts/agents.md#approval).

Read the command before you approve it. If you do not understand it, say no and
ask sven what it does.

## Make the reach small

- Start sven in the folder of the task, and not in your home folder.
- Do not start it in a folder with secrets. What it reads goes to the model
  that answers.
- Use `--mode plan` or `--mode research` for a question. sven then writes no
  file with its file tools. A shell command can still write, so `--approval manual`
  is the setting that shows you each one.
- Run work that you do not watch in a container or on a machine that you can
  throw away.

## Watch

- Look at the changes before you use them, and run your tests.
- `Ctrl+C` stops the turn that runs.
- Do not let sven control things that can injure somebody, such as machines or
  medical equipment, unless a person checks each step that matters.
