<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# independent-agents

Scope: Running sven as an independent actor on a network an embedding application controls: egress control, an API tool, and per-run state, with nothing shared between agents on one machine.

## Status

Built and described in `docs/guides/independent-agents.md`: the process-wide
egress policy (`network:`, `--allow-host`, `--deny-egress`, `--egress-proxy`,
`--ca-bundle`, `--resolve`) enforced in every client built through
`sven_http::client_builder` and kept so by `make check/gates/confined-io`; the
`http_request` tool; `--state-root DIR` (`tests/state_root_isolation.rs`);
`--disable-tool NAME`.

## Not started (outside this release)

- A scoped egress policy and state root (a task-local the client builder
  reads), so several engines with different policies share one process; the
  SDK refuses a second, different policy today.
- `--state-root` and `network` flags on `sven mcp serve` and the standalone
  `sven-acp`/`sven-mcp` binaries (only `sven acp serve` has them).
- Shell commands and stdio MCP servers stay outside the HTTP policy; the
  embedder's sandbox must contain them (a Landlock network deny exists only
  for hosted runs).
