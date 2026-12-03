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

## Not started (outside this release)

- `input_required` answered through the session's question path (sven
  advertises neither elicitation nor sampling, so a server cannot ask).
- `ttlMs` used to skip refetching a fresh list; large resources kept as
  artifacts instead of inlined.
- An inspector you act from (today a read-only pager; acting is `/mcp`).
- MCP tools default to `NetworkAccess` with `Ask`; annotations beyond
  `destructiveHint` are not used.
- The tasks extension (`io.modelcontextprotocol/tasks`), once a server needs
  it. Not planned: running servers for other people; MCP Apps rendering.
