<!-- SPDX-License-Identifier: Apache-2.0 -->

# rmcp 3.8.0, patched

The upstream crate (https://github.com/modelcontextprotocol/rust-sdk/,
Apache-2.0, `LICENSE` here) as published on crates.io as 3.8.0, sources only,
with two changes, used by sven through `[patch.crates-io]` in the workspace
`Cargo.toml`. Drop this copy once a release carries the fix.

**1. The bug.** A server result is decoded through `ServerResult`, an untagged
enum that tries the known result types before `CustomResult`.
`CallToolResult`'s decoder accepted any object carrying one of its known
fields, `_meta` included. MCP servers now stamp `_meta`
(`io.modelcontextprotocol/serverInfo`) on every result, so the result of any
custom method (MCP's `files/authorizeUpload`, `files/authorizeDownload`)
decoded as an empty tool result and lost every field.

**The change** (`src/model.rs`, `impl Deserialize for CallToolResult`): `_meta`
alone no longer makes a tool result; one of `content`, `structuredContent` or
`isError` must be there. sven's test: `crates/mcp-client/tests/it/files.rs`
(the server answers as an MCP server SDK does, `_meta` included).

**2. The bug.** `max_sse_event_size` bounds an answer that comes as events; one
that comes as a single JSON body was read whatever its size. And a call whose
event was too long failed as "Transport closed", with the reason only in the
log.

**The change** (`src/transport/common/reqwest/streamable_http_client.rs`,
`bounded_body`; `src/transport/streamable_http_client.rs`, `StreamResult`; and
the visibility of `is_event_too_large_error`): a JSON body has the same limit,
and the error of the call says it. sven's test:
`crates/mcp-client/tests/answer_limit.rs`.
