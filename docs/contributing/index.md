<!--
SPDX-License-Identifier: Apache-2.0
Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
-->

# Contributing

sven is a Rust workspace. [AGENTS.md](../../AGENTS.md) routes to the
repository map, the rules every change follows (`.agents/rules/`) and the
gates it must pass; this page is the short path to a working checkout.

## Build and test

```bash
make build            # debug build of every binary
make test             # unit and integration tests for the workspace
make check            # rustfmt, text gates, architecture ratchet, clippy -D warnings, rustdoc links
make help             # every target, as a tree
```

`make check` also builds for the browser (`check/wasm`) and for Windows
(`check/windows`), so it needs a MinGW-w64 C compiler: on Debian or Ubuntu,
`apt install gcc-mingw-w64-x86-64`. rustup installs the toolchain and the
targets `rust-toolchain.toml` names on the first cargo call.

Run `make <TAB>` to descend the target tree one level at a time. Name the
package when you only touched one crate (`cargo test -p sven-config`).

`architecture.toml` at the repository root assigns every crate to a tier and
lists which dependencies are legal; `make check/arch` fails on an illegal edge.

## Pinned dependencies and toolchain

Every build uses the committed `Cargo.lock` and the Rust release
`rust-toolchain.toml` names, locally, in CI and for a release; make, CI and
release builds pass `--locked`, so a lock that no longer matches the manifests
fails the build instead of being re-resolved. Nothing moves on its own:

- Weekly, `.github/workflows/update.yml` runs `cargo update`, moves the
  toolchain to the newest stable, runs CI's jobs on the result and opens a
  pull request (`automation/update-dependencies`); review and merge it like
  any change. It can also be started by hand from the Actions tab. Opening
  the pull request needs the repository setting that allows GitHub Actions
  to create pull requests.
- By hand: `cargo update` (or `cargo update -p <crate>` for one), set
  `channel` in `rust-toolchain.toml` for a new Rust, run `make check` and
  `make test`, and commit `Cargo.lock` and the toolchain file with the fixes
  they need. After editing a `Cargo.toml`, `make LOCKED= build` lets cargo
  record the change in the lock.
- Dependabot moves the actions the workflows pin by commit, nothing else.

## Documentation

The documentation in `docs/` describes current behaviour. A change that
alters user-visible behaviour updates its page in the same commit.

`docs/manifest.yaml` lists every published page, in navigation order. That
one list drives the published site, the single-file manual and the PDF. A
Markdown file under `docs/` is either listed there or matched by its
`exclude` section; `make docs/check` fails otherwise.

```bash
make docs/build       # publication in build/docs (pages, assets, manifest.json)
make docs/check       # build twice, verify links, anchors, coverage, determinism
make docs/pdf         # manual as PDF in target/docs (needs pandoc and xelatex)
make docs/clean       # remove generated documentation output
```

The publisher is vendored in `tools/docs-publisher/` and pinned by a
checksum. Pass `DOCS_PUBLISHER=<path>` to try a different build of it.

Links between pages are ordinary relative Markdown links, so the pages read
well on GitHub. Link to other projects with their canonical
`https://swedishembedded.com/docs/<project>` URL.

## Benchmarks

The [ablation benchmarks](ablation-benchmarks.md) and the
[decision experiments](decision-experiments.md) measure whether a change to
context handling pays for itself.
