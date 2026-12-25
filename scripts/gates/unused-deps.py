#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for keeping large Rust workspaces
# lean and fast to build for its clients. If your team needs expertise in
# dependency hygiene and build-graph reduction then you can procure our
# services by sending an email to info@swedishembedded.com.
"""No declared-but-unused normal dependency in any workspace member.

Each `[dependencies]` entry of a member (any `cfg` target table included) must
be named, by its lib name, in the normal code of that member: the `.rs` files
of `src/`, less comments, string literals and test-only code (`#[cfg(test)]`
items and modules, `tests/`). A dependency only tests name is a
`[dev-dependencies]` entry. Lib names come from `cargo metadata --locked`
(resolved, so a crate's lib name is known even when it differs from the
package name), so a dependency is matched by the name it is imported under:
`sven-foo-bar` may be `foo`.

A dependency that a `[features]` entry forwards a feature to (`dep/feature`)
is not unused: it is there for the feature. Anything else declared on purpose
without being named in source goes in scripts/gates/unused-deps.allow as
`crate<TAB>dependency<TAB>reason`. The list only shrinks: an entry whose
dependency is gone or is now named fails the gate.

The scan is textual and compiles nothing, and sees no `cfg`: a dependency
declared for every platform but named only in code one platform compiles
(`#[cfg(unix)]`, `#[cfg(target_os = "linux")]`) passes here. Cargo's own
`unused dependency` lint, which judges one platform per build, catches that in
`make check/clippy` (the host) and `make check/windows`.

A candidate it reports is removed (or moved to `[dev-dependencies]` when only
tests use it) and confirmed with `cargo check -p <crate> --all-targets`.

Usage: scripts/gates/check-unused-deps.sh
(or directly: scripts/gates/unused-deps.py [--metadata FILE] [--allow FILE])
"""
import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def load_allow(path):
    entries = {}
    for n, line in enumerate(path.read_text().splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 3 or not all(p.strip() for p in parts):
            sys.exit(f"{path}:{n}: want <crate>\\t<dependency>\\t<reason>")
        entries[(parts[0], parts[1])] = parts[2]
    return entries


def forwarded_features(package):
    return {
        member.split("/")[0].rstrip("?")
        for members in package.get("features", {}).values()
        for member in members
        if "/" in member and not member.startswith("dep:")
    }


def strip_comments_and_strings(text):
    """`text` without comments and without the contents of string literals.

    A name there is prose or data, not an import. Lifetimes (`'a`) are not
    character literals, so a quote counts as one only when it closes at once.
    """
    out = []
    i, n = 0, len(text)
    while i < n:
        two = text[i:i + 2]
        if two == "//":
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif two == "/*":
            depth, i = 1, i + 2
            while i < n and depth:
                if text[i:i + 2] == "/*":
                    depth, i = depth + 1, i + 2
                elif text[i:i + 2] == "*/":
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        elif (m := re.compile(r'b?r(#*)"').match(text, i)) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            end = text.find('"' + m.group(1), m.end())
            i = n if end < 0 else end + 1 + len(m.group(1))
            out.append('""')
        elif text[i] == '"':
            i += 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
            i += 1
            out.append('""')
        elif (m := re.compile(r"'(?:\\[^']*|[^\\'])'").match(text, i)):
            i = m.end()
            out.append("''")
        else:
            out.append(text[i])
            i += 1
    return "".join(out)


CFG_TEST = re.compile(r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*")
MOD_DECL = re.compile(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*([;{])")
# A field of a struct or of a struct literal (`name: T,`, `name: value,`, `name,`).
FIELD = re.compile(r"(?:pub(?:\([^)]*\))?\s+)?\w+\s*(?::(?!:)|,|\})")


def field_end(text, i):
    """Where the field starting at `i` ends: after its `,`, or at the bracket
    that closes the struct it is in."""
    depth = 0
    while i < len(text):
        c = text[i]
        if c in "([{<":
            depth += 1
        elif c in ")]}>" and not (c == ">" and text[i - 1] == "-"):
            if depth == 0:
                return i
            depth -= 1
        elif c == "," and depth == 0:
            return i + 1
        i += 1
    return i


def drop_test_items(text):
    """(`text` without its `#[cfg(test)]` items, names of the test file modules)."""
    test_modules = []
    while (m := CFG_TEST.search(text)):
        i = m.end()
        mod = MOD_DECL.match(text, i)
        if mod and mod.group(2) == ";":
            test_modules.append(mod.group(1))
            end = mod.end()
        elif FIELD.match(text, i):
            end = field_end(text, i)
        else:
            # The item ends at its `;`, or at the brace that closes its body
            # (a `use a::{b, c};` has braces before its `;`).
            is_use = re.compile(r"(?:pub(?:\([^)]*\))?\s+)?use\b").match(text, i)
            semi = text.find(";", i)
            brace = text.find("{", i)
            if semi >= 0 and (is_use or brace < 0 or semi < brace):
                end = semi + 1
            elif brace < 0:
                end = len(text)
            else:
                depth, end = 0, brace
                while end < len(text):
                    depth += {"{": 1, "}": -1}.get(text[end], 0)
                    end += 1
                    if depth == 0:
                        break
        text = text[:m.start()] + text[end:]
    return text, test_modules


def sources(package):
    """The text of the member's normal code: `src/` less comments, strings and
    test-only code (`#[cfg(test)]` items, the files of `#[cfg(test)] mod x;`
    and `#![cfg(test)]` files). `tests/`, examples and benches are dev-only."""
    src_dir = Path(package["manifest_path"]).parent / "src"
    texts, test_only = {}, []
    for f in sorted(src_dir.rglob("*.rs")):
        text, test_modules = drop_test_items(strip_comments_and_strings(f.read_text(errors="ignore")))
        if "#![cfg(test)]" in text:
            test_only.append(f)
            continue
        texts[f] = text
        # `mod x;` in lib.rs/main.rs/mod.rs lives beside it; elsewhere in <stem>/.
        home = f.parent if f.name in ("lib.rs", "main.rs", "mod.rs") else f.parent / f.stem
        for name in test_modules:
            test_only += [home / f"{name}.rs", home / name]
    return "\n".join(
        text for f, text in texts.items()
        if not any(f == t or t in f.parents for t in test_only)
    )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--metadata", help="cargo metadata JSON (default: run cargo)")
    ap.add_argument("--allow", default=str(ROOT / "scripts/gates/unused-deps.allow"))
    args = ap.parse_args()

    if args.metadata:
        with open(args.metadata) as f:
            md = json.load(f)
    else:
        # Restricted to the host platform so crates only other targets need
        # (android, wasm) are not fetched for this. Crates a fresh clone
        # has not fetched yet are fetched, as the lock file pins them; each
        # member's declared dependencies are listed regardless.
        host = next(l.split()[1] for l in subprocess.check_output(
            ["rustc", "-vV"], text=True).splitlines() if l.startswith("host:"))
        md = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked",
             "--filter-platform", host],
            cwd=ROOT))
    lib_name = {
        p["name"]: t["name"]
        for p in md["packages"]
        for t in p["targets"]
        if {"lib", "rlib", "proc-macro"} & set(t["kind"])
    }
    member_ids = set(md.get("workspace_members", ()))
    packages = [p for p in md["packages"] if not member_ids or p["id"] in member_ids]

    allow = load_allow(Path(args.allow))
    allow_used = set()
    unused = []
    for p in packages:
        src = sources(p)
        forwarded = forwarded_features(p)
        for dep in p["dependencies"]:
            if dep["kind"] is not None:
                continue
            alias = dep.get("rename") or dep["name"]
            if alias in forwarded or dep["name"] in forwarded:
                continue
            name = (dep.get("rename") or lib_name.get(dep["name"]) or dep["name"]).replace("-", "_")
            if re.search(r"\b%s\b" % re.escape(name), src):
                continue
            key = (p["name"], dep["name"])
            if key in allow:
                allow_used.add(key)
            else:
                unused.append((p["name"], dep["name"], name))

    for crate, dep, name in unused:
        print(f"unused-deps: UNUSED {crate} -> {dep} (`{name}` is never named in its sources)")
    for crate, dep in sorted(set(allow) - allow_used):
        print(f"unused-deps: STALE allowlist entry {crate} {dep}: the dependency is gone or is now named; delete the line")
    if unused:
        print("\n    Remove the dependency (or move it to [dev-dependencies] when only tests name it)\n"
              "    and confirm with `cargo check -p <crate> --all-targets`. One that must stay for a\n"
              "    reason the scan cannot see goes in scripts/gates/unused-deps.allow with that reason.")
    if unused or set(allow) - allow_used:
        return 1
    print(f"unused-deps: OK, {len(packages)} workspace members, {len(allow)} allowlisted")
    return 0


if __name__ == "__main__":
    sys.exit(main())
