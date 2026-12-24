#!/usr/bin/env node
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Writes the package.json of the packed loop package (`make package/loop`):
// the package's own manifest with the sven version it was built from, and
// without what only building it needs (its dev dependencies and scripts).
//
//     loop-package.mjs SOURCE_PACKAGE_JSON OUT_PACKAGE_JSON VERSION

import { readFileSync, writeFileSync } from "node:fs";

const [source, out, version] = process.argv.slice(2);
if (!source || !out || !/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version ?? "")) {
  console.error("usage: loop-package.mjs SOURCE_PACKAGE_JSON OUT_PACKAGE_JSON VERSION");
  process.exit(2);
}
const manifest = JSON.parse(readFileSync(source, "utf8"));
manifest.version = version;
delete manifest.devDependencies;
delete manifest.scripts;
writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
