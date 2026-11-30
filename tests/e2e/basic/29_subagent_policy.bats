#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# 29_subagent_policy.bats - the person sets the sub-agent policy in a sentence.
#
# Validates:
#   • "Limit number of parallel subagents to maximum 2" becomes one
#     set_subagent_policy call whose result states the limit
#   • "Only use model mock when starting subagents" holds sub-agents to it

load helpers

@test "29.01 a sentence limits how many sub-agents run at once" {
    run bash -c '"$BIN" --headless --model mock -vv "Limit number of parallel subagents to maximum 2" 2>&1'
    [ "${status}" -eq 0 ]
    assert_output_contains "set_subagent_policy"
    assert_output_contains "at most 2 at once"
}

@test "29.02 a sentence holds sub-agents to the models the person named" {
    run bash -c '"$BIN" --headless --model mock -vv "Only use model mock when starting subagents" 2>&1'
    [ "${status}" -eq 0 ]
    assert_output_contains "only mock"
}
