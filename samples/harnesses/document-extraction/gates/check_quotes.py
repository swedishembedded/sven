#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# Swedish Embedded AB implements solutions for extracting verifiable facts from
# documents for its clients. If your team needs expertise in evidence-backed
# document automation then you can procure our services by sending an email to
# info@swedishembedded.com.
"""Finds every quote of an extraction on the page it names.

Usage: check_quotes.py DOCUMENT EXTRACTION_FILE WORK_DIR

Reads the document's own text layer with `sven document convert --ocr never`
into WORK_DIR, independently of anything the agent wrote, and looks for each
quote (whitespace and case folded) in the text of the page it names. A quote
on a page without a text layer cannot be checked and fails. Exit 0 when every
quote is found, 1 with every problem on stderr when one is not.
"""

import json
import os
import subprocess
import sys


def folded(text):
    return " ".join(text.split()).casefold()


def page_texts(document, work_dir):
    out = os.path.join(work_dir, "check-quotes.md")
    subprocess.run(
        ["sven", "document", "convert", document, out, "--ocr", "never", "--quiet"],
        check=False,
        stdout=subprocess.DEVNULL,
    )
    with open(out + ".manifest.json", encoding="utf-8") as file:
        manifest = json.load(file)
    return {
        page["page"]: folded(page.get("text", ""))
        for page in manifest.get("pages", [])
        if page.get("method") == "native"
    }


def main(argv):
    if len(argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    _, document, extraction_file, work_dir = argv
    with open(extraction_file, encoding="utf-8") as file:
        extraction = json.load(file)
    texts = page_texts(document, work_dir)
    found = []
    for entry in extraction:
        if not isinstance(entry, dict) or entry.get("missing") is True:
            continue
        name, page = entry.get("field"), entry.get("page")
        quote = folded(str(entry.get("quote", "")))
        if page not in texts:
            found.append(f"field {name}: page {page} has no text layer to check the quote against")
        elif quote not in texts[page]:
            found.append(f"field {name}: the quote is not on page {page}")
    for problem in found:
        print(problem, file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
