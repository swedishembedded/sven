![Sven banner](docs/images/banner.png)

# Agent Sven

**A keyboard-driven AI agent for the terminal.** Built in Rust, sven works as
an interactive TUI and as a headless CI runner - one HSM kernel behind every
surface.

[![CI](https://github.com/swedishembedded/sven/actions/workflows/ci.yml/badge.svg)](https://github.com/swedishembedded/sven/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Changelog](https://img.shields.io/badge/changelog-CHANGELOG.md-informational)](CHANGELOG.md)

![sven reviewing a firmware release in three panes: the conversation, the changed files with their diff, and the run waiting at its release gate](docs/images/sven-review.webp)

Give sven a task in plain English. It reads your code, runs commands, writes
files, searches the web, and delegates subtasks to sub-agents - all
autonomously, all in your terminal - or headless in CI.

## See it work

The screenshots are drawn by sven itself from scripted sessions
(`make docs/shots/readme`); no model is called to make them.

**A release that waits for the person who approves it.** A release loop
builds, tests and reviews a firmware change, then stops at a gate for the
release manager. The work view shows the run, the gate and the evidence it
waits on; the changes view shows each file the agent changed, hunk by hunk,
and which ones you reviewed.

![the release run in the work view beside the chat, the release gate selected with its evidence](docs/images/sven-release-gate.webp)

![the changed files beside the chat, two of four reviewed, the selected hunk's diff](docs/images/sven-changes.webp)

**Twenty modules hardened overnight.** One loop brings every driver module to
90 % line coverage with no new warnings, one item after another, retrying what
fails; agents work in parallel. In the morning the tree says what was done,
what needed a second attempt and what still runs.

![a hardening run: modules completed, retried and running, with the agents that work on them](docs/images/sven-hardening.webp)

**Many agents, one list of what needs you.** Questions, reviews and gates of
every open conversation are in one view, and the library keeps every
conversation, from the terminal and from unattended runs, with its state,
directory and labels.

![the attention view: what waits for you in every open conversation](docs/images/sven-attention.webp)

![the library of saved conversations beside the chat](docs/images/sven-library.webp)

**Two conversations side by side, more in tabs.** Each chat pane keeps its own
conversation, transcript and draft; the one in focus is the one you write to.
Tabs hold other arrangements, and sven starts as you left it in the project.

![two conversations side by side, the release and a question about the I2C driver, with a second tab in the tab line](docs/images/sven-two-chats.webp)

**What the model wrote, as it wrote it.** A right click or `m` on an answer
copies it as markdown, as plain text, with its tool calls or as ATIF. A long
tool result is a box with its count and a scrollbar, and the wheel scrolls it.

![the menu of the model's answer: copy it as markdown, as text, with its tool calls or as ATIF](docs/images/sven-menu.webp)

![a test log of 120 lines in a box of 12 rows with its count and scrollbar](docs/images/sven-result-box.webp)

Every view opens in a pane beside the one in focus and moves, splits, resizes
and zooms with vim's `Ctrl+W` keys or the mouse, all of which you can rebind;
layouts arrange a tab at once, and text in any pane is selected by the mouse
or the keyboard. See [interactive use](docs/guides/interactive.md).

## Three projects, one stack

sven is one of three open projects that work together. Each one stands on its
own:

| Project | Its role |
|---|---|
| **[sven](https://github.com/swedishembedded/sven)** (this repository) | **Runs the agent.** A terminal AI agent that reads code, runs tools and works through tasks, interactively or headless in CI. |
| **[brain](https://github.com/swedishembedded/brain)** | **Runs the models.** Inference, training, fine-tuning and serving on your own hardware; sven can use it as a local model provider ([Running on Brain](#running-on-brain)). |
| **[Splinter](https://github.com/mkschreder/splinter)** | **Turns agent experience into better local models.** It runs sven on real tasks, checks the results, trains a model with brain, and releases it only when held-out tests show it improved. |

sven works with any of its model providers; it needs neither of the other two.

## Documentation

**Full documentation: <https://swedishembedded.com/docs/sven>**. The same pages
live in [docs/](docs/index.md) and read well on GitHub; [docs/manifest.yaml](docs/manifest.yaml)
lists them in order.

- [Installation](docs/getting-started/installation.md) and [Quick start](docs/getting-started/quickstart.md)
- Guides: [interactive use](docs/guides/interactive.md), [headless and CI](docs/guides/headless.md),
  [GDB debugging](docs/guides/debugging.md), [harnesses](docs/guides/harnesses.md)
- Concepts: [agents and modes](docs/concepts/agents.md), [state machines](docs/concepts/state-machines.md),
  [memory](docs/concepts/memory.md)
- Reference: [command line](docs/reference/cli.md), [configuration](docs/reference/configuration.md),
  [providers](docs/reference/providers.md), [tools](docs/reference/tools.md),
  [SDK](docs/reference/sdk.md), [MCP](docs/reference/mcp.md), [ACP](docs/reference/acp.md)

## What sven does

- **One kernel behind every surface.** Control flow is a hierarchical state
  machine; the model proposes actions and never drives execution. The TUI,
  headless runs, ACP and MCP all drive the same kernel.
- **Interactive and headless.** A keyboard-driven terminal UI, or stdin and
  piped prompts in CI, pipeable into one another.
- **Modes.** `agent` (default), `research` and `plan`; see
  [Agents and modes](docs/concepts/agents.md) for what each may do and how
  approvals apply.
- **Tools and delegation.** Files, search, shell, web, context, GDB, and sub-agents
  through the `task` tool.
- **Memory, skills and project knowledge** that persist across sessions.
- **More than thirty model providers**, MCP client and server, and ACP for editors.
- **A framework.** `sven-sdk` embeds the kernel in your own application;
  [harnesses](docs/guides/harnesses.md) define agents as YAML programs.

A harness for a job says what must be true, and sven makes it so or fails:

```yaml
api_version: "2"
name: verified-task
inputs: { feature: string }
execution: { limits: { model_turns: 12 } }
gates:
  test: { command: [sh, run_tests.sh], timeout: 300 }
workflow:
  - name: implement
    task: "Implement: {{ inputs.feature }}"
    verify: [test]          # the exit status decides, not the agent
    repair: { attempts: 2 }
```

`sven harness run` drives it with a real model and real tools;
`sven harness validate`, `inspect`, `explain` and `replay` read a harness and a
recorded run without one. See the [harness guide](docs/guides/harnesses.md).

## Install

```sh
curl -fsSL https://sven.swedishembedded.com/install.sh | sh
```

or build from source (a recent stable Rust toolchain is all you need):

```sh
make build/release
export PATH="$PWD/target/release:$PATH"
sven --version
```

## Quick start

Sign in to your [sven account](https://sven.swedishembedded.com/sign-up) once
and its models are sven's, with no provider key to manage:

```sh
sven auth login                       # approve this machine in the browser
sven doctor provider                  # can sven reach a model?
sven                                  # interactive TUI
sven "Summarise the project"          # TUI working on the prompt
sven --headless "Summarise the project"   # one-shot, headless
git diff | sven --headless --stdin "Review this diff"   # data on stdin, task as the prompt
```

sven also runs on a local model with brain (below), or on a key of your own:
`sven auth set openrouter` (or `anthropic`, `openai`, ...).

## Running on Brain

[brain](https://github.com/swedishembedded/brain) serves models on your own
machine, so sven works with no cloud account and nothing leaving the computer.
With `brain serve` running, sven finds the server, its address and its key
from the connection record brain publishes, and asks it which model it
serves; nothing is configured. Local and hosted models work side by side
(`-M brain/<model>`, `-M openrouter/<model>`, `sven list-models`). See
[Brain in the provider reference](docs/reference/providers.md#brain-local-edge-ai-server)
and [brain's documentation](https://swedishembedded.com/docs/brain) for serving
a model.

## Building and contributing

```sh
make build        # debug build
make test         # unit and integration tests
make check        # rustfmt, text gates, architecture ratchet, clippy
make docs         # documentation publication (build/docs) and the manual
```

See [docs/contributing](docs/contributing/index.md) and [AGENTS.md](AGENTS.md).
Open an issue or pull request on [GitHub](https://github.com/swedishembedded/sven);
for larger changes, open an issue first.

## License

Licensed under the [Apache License 2.0](LICENSE). See [CHANGELOG.md](CHANGELOG.md) for version history.
