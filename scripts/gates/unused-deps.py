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
be named, by its lib name, in some `.rs` file of that member (src, tests,
examples, benches, build.rs). Lib names come from `cargo metadata --offline`
(resolved, so a crate's lib name is known even when it differs from the
package name), so a dependency is matched by the name it is imported under:
`sven-foo-bar` may be `foo`.

A dependency that a `[features]` entry forwards a feature to (`dep/feature`)
is not unused: it is there for the feature. Anything else declared on purpose
without being named in source goes in scripts/gates/unused-deps.allow as
`crate<TAB>dependency<TAB>reason`. The list only shrinks: an entry whose
dependency is gone or is now named fails the gate.

The scan is textual and compiles nothing. A candidate it reports is removed
(or moved to `[dev-dependencies]` when only tests use it) and confirmed with
`cargo check -p <crate> --all-targets`.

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


def sources(package):
    crate_dir = Path(package["manifest_path"]).parent
    text = "".join(
        f.read_text(errors="ignore")
        for f in crate_dir.rglob("*.rs")
        if "target" not in f.relative_to(crate_dir).parts
    )
    # A name that only a comment mentions is not a use.
    return "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("//"))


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
        # (android, wasm) are not required in the offline registry; each
        # member's declared dependencies are listed regardless.
        host = next(l.split()[1] for l in subprocess.check_output(
            ["rustc", "-vV"], text=True).splitlines() if l.startswith("host:"))
        md = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--offline",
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
