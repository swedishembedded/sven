#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for test suites that report every
# result in one machine-readable form and rerun only what failed, for its
# clients. If your team needs expertise in test infrastructure then you can
# procure our services by sending an email to info@swedishembedded.com.
"""The steps of this project's tests, from test-list.json beside scripts/.

    test-steps.py list                      the validated step list, as JSON
    test-steps.py steps                     the step names, one a line
    test-steps.py run STEP [--junit DIR] [--files UNIT ...] [--cases FILE]
    test-steps.py failed                    the failed cases of the last run, again
    test-steps.py all [--with RESOURCE ...] every step; a step that names a resource
                                            not given with --with is reported, not run

A step writes JUnit XML to DIR (default .cache/junit/<step>/): <step>.xml and
the output in <step>.log. Files of those two kinds in DIR are removed first.
A runner that writes JUnit is given its own options for it (pytest, bats,
vitest, nextest's profile file); a step whose tool cannot (shell, cargo) is one
test case, its result the exit code, and a shell step with `units` is one case
for each unit, each run alone. No JUnit, or zero test cases, is not a pass.

--files replaces the step's default units (selectable steps only). --cases
names test cases, one a line: <classname> TAB <name>, as the JUnit names them;
each runner gets its own selector (nextest filter expression, pytest node id,
bats --filter, vitest file and -t). `failed` reads the cases that failed from
the JUnit of the last run of each step and runs them again; a step whose
runner cannot select cases runs again whole.

Exit status: the runner's; 2 for a refused request; 3 when the step's tool is
not installed (nothing ran, never a pass). Python 3.11+, standard library only.
The project is the parent of this file's directory, wherever it lives.
"""
from __future__ import annotations

import argparse
import glob
import json
import re
import shutil
import subprocess
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

PROJECT = Path(__file__).resolve().parents[1]
LIST = PROJECT / "test-list.json"
ADAPTERS = {"cargo", "nextest", "vitest", "pytest", "unittest", "bats", "shell", "workflow"}
CASE_ADAPTERS = {"nextest", "pytest", "unittest", "bats", "vitest"}
NAME = re.compile(r"^[a-z0-9][a-z0-9-]*$")
NEXTEST_PIN = "cargo install cargo-nextest --version 0.9.154 --locked"
TAIL_LINES = 40


class Refused(Exception):
    """A request this helper does not carry out: exit status 2."""


# -- the step list ------------------------------------------------------------------------------

def _strings(value) -> bool:
    return isinstance(value, list) and all(isinstance(v, str) and v for v in value)


def validate(doc) -> list[str]:
    """What is wrong with a test-list.json document; empty when nothing is."""
    if not isinstance(doc, dict):
        return ["the document is not an object"]
    errors = [f"unknown key {k!r}" for k in doc if k not in ("$comment", "schemaVersion", "steps")]
    if doc.get("schemaVersion") != 1 or isinstance(doc.get("schemaVersion"), bool):
        errors.append("schemaVersion is not 1")
    steps = doc.get("steps")
    if not isinstance(steps, list) or not steps:
        return errors + ["steps is not a non-empty list"]
    seen = set()
    optional = {"$comment": str, "units": list, "inputs": list, "except": list, "selectable": bool, "allowSkipped": bool,
                "resources": dict, "tools": list, "vitest": dict}
    for i, step in enumerate(steps):
        if not isinstance(step, dict):
            errors.append(f"step {i} is not an object")
            continue
        name = step.get("name")
        where = f"step {name!r}" if isinstance(name, str) else f"step {i}"
        if not isinstance(name, str) or not NAME.match(name):
            errors.append(f"{where}: name is not lowercase [a-z0-9-]")
        elif name in seen:
            errors.append(f"{where}: named twice")
        seen.add(name)
        if not _strings(step.get("run")) or not step.get("run"):
            errors.append(f"{where}: run is not a non-empty list of arguments")
        if step.get("adapter") not in ADAPTERS:
            errors.append(f"{where}: adapter is not one of {', '.join(sorted(ADAPTERS))}")
        for key, value in step.items():
            if key in ("name", "run", "adapter"):
                continue
            if key not in optional:
                errors.append(f"{where}: unknown key {key!r}")
            elif not isinstance(value, optional[key]) or (optional[key] is list and key != "tools" and not _strings(value)):
                errors.append(f"{where}: {key} has the wrong type")
        tools = step.get("tools", [])
        if isinstance(tools, list) and not all(_strings(t) and t for t in tools):
            errors.append(f"{where}: tools is not a list of argument lists")
        named = step.get("resources", {}).get("named", []) if isinstance(step.get("resources"), dict) else []
        if not _strings(named):
            errors.append(f"{where}: resources.named is not a list of names")
    return errors


def load() -> dict:
    try:
        doc = json.loads(LIST.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise Refused(f"{LIST}: {e}") from e
    if errors := validate(doc):
        raise Refused("\n".join(f"{LIST}: {e}" for e in errors))
    return doc


def find(doc: dict, name: str) -> dict:
    for step in doc["steps"]:
        if step["name"] == name:
            return step
    raise Refused(f"no step {name!r} in {LIST}; the steps: {' '.join(s['name'] for s in doc['steps'])}")


# -- JUnit --------------------------------------------------------------------------------------

def read_cases(xml_file: Path) -> list[tuple[str, str, bool]]:
    """(classname, name, passed) of each test case; a skipped case counts as passed."""
    root = ET.parse(xml_file).getroot()
    return [(c.get("classname") or "", c.get("name") or "", c.find("failure") is None and c.find("error") is None)
            for c in root.iter("testcase")]


def write_junit(path: Path, suite: str, results: list[tuple[str, str, int, str]]) -> None:
    """results: (classname, name, exit status, output) for each case the helper itself judged."""
    suites = ET.Element("testsuites")
    failures = sum(1 for r in results if r[2] != 0)
    element = ET.SubElement(suites, "testsuite", name=suite, tests=str(len(results)), failures=str(failures))
    for classname, name, status, output in results:
        case = ET.SubElement(element, "testcase", classname=classname, name=name)
        if status != 0:
            failure = ET.SubElement(case, "failure", message=f"exit status {status}")
            failure.text = "\n".join(output.splitlines()[-TAIL_LINES:])
    ET.ElementTree(suites).write(path, encoding="utf-8", xml_declaration=True)


# -- running ------------------------------------------------------------------------------------

def execute(argv: list[str], log) -> tuple[int, str]:
    """Run argv in the project, its output to ours and to the log; (status, output)."""
    log.write(f"$ {' '.join(argv)}\n".encode())
    try:
        process = subprocess.Popen(argv, cwd=PROJECT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    except OSError as e:
        message = f"{argv[0]}: {e.strerror or e}\n"
        sys.stderr.write(message)
        log.write(message.encode())
        return 127, message
    chunks = []
    for chunk in iter(lambda: process.stdout.read1(65536), b""):
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        log.write(chunk)
        chunks.append(chunk)
    return process.wait(), b"".join(chunks).decode(errors="replace")


def expand(patterns: list[str]) -> list[str]:
    """Globs relative to the project, each sorted, in order; a pattern that matches nothing stays as it is."""
    out = []
    for pattern in patterns:
        matches = sorted(str(Path(p).relative_to(PROJECT)) for p in glob.glob(str(PROJECT / pattern)))
        out += matches or [pattern]
    return out


def bats_files(units: list[str]) -> dict[str, str]:
    """basename -> path of each .bats file the units name (bats reports only the basename)."""
    found = {}
    for unit in expand(units):
        path = PROJECT / unit
        for f in sorted(path.glob("*.bats")) if path.is_dir() else [path]:
            found.setdefault(f.name, str(f.relative_to(PROJECT)))
    return found


def ere_escape(text: str) -> str:
    return re.sub(r"([\\.^$|?*+()\[\]{}])", r"\\\1", text)


def js_escape(text: str) -> str:
    return re.sub(r"([\\^$.*+?()\[\]{}|/])", r"\\\1", text)


def pytest_node(classname: str, name: str) -> str:
    """pytest's JUnit classname is the node id with dots; the module is its longest prefix that is a file."""
    parts = classname.split(".")
    for n in range(len(parts), 0, -1):
        module = "/".join(parts[:n]) + ".py"
        if (PROJECT / module).is_file():
            return "::".join([module, *parts[n:], name])
    raise Refused(f"no module of the project matches the JUnit class {classname!r}")


def nextest_store(run: list[str]) -> Path:
    """Where nextest writes the JUnit of the profile that run names."""
    profile = "default"
    for i, arg in enumerate(run):
        if arg == "--profile" and i + 1 < len(run):
            profile = run[i + 1]
        elif arg.startswith("--profile="):
            profile = arg.split("=", 1)[1]
    config = PROJECT / ".config/nextest.toml"
    store = None
    if config.is_file():
        settings = tomllib.loads(config.read_text(encoding="utf-8"))
        junit = settings.get("profile", {}).get(profile, {}).get("junit", {}).get("path")
        if not junit:
            raise Refused(f"{config}: profile {profile!r} names no junit path")
        if directory := settings.get("store", {}).get("dir"):
            store = PROJECT / directory
    else:
        junit = "junit.xml"
    if store is None:   # nextest's own default: the workspace's target/nextest, even when cargo builds elsewhere
        r = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=PROJECT,
                           capture_output=True, text=True)
        if r.returncode != 0:
            raise Refused(f"cargo metadata failed: {r.stderr.strip()}")
        store = Path(json.loads(r.stdout)["workspace_root"]) / "target" / "nextest"
    return store / profile / junit


def run_step(step: dict, junit_dir: Path, files: list[str] | None = None,
             cases: list[tuple[str, str]] | None = None) -> int:
    name, adapter, run = step["name"], step["adapter"], list(step["run"])
    if files and not step.get("selectable"):
        raise Refused(f"step {name!r} is not selectable: FILES cannot choose its units")
    if cases and adapter not in CASE_ADAPTERS:
        raise Refused(f"step {name!r} ({adapter}) cannot select test cases: run it whole")
    if adapter == "workflow":
        raise Refused(f"step {name!r}: this helper does not run workflow steps")
    if adapter == "nextest" and shutil.which("cargo-nextest") is None:
        sys.stderr.write(f"{name}: cargo-nextest is not installed, and this step runs no other runner. "
                         f"Install it: {NEXTEST_PIN}\n")
        return 3

    junit_dir.mkdir(parents=True, exist_ok=True)
    for stale in [*junit_dir.glob("*.xml"), junit_dir / f"{name}.log"]:
        stale.unlink(missing_ok=True)
    report = junit_dir / f"{name}.xml"
    units = files or step.get("units", [])

    with open(junit_dir / f"{name}.log", "wb") as log:
        if adapter in ("shell", "cargo"):
            if step.get("units") or files:
                results = [(name, unit, *execute(run + [unit], log)) for unit in expand(units)]
            else:
                results = [(name, name, *execute(run, log))]
            write_junit(report, name, results)
            return next((r[2] for r in results if r[2] != 0), 0)

        produced = report
        if adapter == "nextest":
            produced = nextest_store(run)
            produced.unlink(missing_ok=True)
            if "--" in run:
                raise Refused(f"step {name!r}: a nextest run cannot end in test-binary arguments ('--')")
            chosen = ([f"(binary_id(={c}) & test(={n}))" for c, n in cases] if cases
                      else [f"binary_id(={f})" for f in files or []])
            argv = run + (["-E", " | ".join(chosen)] if chosen else [])
        elif adapter in ("pytest", "unittest"):
            targets = [pytest_node(c, n) for c, n in cases] if cases else units
            argv = run + [f"--junitxml={report}", f"--rootdir={PROJECT}", "-p", "no:cacheprovider"] + targets
        elif adapter == "bats":
            produced = junit_dir / "report.xml"
            argv = run + ["--report-formatter", "junit", "--output", str(junit_dir)]
            if cases:
                where = bats_files(units)
                argv += ["--filter", "^(" + "|".join(ere_escape(n) for _, n in cases) + ")$"]
                targets = list(dict.fromkeys(where.get(c, c) for c, _ in cases))
            else:
                targets = units
            argv += targets
        else:  # vitest
            argv = run + ["--reporter=default", "--reporter=junit", f"--outputFile.junit={report}"]
            if cases:
                argv += ["-t", "^(" + "|".join(js_escape(n) for _, n in cases) + ")$"]
                targets = list(dict.fromkeys(c for c, _ in cases))
            else:
                targets = units
            argv += targets
        status, output = execute(argv, log)

    if produced != report and produced.is_file():
        shutil.copyfile(produced, report)
        if produced.parent == junit_dir:
            produced.unlink()
    if not report.is_file():
        write_junit(report, name, [(name, f"{name}: the runner wrote no JUnit", status or 1, output)])
        sys.stderr.write(f"{name}: the runner wrote no JUnit ({report}); that is not a pass\n")
        return status or 1
    try:
        found = read_cases(report)
    except ET.ParseError as e:
        sys.stderr.write(f"{name}: {report} is not JUnit XML ({e}); that is not a pass\n")
        return status or 1
    if not found:
        sys.stderr.write(f"{name}: zero test cases ran; that is not a pass\n")
        return status or 1
    return status


# -- commands -----------------------------------------------------------------------------------

def default_junit(name: str) -> Path:
    return PROJECT / ".cache/junit" / name


def failed(doc: dict) -> int:
    worst, any_failed = 0, False
    for step in doc["steps"]:
        directory = default_junit(step["name"])
        failures = []
        for xml_file in sorted(directory.glob("*.xml")):
            try:
                failures += [(c, n) for c, n, ok in read_cases(xml_file) if not ok]
            except ET.ParseError as e:
                sys.stderr.write(f"{xml_file}: not JUnit XML ({e})\n")
                worst = worst or 1
        if not failures:
            continue
        any_failed = True
        whole = step["adapter"] not in CASE_ADAPTERS
        print(f"== {step['name']}: {'again, whole' if whole else f'{len(failures)} failed case(s) again'}", flush=True)
        status = run_step(step, directory, cases=None if whole else failures)
        worst = worst or status
    if not any_failed and worst == 0:
        print("no failed test cases in the last run")
    return worst


def run_all(doc: dict, given: set[str]) -> int:
    passed, failed_steps, owed = [], [], []
    for step in doc["steps"]:
        missing = [r for r in step.get("resources", {}).get("named", []) if r not in given]
        if missing:
            owed.append((step["name"], missing))
            continue
        print(f"== {step['name']}", flush=True)
        status = run_step(step, default_junit(step["name"]))
        (passed if status == 0 else failed_steps).append(step["name"])
    print(f"passed: {' '.join(passed) or '-'}")
    print(f"failed: {' '.join(failed_steps) or '-'}")
    for name, missing in owed:
        print(f"not run: {name} (needs {', '.join(missing)}; give it with --with {' '.join(missing)})")
    return 1 if failed_steps else 0


def read_cases_file(path: str) -> list[tuple[str, str]]:
    chosen = []
    for number, line in enumerate(Path(path).read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip():
            continue
        classname, tab, name = line.partition("\t")
        if not tab or not name:
            raise Refused(f"{path}:{number}: not <classname> TAB <name>")
        chosen.append((classname, name))
    if not chosen:
        raise Refused(f"{path}: names no test case")
    return chosen


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="test-steps.py", description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    commands.add_parser("steps")
    one = commands.add_parser("run")
    one.add_argument("step")
    one.add_argument("--junit")
    one.add_argument("--files", nargs="+")
    one.add_argument("--cases")
    commands.add_parser("failed")
    every = commands.add_parser("all")
    every.add_argument("--with", dest="given", nargs="+", action="extend", default=[])
    args = parser.parse_args(argv)
    try:
        doc = load()
        if args.command == "list":
            print(json.dumps(doc, indent=2, ensure_ascii=False))
            return 0
        if args.command == "steps":
            print("\n".join(s["name"] for s in doc["steps"]))
            return 0
        if args.command == "run":
            step = find(doc, args.step)
            junit = Path(args.junit).resolve() if args.junit else default_junit(step["name"])
            cases = read_cases_file(args.cases) if args.cases else None
            return run_step(step, junit, args.files, cases)
        if args.command == "failed":
            return failed(doc)
        return run_all(doc, set(args.given))
    except Refused as e:
        sys.stderr.write(f"test-steps: {e}\n")
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
