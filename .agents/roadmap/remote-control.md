<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# remote-control

Scope: `sven auth login` and `sven rc` (`sven-remote`), the HTTP binding in `sven_control::remote`, and running sven's agent core in a browser.

## Status

Built and proven against a real server end to end
(`docs/guides/remote-control.md`): sign-in, commands over a server-sent
stream, one session actor per conversation uploading every event; hosted mode
(`sven rc --hosted --sandbox DIR`: `HOSTED_TOOLS`, Landlock confinement that
fails closed); durable sessions reopened after a restart without re-running a
cut-off call (`sven_remote::sessions`); approvals through the server
(`sven_remote::approvals`, denied after ten minutes); `sven rc attach [--tui]`
writing through the server's authorized path; browser sessions as wasm with
page tools (`make test/wasm`, `make test/wasm/browser`); a conversation of
the server read from its journal (`sven_remote::journal_follow`: entries,
stored payloads and live frames folded by the interaction model) by `sven rc
show [--follow]`, `sven rc attach [--tui]`, the terminal's library and the
host front's history. The shared conversation document (`sven-session-sync`)
is removed.

## Not started (outside this release)

- **Capabilities, requirements and specifications for an editor** (IDE-010,
  IDE-005, IDE-003). The ACP front advertises in `sven.extensions` only what it
  answers: `_sven/conversation/steer`. `_sven/capabilities`,
  `_sven/requirements {sessionId}` and `_sven/specification {sessionId, id}`
  wait for a service read the front can relay (a capability list, a
  conversation's specification record), or a generic MCP shape an attached
  server offers; neither exists to back them today.
- **Steering a turn another client started.** The front steers only a turn
  it is waiting on; it does not learn of turns started elsewhere.

- Tools an editor lends (`sven/environment/tools`) reach a session when it
  opens; the router reopens the sessions that are idle when the set
  changes, so one that is opening or running a turn at that moment keeps
  its tools until it is released for another reason. Release it once it
  is idle (without a reopen racing its own record save). An editor that
  lends before it opens a conversation does not hit this.

- A mention loads the tools there are at that turn; a tool a server adds
  later under the prefix waits for a new mention (by design: a mention is one
  load done by the person, not a standing claim).

- Skills of a mentioned app are listed from the skills the session already
  discovered; a skill the `connectors` server serves after the session
  opened is not named until the session's skills are refreshed.

- The first session a host opens reads every skill file the server offers
  before its first request (`skills_load`: 39 files, 2.7 s in a real
  capture, with the same time at 8 and at 40 reads in flight, so the server
  answers them one after another). Later sessions of the host reuse them
  (`skills.served_reuse_secs`); the first, and the first after a host
  restart, still pays. It ends when the server lists a skill's revision
  with the listing, or reads a skill's files in one request; sven would then
  read only what changed.

- Replicas that write: a person's message added offline and merged, which
  needs the server to authorize each update before the document can be the
  record itself.
