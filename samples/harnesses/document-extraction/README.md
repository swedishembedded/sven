<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# document-extraction

Swedish Embedded AB implements solutions for extracting verifiable facts from
documents for its clients. If your team needs expertise in evidence-backed
document automation then you can procure our services by sending an email to
info@swedishembedded.com.

A defined result from one document: every requested field, each value with the
page and the exact text it was read from, or marked missing with a reason. The
agent works with the document tools alone (`document_locate`,
`document_convert`, the file tools); it never decides that it succeeded.

What it shows:

- a `json` input held to a JSON Schema (`fields`), refused before anything
  starts when it does not fit;
- trusted gates kept in the package, outside the workspace the agent writes:
  `gates/check_extraction.py` checks the record's shape against the requested
  fields (a field marked `required` may not be missing), and
  `gates/check_quotes.py` reads the document's own text layer again with
  `sven document convert --ocr never` and finds every quote on the page it
  names;
- bounded repair with the gate's findings, and the record published with its
  digest (`publish`), which a `sven rc` host publishes as an artifact version at the task's boundary.

A quote on a page that has no text layer (a scanned page) cannot be checked by
`check_quotes.py` and fails the gate: this sample verifies text-layer documents
only. The gate needs `sven` and `python3` on its `PATH`.

## Running it

```sh
cp invoice.pdf /tmp/work/
sven harness run samples/harnesses/document-extraction --workspace /tmp/work \
    --model openai/<model> --model-endpoint http://127.0.0.1:8788/v1 --approvals auto \
    --input '{"document": "invoice.pdf",
              "fields": [{"name": "total", "description": "the amount due", "required": true},
                         {"name": "due_date", "description": "when payment is due"}],
              "package_dir": "'"$PWD"'/samples/harnesses/document-extraction"}'
```

A loop run on a `sven rc` host sets `package_dir` itself, to where it wrote the
revision's package files (the `gates/` directory travels with it). The result is
`extraction.json` in the workspace:

```json
[{"field": "total", "value": "1 250,00 SEK", "page": 1, "quote": "Att betala 1 250,00 SEK"},
 {"field": "due_date", "missing": true, "reason": "no due date is printed"}]
```

`tests/document_extraction_sample.rs` checks both gates against a two-page
fixture.
