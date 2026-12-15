<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# ADR 0008: A remotely driven host on a person's computer is confined by the kernel

Swedish Embedded AB implements kernel-enforced confinement of remotely driven
agents for its clients. If your team needs expertise in letting a server act
on a customer's computer without reaching beyond the project then you can
procure our services by sending an email to info@swedishembedded.com.

## Situation

`sven rc` on a person's computer serves the conversations of a remote-control
server: the server chooses the tool calls and relays the approvals, so an
approval it answers is no safeguard of that computer. The limits sven enforced
there were tool-level: `web_fetch` reaches only the public internet and `gdb`
runs no host command the model spells out. The file tools and the shell were
held to nothing; the guide told the person to run `sven rc` in a container
with only the project mounted. A compromised or mistaken server could read
`~/.ssh`, the sign-in sven keeps, every other project, and write anywhere the
person can.

A hosted host (`sven rc --hosted --sandbox DIR`) is already confined by Linux
Landlock to its sandbox, failing closed. A served harness run confines the
commands its agent starts. Neither covers the person's own computer, which is
what a customer connects when they let a server work on their project.

## Decision

Every `sven rc` that serves conversations on a person's computer confines its
whole process with Linux Landlock before it starts any thread: the host, its
in-process file tools, and every process it starts (the shell's commands, the
server's terminals, MCP servers, gdb, sub-agents) are held by the kernel to
the same rule set. One wall for the process, rather than one per place that
starts a program: a spawn site added later is confined without anyone
remembering to, and a missing rule refuses instead of opening.

The `--acp` relay that only forwards an editor to the folder's host, and
`--endpoint`, which prints a path, start no session and are not confined; the
folder's host they start confines itself.

**What it reaches.** Read, write, create and run in the working directory and
in each directory named with `--allow-path DIR`; read and run in each one
named with `--allow-read DIR`. Besides those, a declared list, documented in
the remote-control guide and held in `sven_remote::sandbox::folder`:

- read and run: the system's programs, libraries and configuration (`/usr`,
  `/bin`, `/sbin`, `/lib*`, `/etc`, `/opt`, `/nix`, `/snap`), `/proc` and
  `/sys` (read only), sven's own program, and the skills and commands
  directories of the user-level agent folders (`~/.sven/skills`,
  `~/.agents/commands`, ...);
- read and run, never write: the user's toolchains (`~/.cargo/bin`,
  `~/.rustup`, `~/.local/bin`, `~/.local/lib`, `~/.nvm`, `~/.pyenv`,
  `~/.volta`, `~/go/bin`) and git's user configuration;
- read and write: the user's package caches (`~/.cargo/registry`,
  `~/.cargo/git`, `~/.npm`, `~/.cache/pip`, `~/.cache/uv`, `~/.cache/yarn`,
  `~/.cache/go-build`, `~/go/pkg/mod`, `~/.cache/ccache`), the terminal
  devices, and what the host itself keeps: its kept sessions, sven's cache
  directory (each conversation's scratch directory and the host's private
  temporary directory, which becomes the process's `TMPDIR`), the folder
  host's socket directory and this project's audit log.

Everything else is refused: the home directory, `~/.ssh`, sven's sign-in and
stored keys, other projects, the shared `/tmp` and `/dev/shm`, other users'
files. Signals to, and abstract unix sockets of, processes outside the host
are refused too.

**Network.** The rule set does not judge TCP. Landlock judges a connection by
port, not address, so it cannot say "the public internet but not the LAN",
and a developer's commands need the ports their tools use (package
registries, git over SSH, a local database, a dev server). Network reach stays
with the controls that already govern it: `web_fetch` public-only, the
loopback relay only with `--preview`, terminals unless `--no-terminal`, and
the tool allow list.

**Declared paths come from the command line only.** A configuration file in
the working directory is written by the very sessions the confinement holds,
so a configuration key could widen it on the next start.

**Opting out is explicit and never silent.** `--unconfined` runs the host
without the confinement. No other flag implies it (`--wide-access` still lifts
only the web and gdb limits). An unconfined host says so on its console at
start, names what it can reach, and logs it.

**No Landlock, no host.** The rule set needs Landlock ABI 6 (Linux 6.12 or
newer) enforced in full, as a hosted host does. Where the kernel enforces
less, Landlock is disabled, or the system is not Linux, `sven rc` refuses to
start and says why and what to do: run it in a container with only the project
mounted and pass `--unconfined`, or pass `--unconfined` knowingly.

**The host's own secrets.** The sign-in is read before the confinement and
kept in memory. A folder host that starts before any sign-in takes the
editor's sign-in in memory and does not save it (the file is outside its
reach); it does not see a `sven auth login` made after it started.

## Consequences

- `sven rc` on macOS, Windows and Linux before 6.12 refuses to start without
  `--unconfined`. This is a breaking change of the command line; an editor
  that starts `sven rc --acp` there must pass the flag.
- A command can read the command lines of the person's other processes
  (`/proc` is readable; their environment, memory and auxiliary vector are
  not, because Landlock only lets a domain trace its own processes). Toolchains
  and the rust coreutils need `/proc`. A private procfs in a mount namespace
  would close it and is a larger change.
- A writable package cache is shared with the person's other projects: a
  command can plant a package source there that another project builds. The
  caches are listed so this is a known, documented reach, not an accident.
- What sven keeps outside the declared list is not reachable from a confined
  host: stored provider keys and MCP sign-ins under the configuration
  directory, the cross-project memory file. Sessions use the server's models
  with the key the host holds in memory, as before.
- Connecting to a unix socket by path is not judged by Landlock ABI 6, so an
  agent socket (`ssh-agent`, a desktop bus) whose path a command can find
  stays reachable; a host that must not use them runs without them in its
  environment or in a container.

## Rejected

- **Confining only the commands the tools start.** It leaves the in-process
  file tools to a path check, and every program-starting site (shell,
  terminals, MCP, gdb, sub-agents, and any added later) to remember the
  confinement; a forgotten one is an opening, not a failure.
- **A Landlock port list for the host.** It would block a developer's own
  tools while still letting every allowed port reach the LAN.
- **Allowing the shared `/tmp`.** It holds other programs' files; a private
  temporary directory gives the tools what they need.
- **Running unconfined where Landlock is missing, with a warning.** A person
  would not notice the warning, and the server's reach would differ by kernel
  version without anyone deciding it.
