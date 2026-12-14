<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# mcp-client

Scope: sven as an MCP client: a current-protocol client for any remote or local MCP server, standalone with any model provider, with a guided sign-in and a tool policy that holds after the server's tool list changes.

## Status

Built on `rmcp` 3.8 and described in `docs/reference/mcp.md`: both protocol
eras over both transports, pagination, concurrent requests with timeouts,
every content type, OAuth with `iss` and `resource` checked, sign-in from the
TUI and with a printed link headless (`sven mcp list|auth|logout|add|remove`,
`/mcp ...`), a gateway's `mcp_url` added as the `connectors` server with
short-lived exchanged tokens, a per-server tool policy (`allow`/`ask`/`deny`;
annotations only tighten), and live tool lists followed for the session's
lifetime. Checked by `crates/mcp-client/tests/conformance.rs`,
`crates/mcp-client/tests/it/sign_in.rs`,
`tests/mcp_cli.rs` and `crates/tool-registry/tests/it/disclosure.rs`.

Decisions that hold: `rmcp` types stay inside `crates/mcp-client`; the
policy is an immutable value checked at listing and at execution; `--hosted`
connects only to servers its launcher names, never stdio; a headless sign-in
never opens a browser and ends the call with `authentication_required`.
The agent asks the person to connect a server with `connector_find` and
`connector_auth` (the question path with a typed `link`, an account provider
and a local one, documented in `docs/reference/mcp.md`); the person's answer is
the only consent and no approval mode stands in for it.

## Not started (outside this release)

- `input_required` answered through the session's question path (sven
  advertises neither elicitation nor sampling, so a server cannot ask). Asking
  to connect a server does not need it: the agent's tools do. Whoever takes it
  up should know that the TS SDK 2.4.0 builds a 2026-07-28 URL elicitation as
  `{mode: "url", message, url}` with no `elicitationId`, while the vendored
  rmcp 3.8.0's `ElicitRequestParams::UrlElicitationParams` requires one
  (`third_party/rmcp/src/model.rs`), so it would fail to decode what that SDK
  sends without a second rmcp patch.
- `ttlMs` used to skip refetching a fresh list; large resources kept as
  artifacts instead of inlined.
- An inspector you act from (today a read-only pager; acting is `/mcp`).
- MCP tools default to `NetworkAccess` with `Ask`; annotations beyond
  `destructiveHint` are not used.
- **Call identity beyond a served run** (C01, INT-008). A served run sends
  `sven/call_id` to the servers its launcher names; a local
  `sven harness run` and a conversation send none, having no identity that
  outlives the process. A `--run-id` for `harness run` would give a local run
  the same guarantee.
- An `external` mark on the audit record of a call with an effect outside the
  run (SVEN-005b): `NetworkAccess`, `GitOperation` and `ControlDevice` calls
  that are not read-only, MCP calls by `destructiveHint`.
- The tasks extension (`io.modelcontextprotocol/tasks`), once a server needs
  it. Not planned: running servers for other people; MCP Apps rendering.
