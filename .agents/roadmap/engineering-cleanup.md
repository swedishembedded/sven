<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# engineering-cleanup

Scope: configuration that is declared once and checked strictly (the section schemas, a strict check for embedding applications), and the file-size gate that `make check` fails on.

## Status

The remote client's file split (ARCH-007) and the model section as a typed
patch (`ModelSection`, set means present in the file) are done. Defects of
November 2026 (`tools.only` missing from its schema, model-section fields
lost to provider expansion, a prompt naming tools the session lacked) share
one cause: a configuration fact declared twice. The items below remove the
second declaration; they are refactoring and wait for the release.

## Not started (outside this release)

- **EC-2 One declaration per configuration section (M).** About twenty
  sections describe their keys twice: the serde type and a hand-written
  `Schema` (`crates/config/src/schema.rs`) that only reports unknown keys.
  Target: the known keys are the properties of `schemars::schema_for!` of the
  section type (renames, aliases, flattening honoured), `Kind::Ignored` a
  field attribute; the hand-written `schema()` functions go. Safety net first:
  every section's `Default` and a fully populated value report no unknown
  key, and a corpus of real configuration files keeps its pinned warnings.
- **EC-4 A strict check for embedding applications (S/M, after EC-2).**
  `sven config check FILE [--strict]` and a `--strict-config` run flag that
  refuses before the first request on an unknown key, an ignored section, a
  `tools.only` naming a tool the session lacks, or the compact profile
  dropping a configured MCP server's tools. One test per finding kind.
- Retire `SVEN_MOCK_RESPONSES` together with the CLI tests' harness that
  uses it (`model.mock_responses_file` is the setting).
