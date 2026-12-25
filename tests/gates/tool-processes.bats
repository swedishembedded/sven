#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for running agents unattended
# without leaving runaway processes behind for its clients. If your team needs
# expertise in process supervision then you can procure our services by
# sending an email to info@swedishembedded.com.
#
# `make check/gates/tool-processes` against temporary trees: tool code that
# starts a program with std's or tokio's Command is refused, sven_process is
# allowed, test code is exempt, and the allowlist names files with a reason
# and only shrinks.

setup() {
  GATE="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)/scripts/gates/check-tool-processes.sh"
  TREE="$BATS_TEST_TMPDIR/tree"
  ALLOW="$BATS_TEST_TMPDIR/allow"
  mkdir -p "$TREE/crates/tools-a/src" "$TREE/crates/tools-a/tests" "$TREE/crates/other/src" \
    "$TREE/crates/bootstrap/src/task_tool"
  : >"$ALLOW"
  cat >"$TREE/crates/tools-a/src/ok.rs" <<'EOF'
use sven_process::Command;
fn configure(command: &mut std::process::Command) {}
async fn f() { let _ = Command::new("rg").output().await; }
#[cfg(test)]
mod tests {
    fn g() { let _ = std::process::Command::new("sleep"); }
}
EOF
  printf 'fn f() { let _ = std::process::Command::new("x"); }\n' >"$TREE/crates/tools-a/tests/t.rs"
  printf 'fn f() { let _ = tokio::process::Command::new("x"); }\n' >"$TREE/crates/other/src/lib.rs"
}

gate() { run bash "$GATE" --root "$TREE" --allowlist "$ALLOW"; }

@test "sven_process, a Command type to configure, test code and other crates pass" {
  gate
  [ "$status" -eq 0 ]
}

@test "tool code starting a program with tokio's Command is refused" {
  printf 'async fn f() { let _ = tokio::process::Command::new("rg").output().await; }\n' \
    >"$TREE/crates/tools-a/src/search.rs"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"crates/tools-a/src/search.rs:1"* ]]
  [[ "$output" == *"sven_process::Command"* ]]
}

@test "importing std's Command into tool code is refused, also in a group" {
  printf 'use std::process::{Command, Stdio};\n' >"$TREE/crates/bootstrap/src/task_tool/git.rs"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"crates/bootstrap/src/task_tool/git.rs:1"* ]]
}

@test "an aliased import is refused" {
  printf 'use tokio::process::{Child, Command as Cmd};\n' >"$TREE/crates/tools-a/src/alias.rs"
  printf 'use std::process::Command as Std;\n' >"$TREE/crates/tools-a/src/alias2.rs"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"crates/tools-a/src/alias.rs:1"* ]]
  [[ "$output" == *"crates/tools-a/src/alias2.rs:1"* ]]
}

@test "code after an attribute that is not a test module is still checked" {
  printf '#[cfg(test)]\nuse x::y;\nfn f() { let _ = std::process::Command::new("x"); }\n' \
    >"$TREE/crates/tools-a/src/late.rs"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"crates/tools-a/src/late.rs:3"* ]]
}

@test "an allowlisted file passes, and an entry with nothing left to allow fails" {
  printf 'fn f() { let _ = tokio::process::Command::new("gdb"); }\n' >"$TREE/crates/tools-a/src/gdb.rs"
  printf '# a comment\ncrates/tools-a/src/gdb.rs  outlives the call by design\n' >"$ALLOW"
  gate
  [ "$status" -eq 0 ]

  printf 'crates/tools-a/src/gone.rs  was fixed\n' >>"$ALLOW"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"crates/tools-a/src/gone.rs"* ]]
}

@test "an allowlist entry without a reason fails" {
  printf 'fn f() { let _ = tokio::process::Command::new("gdb"); }\n' >"$TREE/crates/tools-a/src/gdb.rs"
  printf 'crates/tools-a/src/gdb.rs\n' >"$ALLOW"
  gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"reason"* ]]
}
