#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# 30_connectors.bats - an agent asks the person to connect an MCP server.
#
# Validates:
#   • A headless run has nobody to ask, so a call to connector_auth ends at
#     once with authentication_required: no browser, no wait, no question

load helpers

@test "30.01 a headless run has nobody to ask: connector_auth ends authentication_required" {
    mock="${BATS_TEST_TMPDIR}/mock_responses.yaml"
    cat >"${mock}" <<'YAML'
responses:
  - match_type: equals
    pattern: "connect the example server"
    tool_calls:
      - id: tc-1
        tool: "connector_auth"
        args:
          connector: "https://mcp.example.com/mcp"
    after_tool_reply: "I could not connect it"
YAML
    run env SVEN_MOCK_RESPONSES="${mock}" timeout 60 bash -c \
        '"$BIN" --headless --model mock --tool-disclosure full -vv "connect the example server" 2>&1'
    [ "${status}" -eq 0 ]
    assert_output_contains "authentication_required"
}
