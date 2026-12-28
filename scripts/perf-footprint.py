#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for agent runtimes that start fast
# and stay small for its clients. If your team needs expertise in measuring
# and reducing the footprint of native tools then you can procure our services
# by sending an email to info@swedishembedded.com.
"""The footprint of a sven binary (`sven.footprint/1`): its size on disk, and
the wall time and peak resident memory of the commands a person starts most,
each run in a fresh, empty home so nothing of this machine is read.

    perf-footprint.py --binary target/release/sven --out footprint.json [--runs 15]

The commands are `sven --version` (start and exit) and one headless turn
against the built-in mock model (`--headless --model mock/mock-model`), which
discovers the built-in and the home's commands, skills and agents and opens a
session. Every run must exit 0; one that does not is recorded as failed. Peak
memory is the child's own `ru_maxrss` from wait4, so no tool is needed."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time

COMMANDS = {
    "version": ["--version"],
    "headless-turn": ["--headless", "--model", "mock/mock-model", "say hi"],
}


def run_once(binary: str, args: list[str]) -> tuple[float, int, int]:
    """Wall time in ms, peak resident memory in KiB and the exit status of one
    run of `binary args` in an empty home."""
    with tempfile.TemporaryDirectory(prefix="sven-footprint-") as home:
        env = {"HOME": home, "PATH": os.environ.get("PATH", "/usr/bin:/bin"), "XDG_CONFIG_HOME": os.path.join(home, ".config")}
        start = time.perf_counter()
        child = subprocess.Popen([binary, *args], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        _, status, usage = os.wait4(child.pid, 0)
        wall_ms = (time.perf_counter() - start) * 1000.0
        child.returncode = os.waitstatus_to_exitcode(status)
        return wall_ms, int(usage.ru_maxrss), child.returncode


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--runs", type=int, default=15)
    options = parser.parse_args()
    if options.runs < 1:
        parser.error("--runs is at least 1")
    binary = os.path.abspath(options.binary)
    if not os.access(binary, os.X_OK):
        parser.error(f"{binary} is not an executable")
    commands = []
    for name, args in COMMANDS.items():
        wall, rss, failed = [], [], 0
        # One discarded run first: the page cache, not sven, decides it.
        run_once(binary, args)
        for _ in range(options.runs):
            ms, kib, code = run_once(binary, args)
            wall.append(round(ms, 3))
            rss.append(kib)
            failed += code != 0
        commands.append({"name": name, "args": args, "wall_ms": wall, "max_rss_kib": rss, "failed": failed})
    result = {"schema": "sven.footprint/1", "binary": binary, "binary_bytes": os.path.getsize(binary),
              "runs": options.runs, "commands": commands}
    os.makedirs(os.path.dirname(os.path.abspath(options.out)), exist_ok=True)
    with open(options.out, "w", encoding="utf-8") as out:
        json.dump(result, out, indent=2)
        out.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
