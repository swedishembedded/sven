#!/usr/bin/env bats
# 04_pipeline.bats - pipeline and terminal-setting tests.
#
# Validates:
#   • sven stdout pipes cleanly to a second sven instance
#   • pipeline output is non-empty and contains model text
#   • set -e causes the pipeline to exit on non-zero exit
#   • piped-in content from another tool is processed correctly
#   • multi-hop chains work
#   • stdin from here-document, file redirect, and process substitution

load helpers

# ── Basic piping ──────────────────────────────────────────────────────────────

@test "04.01 output of sven pipes to sven - both succeed" {
    run bash -c \
        'echo "make a plan" \
           | "$BIN" --headless --model mock 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "summarize the above" 2>/dev/null'
    [ "${status}" -eq 0 ]
}

@test "04.02 pipeline output is non-empty" {
    run bash -c \
        'echo "make a plan" \
           | "$BIN" --headless --model mock 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "summarize the above" 2>/dev/null'
    [ -n "${output}" ]
}

@test "04.03 pipeline output contains final summary text" {
    run bash -c \
        'echo "make a plan" \
           | "$BIN" --headless --model mock 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "summarize the above" 2>/dev/null'
    assert_output_contains "Summary"
}

@test "04.04 three-stage pipeline succeeds" {
    run bash -c \
        'echo "make a plan" \
           | "$BIN" --headless --model mock 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "implement the plan above" 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "summarize the above" 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "Summary"
}

# ── stdin sources ─────────────────────────────────────────────────────────────

@test "04.05 here-string input works" {
    run bash -c '"$BIN" --headless --model mock <<< "ping" 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

@test "04.06 here-document input works" {
    run bash -c '"$BIN" --headless --model mock 2>/dev/null <<EOF
ping
EOF'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

@test "04.07 file redirect as stdin works" {
    run bash -c '"$BIN" --headless --model mock < "$FIXTURES/plan.md" 2>/dev/null'
    [ "${status}" -eq 0 ]
    [ -n "${output}" ]
}

@test "04.08 process substitution as input works" {
    run bash -c '"$BIN" --headless --model mock 2>/dev/null < <(echo "ping")'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

# ── Pipeline stdout isolation ─────────────────────────────────────────────────

@test "04.09 no [tool] noise leaks into pipeline stdout" {
    run_split_output bash -c \
        'echo "run echo test" \
           | "$BIN" --headless --model mock \
           | "$BIN" --headless --model mock --stdin "summarize the above"'
    [[ "${STDOUT_OUT}" != *"[tool"* ]]
}

@test "04.10 stdout of first stage is non-empty" {
    local first_output
    first_output="$(bash -c 'echo "make a plan" | "$BIN" --headless --model mock 2>/dev/null')"
    [ -n "${first_output}" ]
}

@test "04.11 compact output of first stage embeds cleanly into second stage prompt" {
    run bash -c \
        'first_out=$(echo "make a plan" | "$BIN" --headless --model mock --output-format compact 2>/dev/null)
         echo "summarize the above: $first_out" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    [ -n "${output}" ]
}

# ── set -e pipeline abort ─────────────────────────────────────────────────────

@test "04.12 successful pipeline with set -e exits 0" {
    run bash -euc \
        'echo "ping" | "$BIN" --headless --model mock > /dev/null 2>&1'
    [ "${status}" -eq 0 ]
}

@test "04.13 two-stage pipeline with set -e exits 0 on success" {
    run bash -euc \
        'echo "ping" \
           | "$BIN" --headless --model mock 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "summarize" 2>/dev/null \
           > /dev/null'
    [ "${status}" -eq 0 ]
}

# ── echo | sven - classic unix idiom ─────────────────────────────────────────

@test "04.14 echo pipe with explicit prompt arg" {
    run bash -c \
        'echo "ping" | "$BIN" --headless --model mock --stdin "context: reply above" 2>/dev/null'
    [ "${status}" -eq 0 ]
    [ -n "${output}" ]
}

# ── Different shell invocation styles ─────────────────────────────────────────

@test "04.15 works when invoked via sh -c" {
    run sh -c \
        'echo "ping" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

@test "04.16 works when invoked via bash -c" {
    run bash -c \
        'echo "ping" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

# ── piped stdin with an explicit --headless request ──────────────────────────

@test "04.17 piped stdin with --headless runs headless" {
    # A piped stdin no longer activates headless by itself; the run asks for it.
    run bash -c 'echo "ping" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

@test "04.18 stdin from subshell is treated as piped input" {
    run bash -c '(echo "ping") | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

# ── Positional prompt + stdin ─────────────────────────────────────────────────

@test "04.19 positional prompt combined with piped stdin" {
    run bash -c \
        'echo "make a plan" \
           | "$BIN" --headless --model mock --stdin "summarize the above" 2>/dev/null'
    [ "${status}" -eq 0 ]
    [ -n "${output}" ]
}

# ── Stdin from another tool ───────────────────────────────────────────────────

@test "04.20 sven accepts output from printf" {
    run bash -c 'printf "ping\n" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    assert_output_contains "pong"
}

@test "04.21 sven accepts multiline output from printf" {
    run bash -c 'printf "line1\nping\n" | "$BIN" --headless --model mock 2>/dev/null'
    [ "${status}" -eq 0 ]
    [ -n "${output}" ]
}

# ── Structured stdin and reduce ───────────────────────────────────────────────

@test "04.22 reduce hands the collected stdin to the synthesis agent" {
    work="$(mktemp -d)"
    cd "${work}"
    run_split_output bash -c \
        'echo "write a file for me" | "$BIN" reduce --model mock "please"'
    cd - >/dev/null
    rm -rf "${work}"
    [ "${EXIT_CODE}" -eq 0 ]
    [[ "${STDERR_OUT}" == *'name="write_file"'* ]]
}

@test "04.23 --output-format jsonl piped into a prompted --stdin run is history, not prompt text" {
    # The first stage asks for a file write, so its steps contain the words
    # "write a file". Read as plain text they would be the new task and the
    # second stage would call write_file; read as history only "ping" is the task.
    work="$(mktemp -d)"
    cd "${work}"
    run_split_output bash -c \
        '"$BIN" --headless --model mock --output-format jsonl "write a file for me" 2>/dev/null \
           | "$BIN" --headless --model mock --stdin "ping"'
    cd - >/dev/null
    rm -rf "${work}"
    [ "${EXIT_CODE}" -eq 0 ]
    [[ "${STDOUT_OUT}" == *"pong"* ]]
    [[ "${STDERR_OUT}" != *'name="write_file"'* ]]
}
