<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# security

Scope: Hardening `sven rc` so that a compromised remote-control server (which chooses tool calls and relays approvals) gets no more than the machine owner allowed locally.

## Status

Built (`docs/guides/remote-control.md`): non-hosted `sven rc` confines file
tools to the working directory, refuses sven's own credentials and session
store, keeps `web_fetch` public-only and refuses gdb host commands
(`--wide-access` opts out; `tools.only`/`tools.disabled` are the operator's
allow list). Hosted runs: Landlock ABI 6 (TCP connect to 443, 80, 53 and the
sign-in's ports, no bind, signal and abstract-socket scopes), failing closed,
configuration from `--config` alone. Sign-in requires https except loopback
and discovery URLs on the server's origin.

## Finish for release

- [ ] **The TUI names a new chat through a provider the person never
  configured.** `sven_frontend::agent::AgentRequest::GenerateTitle` asks
  `openrouter/free` (the public endpoint, no key) before the configured
  model, so the person's first message leaves the machine. Title with the
  configured model only, or name locally. Acceptance: a test that a title
  request goes to the session's configured provider and nowhere else.

## Not started (outside this release)

- A Landlock profile for non-hosted `sven rc`, so `shell` is path-confined
  (today: run it in a container with only the project mounted).
- `start_server` without `--wide-access` refuses only model-spelled commands;
  a discovered server command comes from project files.
