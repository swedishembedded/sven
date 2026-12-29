<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# engineering-cleanup

Scope: configuration that is declared once and checked strictly (the section schemas, a strict check for embedding applications), and the file-size gate that `make check` fails on.

## Status

The remote client's file split (ARCH-007) and the model section as a typed
patch (`ModelSection`, set means present in the file) are done. Defects of
November 2026 (`tools.only` missing from its schema, model-section fields
lost to provider expansion, a prompt naming tools the session lacked) share
one cause: a configuration fact declared twice. The items below remove the
second declaration; they are refactoring and wait for the release.

Done: EC-2. Each section's keys are its type's fields: the types derive
`schemars::JsonSchema` and `sven_config::Schema::of` reads the known keys
from it (tagged, flattened and renamed fields as serde reads them); removed
and silently accepted keys are the type's `x-ignored` and `x-accepted`
extensions. `crates/frontend/tests/config_sections.rs` and the golden
fixtures pin it.

## Not started (outside this release)

- **EC-4 A strict check for embedding applications (S/M, after EC-2).**
  `sven config check FILE [--strict]` and a `--strict-config` run flag that
  refuses before the first request on an unknown key, an ignored section, a
  `tools.only` naming a tool the session lacks, or the compact profile
  dropping a configured MCP server's tools. One test per finding kind.
- Retire `SVEN_MOCK_RESPONSES` together with the CLI tests' harness that
  uses it (`model.mock_responses_file` is the setting).

## Fixed race: tools a call activates followed the order the calls finished

When a call succeeds and its tool activates others (`ToolRegistry::activations`,
e.g. the discovery tool's `tools load`), `ToolExecutor` emits
`Event::ToolsActivated` inside the call's spawned task, after the tool ran
(`crates/executors/src/tool.rs`, the success branch). Two such calls in one reply
therefore add their tools to `Context::active_tools` in the order they finished,
not the order of the calls, so the offered tool list (and the cached prefix of the
next request) depends on scheduling. Calls of tools the model had not loaded are
not affected: their activation is emitted before the task starts, in call order.
Fixed (2026-12-29): `Event::ToolsActivated` carries the call's position among the
calls its executor was given (`order`, default `0`); `Context::activate_tools_of_call`
places a late call's tools before those a later call of the same reply added since
the last model request (`stamp_request` forgets the numbers, so offered tools never
move). Results are emitted as before; the set of activated tools is unchanged.
Tests: `crates/executors/tests/it/activation_order.rs`, `crates/hsm/tests/it/active_tools.rs`.
