<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# capacity

Scope: sven's part of the capacity specification SE-CAP-001 (infrastructure repository, `doc/capacity/se-cap-001.md`, section 11, milestones M4 and M8): client kinds and presence, activity and status in the event uploads, sven's own process resources, recovery of a `sven rc` host after a restart, and the load entry point of work package H (capacity verification).

## Status

Built (`docs/reference/telemetry.md`; `make test/e2e/presence`,
`make test/e2e/recovery`):

- SVEN-001..010: `ClientKind::of` classes every run; the CLI and editors
  renew presence with the saved sign-in; `sven rc` on a person's computer
  says `presence`; no listener on the person's machine.
- SVEN-011..024, 034..040: `activity` events and the batch's `status`
  (contract 1), deduplicated by `(run, session_id, execution)` and the
  run-wide `seq`; periodic traffic never moves `last_meaningful_activity_ms`.
- SVEN-025..033: the process tree from `/proc` (Linux), `unavailable`
  elsewhere, sampled at most every 15 s, off the sessions' path.
- SVEN-041..050: the in-flight record beside each kept conversation,
  `interrupted` events with `resumable`, retry-safe calls only for tools that
  only read, a warning to the person.
- Spec requirement 052, sven side (11.1): a host says `limits` and keeps the
  server's `set_limits` `subagents_max` across its sessions
  (`sven_tool_api::subagent_slots`, FIFO, never failing a waiting
  delegation); `subagents_active` counts only running ones
  (`docs/reference/telemetry.md` "Limits the server sets").
- Local surfaces (AT-084, sven side): the full-screen UI and headless runs
  keep the same record beside their trajectory, answer cut-off calls as
  interrupted on reopening and tell the person; `tests/local_recovery.rs`
  kills a headless run's process group mid-call and continues it.

- WP-H, `make test/capacity/clients` (`crates/capacity`,
  `docs/reference/telemetry.md` "Capacity verification"): N instances of
  WK-003 (connected `sven rc` hosts), WK-004 (hosts plus closed-loop mock
  turns of the bench hello-world task), WK-005 (resident hosted hosts) and
  WK-006 (hosted turns) against a server, held for a duration, stopped
  always, one JSON result with each instance's process tree measured from
  outside by `sven_remote::process_tree`. `SELF_TEST=1` runs all four
  against a scripted loopback server, offline.
  Open loop (`--rate-per-minute`: turns on a fixed schedule spread over the
  instances, tested on a paused clock in `pacing.rs`) and `--turns` (the hold
  ends once every instance has run them, so the self-test ends on events, not
  on a hold of real time).

## Finish for release

- **The server sends the sub-agent limit** (spec requirement 052): `set_limits` to a
  host that says `limits`, after each attach and on change. Acceptance: the
  server's own tests; sven's are `make test/e2e/presence`.

- **The server consumes it** (the remote-control server's capacity work): the `activity`
  events, `status` and the four `sven_*` metrics as
  `docs/reference/telemetry.md` names them. Acceptance: the server's own tests.
- **A host-level restart test.** The in-flight store and its reading are
  unit-tested; no test yet stops a running `SessionActor` mid-call and opens
  the session again. Acceptance: a test in `crates/remote/src/host.rs` that
  sees the `interrupted` event and the safe/unsafe call results.

- **WK-006 against a live server.** A hosted host takes a turn only from its
  server's own conversation interface (the one its web application uses), so
  the live tool refuses it and names what that server must provide: a driver-facing way to send a message to
  a given hosted agent, a deterministic mock model on its model API that
  follows the task's `mock-responses.yaml`, and a way to leave `hello.sh` as
  the artifact. The profile expects `hello.sh` (sha256 87fde67a...), which a
  `--sandbox` hosted agent cannot write (no shell or file tool,
  `HOSTED_TOOLS`): the profile's owner and the server decide whether WK-006's artifact check
  moves to the answer's text or to a container-mode hosted agent. Verified
  only against the scripted server. Acceptance: the server's side exists, the
  refusal in `crates/capacity/src/run.rs` goes, the self-test's scripted
  driver becomes a live one.
- **WK-004 clients do not connect by themselves.** A headless run holds no
  server connection (only the full-screen UI and an editor report presence),
  so each WK-004 instance is a connected `sven rc` host plus the headless
  turns beside it; the host's idle cost is part of every WK-004 figure. If
  bench means the turn client alone, the host is dropped from the profile.

## Not started (outside this release)

- **Presence from an ACP editor signed in after it started**: `sven rc --acp`
  and `sven acp serve` start presence only when a sign-in is saved at their
  start.
- **A call noted strictly before it runs.** The record is written as the
  kernel reports the call starting; a kernel hook before dispatch would close
  the remaining window.
