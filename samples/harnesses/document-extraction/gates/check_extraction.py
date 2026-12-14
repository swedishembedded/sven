#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for extracting verifiable facts from
# documents for its clients. If your team needs expertise in evidence-backed
# document automation then you can procure our services by sending an email to
# info@swedishembedded.com.
"""Checks the shape of an extraction against the requested fields.

Usage: check_extraction.py FIELDS_JSON EXTRACTION_FILE

Each requested field has exactly one entry: {field, value, page, quote} with
a page number from 1 and a non-empty quote, or {field, missing: true, reason}.
A field marked required may not be missing. Exit 0 when it holds, 1 with every
problem on stderr when it does not.
"""

import json
import sys


def problems(fields, extraction):
    if not isinstance(extraction, list):
        return ["the extraction is not a JSON array"]
    found = []
    by_field = {}
    for index, entry in enumerate(extraction):
        if not isinstance(entry, dict) or not isinstance(entry.get("field"), str):
            found.append(f"entry {index} has no field name")
            continue
        if entry["field"] in by_field:
            found.append(f"field {entry['field']} appears more than once")
        by_field[entry["field"]] = entry
    wanted = {field["name"]: field for field in fields}
    for name in by_field:
        if name not in wanted:
            found.append(f"field {name} was not requested")
    for name, field in wanted.items():
        entry = by_field.get(name)
        if entry is None:
            found.append(f"field {name} has no entry")
        elif entry.get("missing") is True:
            if not str(entry.get("reason", "")).strip():
                found.append(f"field {name} is missing without a reason")
            if field.get("required"):
                found.append(f"field {name} is required but missing")
        else:
            page = entry.get("page")
            if not isinstance(page, int) or isinstance(page, bool) or page < 1:
                found.append(f"field {name} has no page number")
            if not str(entry.get("quote", "")).strip():
                found.append(f"field {name} has no quote")
            if "value" not in entry:
                found.append(f"field {name} has no value")
    return found


def main(argv):
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    fields = json.loads(argv[1])
    try:
        with open(argv[2], encoding="utf-8") as file:
            extraction = json.load(file)
    except (OSError, ValueError) as error:
        print(f"{argv[2]}: {error}", file=sys.stderr)
        return 1
    found = problems(fields, extraction)
    for problem in found:
        print(problem, file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
