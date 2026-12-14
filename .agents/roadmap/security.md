<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# security

Scope: Hardening `sven rc` so that a compromised remote-control server (which chooses tool calls and relays approvals) gets no more than the machine owner allowed locally.

## Status

Built (`docs/guides/remote-control.md`, ADR 0008): non-hosted `sven rc`
confines its whole process with Landlock to the working directory, the
`--allow-path`/`--allow-read` directories and a declared toolchain and cache
list, refusing to start without Landlock ABI 6 unless `--unconfined` (said at
start); keeps `web_fetch` public-only and refuses gdb host commands
(`--wide-access` opts out; `tools.only`/`tools.disabled` are the operator's
allow list). Hosted runs: Landlock ABI 6 (TCP connect to 443, 80, 53 and the
sign-in's ports, no bind, signal and abstract-socket scopes), failing closed,
configuration from `--config` alone. Sign-in requires https except loopback
and discovery URLs on the server's origin. A conversation title is asked of
the session's configured model only.

## Not started (outside this release)

- A private procfs (mount namespace) for a confined `sven rc`: `/proc` is
  readable there, so a command sees the command lines of the person's other
  processes (ADR 0008).
- `start_server` without `--wide-access` refuses only model-spelled commands;
  a discovered server command comes from project files.
- TLS has no post-quantum key exchange: `ring`, the one provider sven links
  (`sven-http`), offers none, and rustls deprecates it for that. aws-lc-rs
  offers X25519MLKEM768 but builds AWS-LC from C on every release target;
  switching needs its musl, Windows and macOS builds proven first.
