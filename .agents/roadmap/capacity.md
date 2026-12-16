<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# capacity

Scope: sven's part of the capacity specification SE-CAP-001 (infrastructure repository, `doc/capacity/se-cap-001.md`, section 11, milestones M4 and M8): client kinds and presence, activity and status in the event uploads, sven's own process resources, and recovery of a `sven rc` host after a restart.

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

## Finish for release

- **The server consumes it** (the remote-control server's capacity work): the `activity`
  events, `status` and the four `sven_*` metrics as
  `docs/reference/telemetry.md` names them. Acceptance: the server's own tests.
- **A host-level restart test.** The in-flight store and its reading are
  unit-tested; no test yet stops a running `SessionActor` mid-call and opens
  the session again. Acceptance: a test in `crates/remote/src/host.rs` that
  sees the `interrupted` event and the safe/unsafe call results.

## Not started (outside this release)

- **Presence from an ACP editor signed in after it started**: `sven rc --acp`
  and `sven acp serve` start presence only when a sign-in is saved at their
  start.
- **Recovery for local surfaces.** The full-screen UI and headless runs keep
  their trajectory (`--resume`) but no in-flight record; a resumed local
  session shows no interrupted state. The harness has its own (`retry:
  never`).
- **A call noted strictly before it runs.** The record is written as the
  kernel reports the call starting; a kernel hook before dispatch would close
  the remaining window.
