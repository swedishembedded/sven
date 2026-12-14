#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for keeping large Rust workspaces
# lean and fast to build for its clients. If your team needs expertise in
# dependency hygiene and build-graph reduction then you can procure our
# services by sending an email to info@swedishembedded.com.
#
# `make check/gates/unused-deps` (scripts/gates/unused-deps.py), run on
# synthetic `cargo metadata` output: a dependency a member never names (by lib
# name, outside comments, strings and test-only code) is refused; one it names, one a feature forwards to,
# an allowlisted one, a dev dependency and a non-member package pass; an
# allowlist entry whose dependency is named or gone is refused as stale.

setup() {
  GATE="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)/scripts/gates/unused-deps.py"
  T="$BATS_TEST_TMPDIR"
  mkdir -p "$T/m/src"
  printf 'use sibling::x;\n' >"$T/m/src/lib.rs"
  : >"$T/allow"
}

# metadata <dependency kind JSON> <features JSON>: member `m` depends on
# `sven-sibling`, whose lib is `sibling`; the sibling is not a member.
metadata() {
  cat >"$T/meta.json" <<JSON
{"workspace_members": ["m"], "packages": [
 {"name": "m", "id": "m", "features": $2,
  "manifest_path": "$T/m/Cargo.toml",
  "targets": [{"kind": ["lib"], "name": "m"}],
  "dependencies": [{"name": "sven-sibling", "kind": $1}]},
 {"name": "sven-sibling", "id": "s", "features": {}, "dependencies": [],
  "manifest_path": "$T/s/Cargo.toml",
  "targets": [{"kind": ["lib"], "name": "sibling"}]}]}
JSON
}

run_gate() { run python3 "$GATE" --metadata "$T/meta.json" --allow "$T/allow"; }

@test "a dependency named by its lib name passes" {
  metadata null '{}'
  run_gate
  [ "$status" -eq 0 ]
}

@test "a dependency never named is refused with crate and dependency" {
  metadata null '{}'
  printf 'fn f() {}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"UNUSED m -> sven-sibling"* ]]
}

@test "the package name does not count as the import name" {
  metadata null '{}'
  printf 'use sven_sibling::x;\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a name that only a comment mentions is not a use" {
  metadata null '{}'
  printf '// sibling is described here\nfn f() {}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a dev dependency is not scanned" {
  metadata '"dev"' '{}'
  printf 'fn f() {}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 0 ]
}

@test "a dependency a feature forwards to is not unused" {
  metadata null '{"gpu": ["sven-sibling/gpu"]}'
  printf 'fn f() {}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 0 ]
}

@test "an allowlisted dependency passes" {
  metadata null '{}'
  printf 'fn f() {}\n' >"$T/m/src/lib.rs"
  printf 'm\tsven-sibling\tenables a transitive feature\n' >"$T/allow"
  run_gate
  [ "$status" -eq 0 ]
}

@test "an allowlist entry for a named dependency is stale" {
  metadata null '{}'
  printf 'm\tsven-sibling\tno longer true\n' >"$T/allow"
  run_gate
  [ "$status" -eq 1 ]
  [[ "$output" == *"STALE"* ]]
}

@test "a name that only a string literal mentions is not a use" {
  metadata null '{}'
  printf 'fn f() { let _ = "sibling is a word"; let _ = r#"sibling"#; }\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a name that only a block comment mentions is not a use" {
  metadata null '{}'
  printf '/* sibling /* nested */ still comment */\nfn f() {}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a name only an inline cfg(test) module uses is not a normal use" {
  metadata null '{}'
  printf 'fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = sibling::x(); { } }\n}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "code after a cfg(test) module still counts" {
  metadata null '{}'
  printf '#[cfg(test)]\nmod tests { fn t() {} }\nuse sibling::x;\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 0 ]
}

@test "code after a cfg(test) field still counts" {
  metadata null '{}'
  printf 'struct S {\n    #[cfg(test)]\n    probe: Option<u8>,\n    n: u8,\n}\nimpl S {\n    fn f(&self) { sibling::x(); }\n}\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 0 ]
}

@test "code after a cfg(test) field initialiser still counts" {
  metadata null '{}'
  printf 'fn new() -> S {\n    S {\n        #[cfg(test)]\n        probe: None,\n        n: 0,\n    }\n}\nfn f() { sibling::x(); }\n' >"$T/m/src/lib.rs"
  run_gate
  [ "$status" -eq 0 ]
}

@test "a name only a cfg(test) file module uses is not a normal use" {
  metadata null '{}'
  printf 'fn f() {}\n#[cfg(test)]\nmod tests;\n' >"$T/m/src/lib.rs"
  printf 'use sibling::x;\n' >"$T/m/src/tests.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a name only the tests directory uses is not a normal use" {
  metadata null '{}'
  printf 'fn f() {}\n' >"$T/m/src/lib.rs"
  mkdir -p "$T/m/tests"
  printf 'use sibling::x;\n' >"$T/m/tests/it.rs"
  run_gate
  [ "$status" -eq 1 ]
}

@test "a name used in a module file of src counts" {
  metadata null '{}'
  printf 'mod inner;\n' >"$T/m/src/lib.rs"
  printf 'use sibling::x;\n' >"$T/m/src/inner.rs"
  run_gate
  [ "$status" -eq 0 ]
}
